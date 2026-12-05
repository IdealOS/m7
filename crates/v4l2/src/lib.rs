//! The Pi 4's codecs through V4L2 (`bcm2835-codec`): the device wrapper ([`device`],
//! whose items are re-exported here), the stateful H.264 decoder ([`decoder`]), and
//! splitting an H.264 stream into the access units the decoder takes ([`annexb`]).
//!
//! The device and decoder are Linux only; [`annexb`] is plain bytes and builds
//! anywhere, so a service's tests can run off the device.

pub mod annexb;
#[cfg(target_os = "linux")]
pub mod decoder;
#[cfg(target_os = "linux")]
pub mod device;

#[cfg(target_os = "linux")]
pub use device::*;
