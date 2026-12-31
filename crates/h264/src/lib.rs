//! H.264 (AVC) headers, for a decoder that only does the pixels.
//!
//! The Pi 4's H.264 decoder reads a stream by itself. Others, Intel's graphics among
//! them, have to be told with each picture the sequence's and picture's parameters,
//! every slice's header, and which decoded pictures each slice refers to. [`Sequence`]
//! works that out from a stream's access units, and says when each picture is to be
//! shown. Nothing here decodes, or touches a device.
//!
//! What it reads is whatever a file holds, so everything is checked as it's read:
//! input that breaks the standard gives an [`Error`], never a panic, and no count
//! read from it goes unlimited.
//!
//! - [`params`]: sequence and picture parameter sets.
//! - [`mod@slice`]: slice headers.
//! - [`sequence`]: following a stream picture by picture.
//!
//! A picture is a whole frame: interlaced video whose lines are mixed block by block
//! (MBAFF) is one too, but not video coded a field at a time. The Extended profile's
//! tools, and Baseline's for lossy networks (slice groups, slices in any order), aren't
//! handled either: hardware doesn't have them.

pub mod nal;
pub mod params;
pub mod sequence;
pub mod slice;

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

impl From<hevc::Error> for Error {
    fn from(e: hevc::Error) -> Error {
        match e {
            hevc::Error::Short => Error::Short,
            hevc::Error::Bad(what) => Error::Bad(what),
            hevc::Error::Unsupported(what) => Error::Unsupported(what),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Short => write!(f, "H.264 data ends too early"),
            Error::Bad(what) => write!(f, "broken H.264: {what}"),
            Error::Unsupported(what) => write!(f, "{what} isn't supported"),
        }
    }
}

impl std::error::Error for Error {}
