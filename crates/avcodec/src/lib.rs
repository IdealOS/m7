//! Video decoded by the processor, through FFmpeg's libavcodec.
//!
//! For a PC whose graphics don't decode a video, or have no driver for it. libavcodec is
//! in an image only when it's built with it (it decodes codecs that patents cover), so
//! nothing links it: it's opened at run time, as [`va`] opens libva.
//!
//! - [`sys`]: libavcodec's functions, and the start of two structures.
//! - [`Decoder`]: a stream's pictures, in the order they're shown.
//! - [`shared`]: memory the processor writes and the graphics read.

mod decoder;
pub mod shared;
pub mod sys;

pub use decoder::{Codec, Decoder, Next, Picture};
