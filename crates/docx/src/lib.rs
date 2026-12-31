//! Word files (`.docx`) as the documents Writer keeps ([`Writing`]).
//!
//! [`read`] takes a file's bytes, which may be anyone's, so it runs in
//! `import-reader`'s sandbox, and has limits of its own: how much is unpacked
//! and how much XML makes how many elements ([`ooxml`]). What Writer
//! can't show is left out and counted ([`Writing::left_out`]), never dropped
//! silently. [`write()`] makes a file of a document.

mod look;
mod page;
mod read;
mod styles;
mod write;
mod writing;

pub use read::read;
pub use write::write;
pub use writing::{Cell, Column, Image, Look, Page, Para, Picture, Run, Table, Writing};

pub use ooxml::MAX_FILE;
/// The largest a document may be, as JSON: what Writer keeps (its `MAX_DATA`).
pub const MAX_DATA: usize = 900_000;

/// Why a file can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It needs a password.
    Locked,
    /// It's a `.doc`, from Word 2003 or before.
    Old,
    /// It isn't a Word file, or it's damaged.
    NotWord,
    /// It's over a limit, packed or unpacked.
    TooBig,
    /// It has more text than one of Writer's documents may.
    TooLong,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::Locked => "it needs a password. Save it without one in Word, then open that",
            Error::Old => "it's an old .doc file. Save it as .docx in Word, then open that",
            Error::NotWord => "it isn't a Word file, or it's damaged",
            Error::TooBig => "it's too big to read",
            Error::TooLong => "it's too long for one Writer document",
        })
    }
}

impl std::error::Error for Error {}

impl From<ooxml::Error> for Error {
    fn from(e: ooxml::Error) -> Error {
        match e {
            ooxml::Error::Locked => Error::Locked,
            ooxml::Error::Old => Error::Old,
            ooxml::Error::Damaged => Error::NotWord,
            ooxml::Error::TooBig => Error::TooBig,
        }
    }
}
