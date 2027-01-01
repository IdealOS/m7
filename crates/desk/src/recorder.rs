//! Recording the screen where the video encoder can't read the display's own buffers: all
//! but the Pi (whose recorder is `backend::kms::share::record`).
//!
//! The backend has every frame converted for video as it draws it ([`Recorder::drew`]).
//! When the video is due a picture, and there's a new one, that's copied to memory
//! ([`Recorder::service`]); a thread waits for the copy, codes it and writes the file. A
//! still screen's last picture is coded again for each tick, so that frames are evenly
//! spaced, as in the Pi's recordings.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use h264_encoder::{Config, Encoder, Frame, Profile};
use renderer::grab::Grabber;

use crate::film::{self, Area, BITRATE, FPS, Film, Finishing, Shown};

/// The most a coded picture can be: what players everywhere take.
const LARGEST: (u32, u32) = (1920, 1080);
/// Pictures on their way to the thread at once.
const BUFFERS: usize = 3;
/// How long a picture's copy may take: longer, and the GPU has stalled.
const PATIENCE: Duration = Duration::from_secs(2);

pub struct Recorder {
    device: wgpu::Device,
    queue: wgpu::Queue,
    grabber: Grabber,
    /// The size of the part of the screen it began with, if it's not of it all.
    size: Option<(u32, u32)>,
    /// The last frame, where it couldn't be sampled itself.
    copy: Option<wgpu::Texture>,
    pictures: Sender<Picture>,
    spare: Receiver<wgpu::Buffer>,
    /// There's a frame the thread hasn't been given, and when it can be.
    changed: bool,
    next: Instant,
    over: Arc<AtomicBool>,
    writer: JoinHandle<Result<std::fs::File, String>>,
}

/// A frame being copied into `buffer`, which can be read once `ready` says so.
struct Picture {
    buffer: wgpu::Buffer,
    ready: Receiver<Result<(), wgpu::BufferAsyncError>>,
}

/// The size to record a `screen`, or a part of one, at: its own, or the largest within [`LARGEST`] (either way
/// up) that has its shape. Even, as the chroma is at half of it.
fn video_size((w, h): (u32, u32)) -> (u32, u32) {
    let limit = if w >= h { LARGEST } else { (LARGEST.1, LARGEST.0) };
    let scale = (f64::from(limit.0) / f64::from(w)).min(f64::from(limit.1) / f64::from(h)).min(1.0);
    let side = |len: u32| ((f64::from(len) * scale / 2.0 + 1e-6) as u32 * 2).max(2);
    (side(w), side(h))
}

impl Recorder {
    /// Record a screen of `source` pixels, or the `part` of it, into a file in `dir`, with
    /// the `sound` audiod writes to a pipe.
    pub fn start(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: (u32, u32),
        part: Option<Area>,
        dir: &Path,
        sound: Option<std::io::PipeReader>,
    ) -> Result<Recorder, String> {
        let size = part.map(|p| film::first(p, source)).map(|a| (a.w, a.h));
        let (width, height) = video_size(size.unwrap_or(source));
        let encoder = Encoder::open(&Config {
            width,
            height,
            fps: FPS,
            bitrate: BITRATE,
            keyframe_every: FPS,
            profile: Profile::High,
        })?;
        let film = Film::start(dir, (width, height), FPS, sound)?;
        let grabber = Grabber::new(device, (width, height));
        let (pictures, coming) = channel();
        let (back, spare) = channel();
        for _ in 0..BUFFERS {
            let _ = back.send(grabber.buffer(device));
        }
        let over = Arc::new(AtomicBool::new(false));
        let coder = Coder {
            device: device.clone(),
            coming,
            back,
            encoder,
            film,
            size: (width as usize, height as usize),
            stride: grabber.stride() as usize,
            last: Vec::new(),
        };
        let end = over.clone();
        let writer = std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                let made = coder.run();
                end.store(true, Ordering::Relaxed);
                made
            })
            .map_err(|e| e.to_string())?;
        log::info!("recording: {width}x{height} at {FPS} fps");
        let (device, queue) = (device.clone(), queue.clone());
        Ok(Recorder {
            device,
            queue,
            grabber,
            size,
            copy: None,
            pictures,
            spare,
            changed: false,
            next: Instant::now(),
            over,
            writer,
        })
    }

    /// A whole frame is drawn in `frame`, by what's in `encoder` before this; the recording
    /// is to have what's `shown` of it. It can be sampled, or else copied.
    pub fn drew(&mut self, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::Texture, shown: Shown) {
        let screen = (frame.width(), frame.height());
        let part = match (shown, self.size) {
            (Shown::Nothing, _) => return,
            (Shown::Part(p), Some(size)) => {
                let a = film::framed(p, size, screen);
                [a.x, a.y, a.w, a.h]
            }
            _ => [0, 0, screen.0, screen.1],
        };
        let frame = if frame.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
            frame
        } else {
            copied(&mut self.copy, &self.device, encoder, frame)
        };
        self.grabber.convert(&self.device, encoder, frame, part);
        self.changed = true;
    }

    /// The same for a frame whose drawing has been submitted.
    pub fn drawn(&mut self, frame: &wgpu::Texture, shown: Shown) {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.drew(&mut encoder, frame, shown);
        self.queue.submit([encoder.finish()]);
    }

    /// Hand over the last frame, if it's new and the video is due one. The commands
    /// [`Recorder::drew`] added have been submitted.
    pub fn service(&mut self, now: Instant) {
        if !self.changed || now < self.next {
            return;
        }
        let Ok(buffer) = self.spare.try_recv() else {
            // They're all on their way: again soon.
            self.next = now + Duration::from_millis(4);
            return;
        };
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.grabber.read(&mut encoder, &buffer);
        self.queue.submit([encoder.finish()]);
        let (done, ready) = channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = done.send(r);
        });
        // If the thread has stopped, `is_over` says so.
        let _ = self.pictures.send(Picture { buffer, ready });
        self.changed = false;
        self.next = now + film::starts(1);
    }

    /// When [`Recorder::service`] has something to do, if nothing more is drawn.
    pub fn next_wake(&self) -> Option<Instant> {
        self.changed.then_some(self.next)
    }

    /// It can't go on: the disk is nearly full, or something failed.
    pub fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// Stop, with the pictures handed over so far.
    pub fn finish(self) -> Finishing {
        Finishing::of(self.writer)
    }
}

