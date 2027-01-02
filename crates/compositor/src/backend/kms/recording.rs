//! Recording the screen, in whichever way the machine can: the Pi's video hardware reads
//! the scanout buffers itself ([`Recorder`]); elsewhere the GPU converts each frame, and
//! it's read back for an encoder that takes it from memory ([`crate::recorder`]).

use std::io::PipeReader;
use std::time::Instant;

use super::display::Display;
use super::share::record::{self, Recorder};
use crate::film::{self, Area, Finishing, Shown};
use crate::headless::Offscreen;

pub enum Recording {
    Scanout(Box<Recorder>),
    Grabbed(Box<crate::recorder::Recorder>),
}

/// Whether this machine codes video in a way this can use.
pub fn available() -> bool {
    record::available() || grabs()
}

/// Whether recording copies the scanout buffers.
pub fn grabs() -> bool {
    !record::available() && h264_encoder::available()
}

impl Recording {
    /// Of the `part` of the screen, or all, with the `sound` audiod writes to a pipe.
    pub fn start(
        display: &Display,
        target: &Offscreen,
        part: Option<Area>,
        sound: Option<PipeReader>,
    ) -> Result<Recording, String> {
        let dir = film::dir();
        if record::available() {
            return Recorder::start(display, part, &dir, sound).map(|r| Recording::Scanout(Box::new(r)));
        }
        crate::recorder::Recorder::start(target.device(), target.queue(), display.size(), part, &dir, sound)
            .map(|r| Recording::Grabbed(Box::new(r)))
    }

    /// Before drawing into scanout buffer `index`: wait until it's been read.
    pub fn release(&mut self, index: usize) -> Result<(), String> {
        match self {
            Recording::Scanout(r) => r.release(index),
            // The GPU copied it before anything it's told to do after.
            Recording::Grabbed(_) => Ok(()),
        }
    }

    /// A frame was drawn into scanout buffer `frame` and flipped; the recording is to have
    /// what's `shown` of it.
    pub fn drew(&mut self, frame: Option<&wgpu::TextureView>, shown: Shown) -> Result<(), String> {
        match self {
            Recording::Scanout(r) => return r.drew(shown),
            Recording::Grabbed(r) => {
                if let Some(frame) = frame {
                    r.drawn(frame.texture(), shown);
                }
            }
        }
        Ok(())
    }

    pub fn poll_fds(&self) -> Vec<libc::pollfd> {
        match self {
            Recording::Scanout(r) => r.poll_fds(),
            Recording::Grabbed(_) => Vec::new(),
        }
    }

    /// It can't go on: the disk is nearly full, or something failed.
    pub fn is_over(&self) -> bool {
        match self {
            Recording::Scanout(r) => r.is_over(),
            Recording::Grabbed(r) => r.is_over(),
        }
    }

    /// Hand over what's on screen (scanout buffer `front`) if it's time to.
    pub fn service(&mut self, front: Option<usize>, now: Instant) -> Result<(), String> {
        match self {
            Recording::Scanout(r) => r.service(front, now),
            Recording::Grabbed(r) => {
                r.service(now);
                Ok(())
            }
        }
    }

    /// When [`Recording::service`] next has something to do, if nothing else wakes the loop.
    pub fn next_wake(&self, front: Option<usize>, now: Instant) -> Option<Instant> {
        match self {
            Recording::Scanout(r) => r.next_wake(front, now),
            Recording::Grabbed(r) => r.next_wake(),
        }
    }

    /// Stop, with the pictures handed over so far.
    pub fn finish(self) -> Finishing {
        match self {
            Recording::Scanout(r) => r.finish(),
            Recording::Grabbed(r) => r.finish(),
        }
    }
}
