//! Video decoded and coded by a PC's graphics, through libva.
//!
//! libva and a driver for it (Intel's, `iHD`) are in an image only when it's built with
//! them, as they add about 46 MB and the codecs are covered by patents. So nothing links
//! libva: [`sys::Lib::system`] opens it at run time, and where it isn't there no video is
//! decoded this way.
//!
//! The graphics only do the pixels. For each picture the driver is told the parameter
//! sets, each slice's header and which decoded pictures it refers to. Working those out
//! is the `h264` and `hevc` crates' part, putting them in libva's structures [`fill`]'s,
//! and [`decoder`] keeps the pictures: which can be written over, and which is shown next.
//!
//! - [`sys`]: libva's functions and structures.
//! - [`fill`]: a codec's stream, and a picture as libva is told of it.
//! - [`decoder`]: a stream's pictures decoded and given out in the order they're shown.
//! - [`encoder`]: pictures coded as H.264, with [`headers`] of our own.
//! - [`tiles`]: a frame in tiles read by the CPU.

pub mod decoder;
pub mod encoder;
pub mod fill;
pub mod graphics;
pub mod headers;
pub mod sys;
pub mod tiles;
