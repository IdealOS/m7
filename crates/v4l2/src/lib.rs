//! The Pi 4's codecs through V4L2: the device wrapper ([`device`], whose items are
//! re-exported here), the stateful H.264 decoder ([`decoder`]), splitting an H.264
//! stream into the access units the decoder takes ([`annexb`]), and the stateless HEVC
//! decoder ([`hevc_decoder`]).
//!
//! The device and decoders are Linux only. [`annexb`], and what the HEVC decoder is told
//! ([`hevc_controls`]), how its frames are laid out ([`columns`]) and which buffer holds which picture ([`pictures`]), are plain
//! bytes and bookkeeping and build anywhere, so they're tested off the device.

pub mod annexb;
pub mod columns;
#[cfg(target_os = "linux")]
pub mod decoder;
#[cfg(target_os = "linux")]
pub mod device;
pub mod hevc_controls;
#[cfg(target_os = "linux")]
pub mod hevc_decoder;
pub mod pictures;

#[cfg(target_os = "linux")]
pub use device::*;
