//! Frames to H.264, with whatever encoder the machine has.
//!
//! For now that's the Pi 4's video hardware (`bcm2835-codec-encode`). Elsewhere
//! [`Encoder::open`] fails, and says why, so ask it before offering anything that needs
//! an encoder.
//!
//! ```no_run
//! use h264_encoder::{Config, Encoder, Frame, Profile};
//! # fn main() -> Result<(), String> {
//! # let (y, uv) = (vec![0; 1280 * 720], vec![128; 1280 * 360]);
//! let mut encoder = Encoder::open(&Config {
//!     width: 1280,
//!     height: 720,
//!     fps: 30,
//!     bitrate: 8_000_000,
//!     keyframe_every: 30,
//!     profile: Profile::High,
//! })?;
//! let frame = Frame::Nv12 { y: &y, y_stride: 1280, uv: &uv, uv_stride: 1280 };
//! let mut packets = encoder.encode(frame, 0, false)?;
//! packets.extend(encoder.finish()?);
//! # Ok(())
//! # }
//! ```
//!
//! What comes out is Annex B, a [`Packet`] for each frame, in the order the frames went
//! in: there are no B-frames. SPS and PPS come before every keyframe, and every keyframe
//! is an IDR, so a stream can be cut at any of them or joined to another there.
//!
//! The screen sharing in the compositor drives the same hardware itself, as it hands over
//! the display's own buffers without waiting for them.

mod nv12;
#[cfg(target_os = "linux")]
mod pi;

use std::os::fd::BorrowedFd;

/// The most a side can be, and the most 16-pixel blocks a frame can have: 1080p, either
/// way up.
const MAX_SIDE: u32 = 1920;
const MAX_BLOCKS: u32 = 120 * 68;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Main,
    High,
}

/// What to make. None of it changes while an encoder lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// The visible size, which is even: H.264 in 4:2:0 can't show an odd one. The
    /// encoder pads to whole blocks itself and the stream says what to crop.
    pub width: u32,
    pub height: u32,
    /// What the bitrate is worked out for. Frames needn't come at this rate.
    pub fps: u32,
    /// Bits a second, to aim for.
    pub bitrate: u32,
    /// A keyframe at least every this many frames.
    pub keyframe_every: u32,
    pub profile: Profile,
}

impl Config {
    fn check(&self) -> Result<(), String> {
        let (w, h) = (self.width, self.height);
        if w == 0 || h == 0 || !w.is_multiple_of(2) || !h.is_multiple_of(2) {
            return Err(format!("{w}x{h} can't be coded: both sides must be even"));
        }
        if w.max(h) > MAX_SIDE || w.div_ceil(16) * h.div_ceil(16) > MAX_BLOCKS {
            return Err(format!("{w}x{h} is more than the encoder takes (1920x1080)"));
        }
        if self.fps == 0 || self.bitrate == 0 || self.keyframe_every == 0 {
            return Err("the frame rate, bitrate and keyframe distance can't be 0".into());
        }
        Ok(())
    }
}

/// A picture to code, in 4:2:0. A stride is the bytes from one row to the next. An
/// encoder takes either dma-bufs or pictures in memory: the first frame settles which.
#[derive(Debug, Clone, Copy)]
pub enum Frame<'a> {
    /// A plane of luma, and one of U and V in turn.
    Nv12 { y: &'a [u8], y_stride: usize, uv: &'a [u8], uv_stride: usize },
    /// Three planes.
    Planar { y: &'a [u8], y_stride: usize, u: &'a [u8], v: &'a [u8], uv_stride: usize },
    /// NV12 in a dma-buf, read where it is: the luma from its start, `stride` bytes a row
    /// for both planes, and the chroma after `rows` rows (the height, with any padding).
    /// Every frame is laid out as the first is.
    DmaBuf { fd: BorrowedFd<'a>, stride: u32, rows: u32 },
}

/// A coded frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// Annex B; a keyframe's starts with its SPS and PPS.
    pub data: Vec<u8>,
    /// What [`Encoder::encode`] was given with the frame.
    pub at: u64,
    pub keyframe: bool,
}

pub struct Encoder {
    #[cfg(target_os = "linux")]
    pi: pi::Encoder,
    /// There's no making one.
    #[cfg(not(target_os = "linux"))]
    never: std::convert::Infallible,
}

impl Encoder {
    /// The machine's encoder, set up for `config`. Fails where there's none.
    pub fn open(config: &Config) -> Result<Encoder, String> {
        config.check()?;
        #[cfg(target_os = "linux")]
        return Ok(Encoder { pi: pi::Encoder::open(config)? });
        #[cfg(not(target_os = "linux"))]
        Err("there's no video encoder for this machine".into())
    }

    /// Code `frame`, as a keyframe if `keyframe`. `at` is the caller's own (a time, or a
    /// number), handed back with the packet. Waits until the encoder has read the frame,
    /// whose memory is the caller's again then. What's returned is the packets that are
    /// ready, which may be none, or an earlier frame's.
    #[cfg_attr(not(target_os = "linux"), expect(unused_variables))]
    pub fn encode(&mut self, frame: Frame, at: u64, keyframe: bool) -> Result<Vec<Packet>, String> {
        #[cfg(target_os = "linux")]
        return self.pi.encode(frame, at, keyframe);
        #[cfg(not(target_os = "linux"))]
        match self.never {}
    }

    /// No more frames: the packets still to come.
    pub fn finish(self) -> Result<Vec<Packet>, String> {
        #[cfg(target_os = "linux")]
        return self.pi.finish();
        #[cfg(not(target_os = "linux"))]
        match self.never {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(width: u32, height: u32) -> Config {
        Config { width, height, fps: 30, bitrate: 1, keyframe_every: 30, profile: Profile::Main }
    }

    #[test]
    fn sizes_are_even_and_at_most_1080p_either_way_up() {
        for (w, h) in [(1920, 1080), (1080, 1920), (2, 2), (1366, 768)] {
            config(w, h).check().unwrap();
        }
        for (w, h) in [(1919, 1080), (1920, 1079), (0, 2), (1920, 1200), (2048, 16)] {
            config(w, h).check().unwrap_err();
        }
        Config { fps: 0, ..config(16, 16) }.check().unwrap_err();
    }
}
