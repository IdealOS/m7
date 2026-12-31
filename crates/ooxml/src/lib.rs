//! What Word and Excel files (`.docx`, `.xlsx`) have in common: a zip of parts, most of them
//! XML ([`Element`]), and the relationships between them ([`Package`]).
//!
//! A file may be anyone's, so there are limits to how much is unpacked, and to how much XML
//! makes how many elements. Reading one belongs in `import-reader`'s sandbox all the same.

mod package;
mod xml;

pub use package::{Link, Links, Package, packed};
pub use xml::Element;

/// The largest file read, in bytes.
pub const MAX_FILE: usize = 64 * 1024 * 1024;

/// Why a file can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It needs a password.
    Locked,
    /// It's of the kind Office made up to 2003.
    Old,
    /// It isn't such a file, or it's damaged.
    Damaged,
    /// It's over a limit, packed or unpacked.
    TooBig,
}
