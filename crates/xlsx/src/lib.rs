//! Excel files (`.xlsx`) as what Sheets makes a spreadsheet of ([`Workbook`]), and back
//! ([`write()`]).
//!
//! [`read`] takes a file's bytes, which may be anyone's, so it runs in `import-reader`'s
//! sandbox, and there are limits to how much is unpacked ([`ooxml`]). A
//! formula comes with the answer Excel last had for it: Sheets works out what it can, and
//! keeps the answer to the rest. What Sheets has nothing for is left out and counted
//! ([`Workbook::left_out`]), never dropped silently.

mod chart;
mod format;
mod look;
mod names;
mod read;
mod write;

pub use chart::{Chart, Corner, Series};
pub use format::{Format, format_of};
pub use look::Look;
pub use read::{Cell, Sheet, Value, Workbook, read};
pub use write::write;

/// How many rows and columns one of Sheets' sheets has.
pub const ROWS: u32 = 10_000;
pub const COLUMNS: u32 = 256;
pub use ooxml::MAX_FILE;
/// The largest a document may be, as JSON: what Sheets keeps (its `MAX_DATA`).
pub const MAX_DATA: usize = 900_000;

/// Why a file can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It needs a password.
    Locked,
    /// It's an `.xls`, from Excel 2003 or before.
    Old,
    /// It isn't an Excel file, or it's damaged.
    NotExcel,
    /// It's over a limit.
    TooBig,
    /// It has more in it than one of Sheets' spreadsheets may.
    TooLong,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::Locked => "it needs a password. Save it without one in Excel, then open that",
            Error::Old => "it's an old .xls file. Save it as .xlsx in Excel, then open that",
            Error::NotExcel => "it isn't an Excel file, or it's damaged",
            Error::TooBig => "it's too big to read",
            Error::TooLong => "it's too long for one spreadsheet",
        })
    }
}

impl std::error::Error for Error {}

impl From<ooxml::Error> for Error {
    fn from(e: ooxml::Error) -> Error {
        match e {
            ooxml::Error::Locked => Error::Locked,
            ooxml::Error::Old => Error::Old,
            ooxml::Error::Damaged => Error::NotExcel,
            ooxml::Error::TooBig => Error::TooBig,
        }
    }
}
