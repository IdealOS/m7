//! Error type for the ZIM reader. Messages are meant to be shown to users.

use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Not a ZIM file")]
    NotZim,

    #[error("File not found: {0}")]
    NotFound(String),

    #[error("Unsupported ZIM version {0}.{1}")]
    UnsupportedVersion(u16, u16),

    #[error("Unsupported compression type {0}")]
    UnsupportedCompression(u8),

    #[error("The file is truncated or corrupt (tried to read past the end at offset {0})")]
    Truncated(u64),

    #[error("Corrupt ZIM file: {0}")]
    Corrupt(String),

    #[error("Redirect loop starting at entry {0}")]
    RedirectLoop(u32),

    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn corrupt(msg: impl Into<String>) -> Error {
    Error::Corrupt(msg.into())
}
