//! Screen sharing: the frames on screen, coded to H.264 by the Pi 4's video
//! hardware and sent to one viewer over TCP (on `--share-port`, 5901 unless set).
//!
//! It runs only while the user has it on: the frame loop starts a [`Share`] when
//! the desktop's sharing state wants one (`crate::sharing`) and drops it when not.
//! A viewer that connects gets nothing until the user allows it in the trusted
//! prompt: [`Share::take_events`] reports it, and [`Share::admit`] or
//! [`Share::reject`] carries out the answer.
//!
//! It needs direct scanout. Each scanout buffer is exported a second time as a dma-buf
//! for the video hardware ([`pipeline`]), so after a flip the frame just drawn goes
//! to the encoder (through the ISP first if the screen is bigger than the encoder
//! takes) with no pixel passing through the CPU. Spike I measured it on a Pi 4: at
//! 1920x1080 the encoder reads the screen itself and 30 fps costs the desktop 0.8 ms
//! a frame; at 3440x1440 the ISP scales it first, and 15 fps costs nothing measurable.
//!
//! The frame loop drives it:
//!
//! - [`Share::release`] before drawing into a buffer, which waits if the hardware is
//!   still reading it (with three buffers it almost never is).
//! - [`Share::drew`] after a flip. Only frames that changed are drawn, so a still
//!   screen sends nothing.
//! - [`Share::service`] on every pass. Its fds ([`Share::poll_fds`]) are in the
//!   loop's `poll()`, so a packet leaves when the encoder finishes, not on the next
//!   frame, and a viewer joining or leaving is noticed at once.
//! - [`Share::next_wake`] in the loop's timeout: a frame drawn faster than the share
//!   rate goes out when the rate allows, so the viewer always ends up with the
//!   last frame drawn.
//!
//! Nothing is encoded while no one watches. A viewer starts at a keyframe, which is
//! forced once it's allowed in, along with the frame on screen.
//!
//! The stream is raw H.264 Annex B on a plain socket, unencrypted: anyone on the
//! network can see it once the user lets them watch. Encryption, the pointer, and
//! a browser viewer come later (see docs/implementation-plan.md).

pub mod pace;
pub mod pipeline;
pub mod record;
pub mod sink;
pub mod v4l2;

use std::time::{Duration, Instant};

use super::display::Display;
use crate::backend::ShareOptions;
use pace::Pacer;
use pipeline::{Config, Packet, Pipeline};
use sink::{Sink, SinkEvent};

/// The stream's bitrate ceiling. 8 Mbit/s keeps text sharp at 1080p.
const BITRATE: u32 = 8_000_000;
/// The share rate on screens the encoder reads directly, and on bigger ones that
/// go through the ISP: the ISP's extra pass at 30 fps cost 3.3 ms a frame at
/// 3440x1440, and 15 fps cost nothing measurable.
const FPS_DIRECT: u32 = 30;
const FPS_SCALED: u32 = 15;

/// One viewer's session, for the line logged when it ends.
struct Watch {
    since: Instant,
    frames: usize,
    bytes: usize,
    keyframes: usize,
    latency: Vec<Duration>,
}

impl Watch {
    fn new(now: Instant) -> Watch {
        Watch { since: now, frames: 0, bytes: 0, keyframes: 0, latency: Vec::new() }
    }

    fn summary(&self, now: Instant) -> String {
        let secs = (now - self.since).as_secs_f64().max(0.001);
        format!(
            "share: watched for {secs:.1} s: {} frames ({:.1} fps, {} keyframes), {:.2} Mbit/s, \
             handed over to packet out p50 {:.1} ms, p99 {:.1} ms",
            self.frames,
            self.frames as f64 / secs,
            self.keyframes,
            self.bytes as f64 * 8.0 / secs / 1e6,
            percentile(&self.latency, 0.5),
            percentile(&self.latency, 0.99),
        )
    }
}