/// `frame` copied to `copy`, made anew if it's not the frame's size.
fn copied<'a>(
    copy: &'a mut Option<wgpu::Texture>,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    frame: &wgpu::Texture,
) -> &'a wgpu::Texture {
    if copy.as_ref().is_some_and(|c| c.size() != frame.size()) {
        *copy = None;
    }
    let copy = copy.get_or_insert_with(|| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("recorded frame"),
            size: frame.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: frame.format(),
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    });
    encoder.copy_texture_to_texture(frame.as_image_copy(), copy.as_image_copy(), frame.size());
    copy
}

/// The thread's part.
struct Coder {
    device: wgpu::Device,
    coming: Receiver<Picture>,
    back: Sender<wgpu::Buffer>,
    encoder: Encoder,
    film: Film,
    size: (usize, usize),
    stride: usize,
    /// The newest picture: NV12, `stride` bytes a row.
    last: Vec<u8>,
}

impl Coder {
    fn run(mut self) -> Result<std::fs::File, String> {
        // What's there is kept, whatever stops it.
        if let Err(e) = self.record() {
            log::warn!("recording: {e}; it's stopped");
        }
        let Coder { encoder, film, .. } = self;
        match encoder.finish() {
            Ok(packets) => packets.into_iter().for_each(|p| film.add(p.data, p.at)),
            Err(e) => log::warn!("recording: the last pictures: {e}"),
        }
        film.finish().wait()
    }

    /// Code pictures until there are no more to come.
    fn record(&mut self) -> Result<(), String> {
        let Ok(first) = self.coming.recv() else { return Ok(()) };
        self.fetch(first)?;
        let began = Instant::now();
        self.film.begin();
        let (mut next, mut missed) = (0, 0);
        let mut more = true;
        while more && !self.film.is_over() {
            let at = film::tick(began.elapsed()).max(next);
            missed += at - next;
            self.code(at)?;
            next = at + 1;
            more = self.wait(began + film::starts(next))?;
        }
        log::info!("recording: {next} ticks, {missed} of them missed");
        Ok(())
    }

    /// Fetch the pictures that come before `due`. False if none will any more.
    fn wait(&mut self, due: Instant) -> Result<bool, String> {
        loop {
            let left = due.saturating_duration_since(Instant::now());
            let coming = if left.is_zero() {
                self.coming.try_recv().map_err(|e| match e {
                    TryRecvError::Empty => RecvTimeoutError::Timeout,
                    TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                })
            } else {
                self.coming.recv_timeout(left)
            };
            match coming {
                Ok(picture) => self.fetch(picture)?,
                Err(RecvTimeoutError::Timeout) => return Ok(true),
                Err(RecvTimeoutError::Disconnected) => return Ok(false),
            }
        }
    }

