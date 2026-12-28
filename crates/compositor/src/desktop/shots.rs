//! Screenshots: the frame loop takes the picture, and another thread crops it and
//! writes the PNG, which takes over a second for a big screen on a Pi.

use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;

use super::*;
use crate::headless::Image;

/// Most screenshots waiting or being written at once. Each holds the whole screen's
/// pixels, 20 MB at 3440 by 1440.
pub(super) const MOST: usize = 4;

/// How long whoever reads a pipe has to take the whole PNG.
const PATIENCE: Duration = Duration::from_secs(10);

/// A screenshot asked for: request `id`, cropped to `crop` (logical pixels), written
/// to `fd` as a PNG.
#[derive(Debug)]
pub struct Shot {
    pub(super) id: u64,
    pub(super) crop: Option<Rect>,
    pub(super) fd: OwnedFd,
    /// One of [`MOST`], given up when this is dropped.
    pub(super) _place: Place,
}

/// A place among the screenshots in hand. They're counted by its clones.
#[derive(Debug, Clone, Default)]
pub(super) struct Place(Arc<()>);

impl Place {
    /// Another place, if fewer than [`MOST`] are taken.
    pub(super) fn take(&self) -> Option<Place> {
        // The desktop's own isn't one of them.
        (Arc::strong_count(&self.0) <= MOST).then(|| self.clone())
    }
}

/// A picture taken, to crop and write off the frame loop's thread.
pub struct Job {
    shot: Shot,
    image: Image,
    /// It was read back from the display, not drawn.
    captured: bool,
    /// The desktop's width, in logical pixels.
    width: f32,
}

impl Job {
    /// Crop it and write the PNG: all of it is written when this returns.
    pub fn run(self) -> Result<Value, BusError> {
        let started = Instant::now();
        let Job { shot, image, captured, width } = self;
        let image = match shot.crop {
            Some(r) => {
                // The display may show frames bigger than they're drawn.
                let s = image.width as f32 / width;
                image.crop(Rect { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s })
            }
            None => image,
        };
        let mut out = Output::new(shot.fd, PATIENCE).map_err(|e| failed(&e))?;
        image.write_png(&mut out).map_err(|e| failed(&e))?;
        log::info!(
            "screenshot: wrote the {}x{} PNG in {:.1} ms ({} KB)",
            image.width,
            image.height,
            started.elapsed().as_secs_f64() * 1000.0,
            out.written / 1000
        );
        Ok(json!(protocol::scene::ScreenshotResult { width: image.width, height: image.height, captured }))
    }
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Job({}x{}, {:?})", self.image.width, self.image.height, self.shot)
    }
}

/// No two are the same.
impl PartialEq for Job {
    fn eq(&self, _: &Job) -> bool {
        false
    }
}

fn failed(e: &dyn std::fmt::Display) -> BusError {
    BusError { code: "unavailable".into(), message: format!("writing the PNG failed: {e}") }
}

/// Where a PNG goes. A pipe nobody reads fails after a while, rather than holding up
/// the screenshots after it for good.
struct Output {
    file: std::fs::File,
    /// When to give up, unless it's a regular file: writing those always ends.
    until: Option<Instant>,
    written: u64,
}

impl Output {
    fn new(fd: OwnedFd, patience: Duration) -> std::io::Result<Output> {
        let file = std::fs::File::from(fd);
        let regular = file.metadata()?.is_file();
        Ok(Output { file, until: (!regular).then(|| Instant::now() + patience), written: 0 })
    }
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut bytes = bytes;
        if let Some(until) = self.until {
            // A pipe that polls as writable takes at least PIPE_BUF bytes without
            // blocking (512 of them everywhere).
            bytes = &bytes[..bytes.len().min(512)];
            let mut p = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
            let left = until.saturating_duration_since(Instant::now()).as_millis() as libc::c_int;
            // SAFETY: `p` is one valid pollfd, and `file` keeps its descriptor open.
            match unsafe { libc::poll(&mut p, 1, left) } {
                0 => return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "nobody read it")),
                n if n < 0 => return Err(std::io::Error::last_os_error()),
                _ => {}
            }
        }
        let n = self.file.write(bytes)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Desktop {
    /// The picture for `shot`: `captured`, the whole screen read back from the display,
    /// or without it drawn offscreen. It's cropped, written and answered on another
    /// thread.
    pub fn finish_shot(&mut self, shot: Shot, captured: Option<Image>) {
        let (width, h) = self.seat.bounds();
        let read_back = captured.is_some();
        let image = captured.map_or_else(
            || {
                let (list, scale) = (self.draw_list(), self.pixel_scale);
                crate::headless::render_weighted(&list, width as u32, h as u32, scale, self.text_weight)
            },
            Ok,
        );
        self.outbox.push(match image {
            Ok(image) => Out::Screenshot {
                id: shot.id,
                job: Box::new(Job { shot, image, captured: read_back, width }),
            },
            Err(e) => {
                let message = format!("rendering failed: {e}");
                Out::Respond { id: shot.id, result: Err(BusError { code: "unavailable".into(), message }) }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen of noise, which PNG can't make small.
    fn job(fd: OwnedFd, place: &Place) -> Job {
        let mut n = 1u32;
        let pixels = std::iter::repeat_with(|| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (n >> 24) as u8
        });
        let image = Image { width: 200, height: 100, pixels: pixels.take(200 * 100 * 4).collect() };
        let shot = Shot { id: 1, crop: None, fd, _place: place.take().unwrap() };
        Job { shot, image, captured: true, width: 200.0 }
    }

    #[test]
    fn a_descriptor_that_cant_be_written_is_an_error() {
        let place = Place::default();
        // Nobody can read this pipe any more.
        let (read, write) = std::io::pipe().unwrap();
        drop(read);
        let e = job(write.into(), &place).run().unwrap_err();
        assert!(e.message.starts_with("writing the PNG failed"), "{e:?}");
        // Open for reading only.
        let null = std::fs::File::open("/dev/null").unwrap();
        assert!(job(null.into(), &place).run().is_err());
        assert_eq!(Arc::strong_count(&place.0), 1, "their places are given up");
    }

    #[test]
    fn a_full_pipe_is_given_up_on_and_a_read_one_gets_it_all() {
        let (_read, write) = std::io::pipe().unwrap();
        let mut out = Output::new(write.into(), Duration::from_millis(50)).unwrap();
        let e = out.write_all(&vec![0; 1 << 20]).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);

        let (mut read, write) = std::io::pipe().unwrap();
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            std::io::Read::read_to_end(&mut read, &mut all).map(|_| all)
        });
        job(write.into(), &Place::default()).run().unwrap();
        let all = reader.join().unwrap().unwrap();
        assert!(all.len() > 64 * 1024, "more than a pipe holds: {}", all.len());
        assert!(all.ends_with(b"IEND\xaeB`\x82"), "whole");
    }

    /// `/dev/full` takes nothing, as a full disk does.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_is_an_error() {
        let full = std::fs::File::options().write(true).open("/dev/full").unwrap();
        assert!(job(full.into(), &Place::default()).run().is_err());
    }
}