/// The `p` quantile of `v`, in milliseconds; 0 if empty.
fn percentile(v: &[Duration], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort();
    v.get(((v.len().saturating_sub(1)) as f64 * p).round() as usize).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// The share rate for a screen of `screen` pixels coded at `stream`, unless asked.
fn default_fps(screen: (u32, u32), stream: (u32, u32)) -> u32 {
    if screen == stream { FPS_DIRECT } else { FPS_SCALED }
}

pub struct Share {
    pipe: Pipeline,
    sink: Sink,
    pacer: Pacer,
    /// A frame was drawn since the last one handed over.
    pending: bool,
    seq: u64,
    watch: Option<Watch>,
}

impl Share {
    /// Set up the video hardware for `display`'s scanout buffers and listen for a
    /// viewer. Call after the buffers are final (after [`Display::scale_from`]).
    pub fn start(display: &Display, opts: &ShareOptions) -> Result<Share, String> {
        let (w, h) = display.size();
        let exported = display.export_buffers()?;
        let pitch = exported.first().ok_or("no scanout buffers")?.1;
        let stream = crate::film::fit((w, h), pipeline::ENCODER_MAX);
        let fps = opts.fps.unwrap_or_else(|| default_fps((w, h), stream));
        let config = Config {
            source: (w, h),
            pitch,
            stream,
            fps,
            bitrate: BITRATE,
            keyframe_every: fps * 2,
            force_isp: false,
            part: None,
        };
        let pipe = Pipeline::new(&config, exported.into_iter().map(|(fd, _)| fd).collect())?;
        for warning in &pipe.warnings {
            log::warn!("share: the encoder refused {warning}");
        }
        let sink = Sink::new(None, Some(opts.port))?;
        log::info!(
            "share: scanout buffers -> {}{} ({}), H.264 {}x{} at up to {fps} fps; viewers on TCP port {}",
            pipe.isp_card.as_ref().map_or(String::new(), |c| format!("{c} -> ")),
            pipe.encoder_card,
            v4l2::fourcc_name(pipe.input_format),
            stream.0,
            stream.1,
            opts.port,
        );
        Ok(Share { pipe, sink, pacer: Pacer::new(fps), pending: false, seq: 0, watch: None })
    }

    /// Before drawing into scanout buffer `index`: wait until the video hardware has
    /// finished reading it. Fails if the hardware has stalled.
    pub fn release(&mut self, index: usize) -> Result<(), String> {
        if !self.pipe.holds(index) {
            return Ok(());
        }
        let mut packets = Vec::new();
        let waited = self.pipe.release(index, &mut packets)?;
        if waited > Duration::from_millis(2) {
            log::debug!("share: waited {:.1} ms for buffer {index}", waited.as_secs_f64() * 1000.0);
        }
        self.send(packets)
    }

    /// Whether a viewer the user allowed is watching: only then does the video
    /// hardware read frames.
    pub fn watched(&self) -> bool {
        self.sink.watched()
    }

    /// A frame was drawn and flipped.
    pub fn drew(&mut self) {
        self.pending = true;
    }

    /// What the frame loop should `poll()` for.
    pub fn poll_fds(&self) -> Vec<libc::pollfd> {
        let mut fds = self.pipe.poll_fds();
        fds.extend(self.sink.poll_fds());
        fds
    }

    /// Viewers connecting (to ask the user about) and leaving, since the last call.
    pub fn take_events(&mut self) -> Vec<SinkEvent> {
        self.sink.take_events()
    }

    /// The user let viewer `id` watch: it replaces any viewer watching, starting at
    /// a keyframe of what's on screen now.
    pub fn admit(&mut self, id: u64, now: Instant) -> Result<(), String> {
        if !self.sink.admit(id) {
            return Ok(()); // it left while the user was deciding
        }
        self.end_watch(now);
        self.watch = Some(Watch::new(now));
        self.pending = true;
        self.pipe.force_keyframe()
    }

    /// The user turned viewer `id` away (or it may not ask yet): close it.
    pub fn reject(&mut self, id: u64) {
        self.sink.reject(id);
    }

    /// Take viewers in, collect coded frames and send them, and hand over the last
    /// frame drawn (scanout buffer `front`) if one is due.
    pub fn service(&mut self, front: Option<usize>, now: Instant) -> Result<(), String> {
        self.sink.accept();
        self.sink.read();
        let packets = self.pipe.pump(Duration::ZERO)?;
        self.send(packets)?;
        if self.sink.flush() {
            self.resync()?;
        }
        if !self.sink.watched() {
            self.end_watch(now);
            return Ok(());
        }
        if let Some(front) = front
            && self.pending
            && self.pipe.has_room(front)
            && self.pacer.take(now)
            && self.pipe.submit(front, self.seq)?
        {
            self.seq += 1;
            self.pending = false;
        }
        Ok(())
    }

    /// When [`Share::service`] next has a frame to hand over, if it is waiting only
    /// for the share rate. While the hardware is busy its fds wake the loop instead.
    pub fn next_wake(&self, front: Option<usize>, now: Instant) -> Option<Instant> {
        let front = front?;
        (self.pending && self.sink.watched() && self.pipe.has_room(front))
            .then(|| self.pacer.due().unwrap_or(now))
    }

    fn send(&mut self, packets: Vec<Packet>) -> Result<(), String> {
        for p in packets {
            if let Some(w) = &mut self.watch {
                w.frames += 1;
                w.bytes += p.data.len();
                w.keyframes += usize::from(p.keyframe);
                w.latency.push(p.latency);
            }
            if self.sink.send(&p.data, p.keyframe)? {
                self.resync()?;
            }
        }
        Ok(())
    }

    /// The viewer fell behind and its backlog was dropped: start it again from a
    /// keyframe of what's on screen.
    fn resync(&mut self) -> Result<(), String> {
        log::info!("share: the viewer fell behind; starting it again from a keyframe");
        self.pending = true;
        self.pipe.force_keyframe()
    }

    fn end_watch(&mut self, now: Instant) {
        if let Some(w) = self.watch.take() {
            log::info!("{}", w.summary(now));
        }
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.end_watch(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_faster_when_the_encoder_reads_the_screen_itself() {
        let fit = |s| crate::film::fit(s, pipeline::ENCODER_MAX);
        assert_eq!(default_fps((1920, 1080), fit((1920, 1080))), 30);
        assert_eq!(default_fps((1280, 800), fit((1280, 800))), 30);
        assert_eq!(default_fps((3440, 1440), fit((3440, 1440))), 15);
        assert_eq!(default_fps((3840, 2160), fit((3840, 2160))), 15);
    }

    #[test]
    fn percentiles_in_milliseconds() {
        let v: Vec<Duration> = (1..=100).map(Duration::from_millis).collect();
        assert_eq!(percentile(&v, 0.5), 51.0);
        assert_eq!(percentile(&v, 0.99), 99.0);
        assert_eq!(percentile(&[], 0.5), 0.0);
    }
}