    /// Keep `picture` as the last, once the GPU has copied it.
    fn fetch(&mut self, picture: Picture) -> Result<(), String> {
        let Picture { buffer, ready } = picture;
        let since = Instant::now();
        loop {
            // Not waiting in `poll`, as the frame loop can't submit anything meanwhile.
            self.device.poll(wgpu::PollType::Poll).map_err(|e| e.to_string())?;
            match ready.recv_timeout(Duration::from_millis(1)) {
                Ok(done) => break done.map_err(|e| e.to_string())?,
                Err(RecvTimeoutError::Timeout) if since.elapsed() < PATIENCE => {}
                Err(_) => return Err("a picture didn't come back from the GPU".into()),
            }
        }
        {
            let data = buffer.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
            self.last.clear();
            self.last.extend_from_slice(&data);
        }
        buffer.unmap();
        let _ = self.back.send(buffer);
        Ok(())
    }

    fn code(&mut self, tick: u64) -> Result<(), String> {
        let (y, uv) = self.last.split_at(self.stride * self.size.1);
        let frame = Frame::Nv12 { y, y_stride: self.stride, uv, uv_stride: self.stride };
        for packet in self.encoder.encode(frame, tick, false)? {
            self.film.add(packet.data, packet.at);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_has_even_sides_and_is_1080p_at_most() {
        assert_eq!(video_size((1366, 768)), (1366, 768));
        assert_eq!(video_size((1281, 801)), (1280, 800));
        assert_eq!(video_size((2560, 1600)), (1728, 1080));
        assert_eq!(video_size((2880, 1800)), (1728, 1080));
        assert_eq!(video_size((3440, 1440)), (1920, 802));
        assert_eq!(video_size((3840, 2160)), (1920, 1080));
        assert_eq!(video_size((1080, 1920)), (1080, 1920));
        assert_eq!(video_size((2160, 3840)), (1080, 1920));
        assert_eq!(video_size((1, 1)), (2, 2));
    }

    /// Where there's an encoder: a Mac, or a computer whose hardware has one.
    #[test]
    fn frames_drawn_become_an_evenly_spaced_film() {
        let size = (320, 200);
        let Ok(gpu) = crate::headless::Offscreen::new(4, 4, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let (device, queue) = (gpu.device(), gpu.queue());
        if !h264_encoder::available() {
            return eprintln!("no video encoder: skipped");
        }
        let mut recorder = Recorder::start(device, queue, size, None, &std::env::temp_dir(), None).unwrap();
        let screen = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        assert_eq!(recorder.next_wake(), None, "nothing's drawn yet");
        let since = Instant::now();
        // Drawn for a while, and then still.
        while since.elapsed() < Duration::from_millis(700) {
            if since.elapsed() < Duration::from_millis(350) {
                let mut encoder = device.create_command_encoder(&Default::default());
                recorder.drew(&mut encoder, &screen, Shown::Screen);
                queue.submit([encoder.finish()]);
                assert!(recorder.next_wake().is_some());
            }
            recorder.service(Instant::now());
            std::thread::sleep(Duration::from_millis(8));
        }
        assert_eq!(recorder.next_wake(), None, "the last was handed over");
        assert!(!recorder.is_over());
        let mut file = recorder.finish().wait().unwrap();
        let movie = mp4::Movie::read(&mut file).unwrap();
        let track = movie.picture().unwrap();
        assert_eq!((track.format.width, track.format.height), size);
        let ticks: u64 = track.samples.iter().map(|s| u64::from(s.ticks)).sum();
        assert!((12..=24).contains(&ticks), "0.7 s is 21 ticks: {ticks}");
        assert!(track.samples[0].sync);
        assert!(track.samples.len() as u64 * 4 >= ticks * 3, "most ticks have a picture");
    }

    /// As above, of a part that moves, grows and goes away.
    #[test]
    fn a_part_keeps_its_size_as_it_changes() {
        let Ok(gpu) = crate::headless::Offscreen::new(4, 4, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let (device, queue) = (gpu.device(), gpu.queue());
        if !h264_encoder::available() {
            return eprintln!("no video encoder: skipped");
        }
        let area = |x, y, w, h| Area { x, y, w, h };
        let first = area(20, 10, 161, 120);
        let (size, dir) = ((640, 400), std::env::temp_dir());
        let mut recorder = Recorder::start(device, queue, size, Some(first), &dir, None).unwrap();
        let screen = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for shown in
            [Shown::Part(first), Shown::Part(area(300, 200, 161, 120)), Shown::Part(area(0, 0, 400, 300))]
        {
            recorder.drawn(&screen, shown);
            assert!(recorder.next_wake().is_some());
            std::thread::sleep(Duration::from_millis(50));
            recorder.service(Instant::now());
        }
        recorder.drawn(&screen, Shown::Nothing);
        assert_eq!(recorder.next_wake(), None, "the last picture stays");
        let mut file = recorder.finish().wait().unwrap();
        let movie = mp4::Movie::read(&mut file).unwrap();
        let format = &movie.picture().unwrap().format;
        assert_eq!((format.width, format.height), (162, 120));
    }
}
