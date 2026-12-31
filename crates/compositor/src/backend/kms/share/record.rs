//! Recording the screen to a file, with the hardware and the scanout buffers that sharing
//! uses. The frame loop drives it as it does a [`super::Share`], which can run beside it:
//! each has the video hardware read the frame for itself.
//!
//! A recording has every tick's picture, at a steady rate, whether or not anything was
//! drawn since the last: a still screen costs next to nothing coded, and what cuts the
//! video can count on frames being evenly spaced.

use std::path::Path;
use std::time::{Duration, Instant};

use super::pipeline::{self, Config, Pipeline};
use super::v4l2;
use crate::backend::kms::display::Display;
use crate::film::{Film, Finishing};

/// High enough to keep text sharp at 1080p, as sharing's is.
const BITRATE: u32 = 8_000_000;
const FPS: u32 = 30;
/// How long to wait at the end for pictures the hardware still has.
const LAST: Duration = Duration::from_millis(300);

pub struct Recorder {
    pipe: Pipeline,
    film: Film,
    /// When the first picture was handed over.
    began: Option<Instant>,
    /// The next tick to hand over a picture for, and ticks there was no room for.
    next: u64,
    missed: u64,
    /// A frame was drawn since it started, with all there is to see in it.
    drew: bool,
}

/// Whether this machine codes video in a way this can use.
pub fn available() -> bool {
    v4l2::find("bcm2835-codec-encode").is_ok()
}

/// The tick at `since` the start.
fn tick(since: Duration) -> u64 {
    (since.as_nanos() * u128::from(FPS) / 1_000_000_000) as u64
}

/// When tick `n` starts, from the start.
fn starts(n: u64) -> Duration {
    // Rounded up, so that it's that tick by then.
    Duration::from_nanos((n * 1_000_000_000).div_ceil(u64::from(FPS)))
}

impl Recorder {
    /// Set up the video hardware for `display`'s scanout buffers, and a file in `dir`.
    pub fn start(display: &Display, dir: &Path) -> Result<Recorder, String> {
        let source = display.size();
        let exported = display.export_buffers()?;
        let pitch = exported.first().ok_or("no scanout buffers")?.1;
        let stream = pipeline::fit_stream(source, pipeline::ENCODER_MAX);
        let config = Config {
            source,
            pitch,
            stream,
            fps: FPS,
            bitrate: BITRATE,
            keyframe_every: FPS,
            force_isp: false,
        };
        let pipe = Pipeline::new(&config, exported.into_iter().map(|(fd, _)| fd).collect())?;
        for warning in &pipe.warnings {
            log::warn!("recording: the encoder refused {warning}");
        }
        let film = Film::start(dir, stream, FPS)?;
        log::info!("recording: {}x{} at {FPS} fps", stream.0, stream.1);
        Ok(Recorder { pipe, film, began: None, next: 0, missed: 0, drew: false })
    }

    /// Before drawing into scanout buffer `index`: wait until it's been read.
    pub fn release(&mut self, index: usize) -> Result<(), String> {
        let mut packets = Vec::new();
        if self.pipe.holds(index) {
            self.pipe.release(index, &mut packets)?;
        }
        self.keep(packets);
        Ok(())
    }

    /// A frame was drawn and flipped.
    pub fn drew(&mut self) {
        self.drew = true;
    }

    pub fn poll_fds(&self) -> Vec<libc::pollfd> {
        self.pipe.poll_fds()
    }

    /// It can't go on: see [`Film::is_over`].
    pub fn is_over(&self) -> bool {
        self.film.is_over()
    }

    /// Collect coded pictures, and hand over what's on screen (scanout buffer `front`) if
    /// it's time to.
    pub fn service(&mut self, front: Option<usize>, now: Instant) -> Result<(), String> {
        let packets = self.pipe.pump(Duration::ZERO)?;
        self.keep(packets);
        let Some(front) = front.filter(|_| self.drew) else { return Ok(()) };
        let at = self.began.map_or(0, |began| tick(now.saturating_duration_since(began)));
        if at >= self.next && self.pipe.has_room(front) && self.pipe.submit(front, at)? {
            self.began.get_or_insert(now);
            self.missed += at - self.next;
            self.next = at + 1;
        }
        Ok(())
    }

    /// When [`Recorder::service`] next has a picture to hand over, if it waits only for
    /// that: while the hardware is busy its fds wake the loop instead.
    pub fn next_wake(&self, front: Option<usize>, now: Instant) -> Option<Instant> {
        let front = front.filter(|_| self.drew)?;
        self.pipe.has_room(front).then(|| self.began.map_or(now, |began| began + starts(self.next)))
    }

    /// Stop, with the pictures handed over so far.
    pub fn finish(mut self) -> Finishing {
        match self.pipe.drain(LAST) {
            Ok(packets) => self.keep(packets),
            Err(e) => log::warn!("recording: the last pictures: {e}"),
        }
        log::info!("recording: {} ticks, {} of them missed", self.next, self.missed);
        self.film.finish()
    }

    fn keep(&self, packets: Vec<pipeline::Packet>) {
        for p in packets {
            self.film.add(p.data, p.seq);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_has_started_when_its_time_comes() {
        for n in [0, 1, 2, 29, 30, 31, 107_999, 1_000_003] {
            assert_eq!(tick(starts(n)), n);
            assert_eq!(tick(starts(n + 1) - Duration::from_nanos(1)), n);
        }
    }
}
