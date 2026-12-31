//! H.265 (HEVC) headers, for a decoder that only does the pixels.
//!
//! The Pi 4's HEVC block is stateless: with each picture it has to be told the
//! sequence's and picture's parameters, every slice's header, and which decoded
//! pictures it refers to. [`Sequence`] works that out from a stream's access units,
//! and says when each picture is to be shown. Nothing here decodes, or touches a
//! device.
//!
//! What it reads is whatever a file holds, so everything is checked as it's read:
//! input that breaks the standard gives an [`Error`], never a panic, and no count
//! read from it goes unlimited.
//!
//! - [`nal`]: the units a stream is made of, and finding them.
//! - [`params`]: sequence and picture parameter sets.
//! - [`slice`]: slice segment headers.
//! - [`config`]: the record MP4 and Matroska files keep the parameter sets in.
//!
//! A still picture (HEIC) is a stream of one: its record's parameter sets, then one
//! access unit.

pub mod bits;
pub mod config;
pub mod nal;
pub mod params;
pub mod sequence;
pub mod slice;

pub use config::Config;
pub use params::{Pps, Sps};
pub use sequence::{Picture, Reference, Sequence, Slice, Step};

/// Why something couldn't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It ends too early.
    Short,
    /// It breaks the standard; what's wrong in it.
    Bad(&'static str),
    /// It may be fine, but isn't handled here.
    Unsupported(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Short => write!(f, "H.265 data ends too early"),
            Error::Bad(what) => write!(f, "broken H.265: {what}"),
            Error::Unsupported(what) => write!(f, "{what} isn't supported"),
        }
    }
}

impl std::error::Error for Error {}
