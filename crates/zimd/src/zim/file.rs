//! Positioned, thread-safe reads from a ZIM file.
//!
//! ZIM files can be 100+ GB, so nothing here reads the whole file. Every read
//! names its own offset (`pread` on Unix, `seek_read` on Windows), which means
//! one `File` can be shared by many threads without a lock or a shared cursor.
//!
//! We use positioned reads instead of mmap on purpose: if the file is truncated
//! or deleted while open, a read returns an error instead of crashing the
//! process with SIGBUS.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use super::error::{Error, Result};

pub struct ZimFile {
    file: File,
    len: u64,
}

impl ZimFile {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => Error::NotFound(path.display().to_string()),
            _ => Error::Io(e),
        })?;
        let len = file.metadata()?.len();
        Ok(Self { file, len })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// Fills `buf` from `offset`. Fails with `Truncated` past the end of the file.
    pub fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> Result<()> {
        let end = offset.checked_add(buf.len() as u64).ok_or(Error::Truncated(offset))?;
        if end > self.len {
            return Err(Error::Truncated(offset));
        }
        read_exact_at(&self.file, buf, offset).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => Error::Truncated(offset),
            _ => Error::Io(e),
        })
    }

    pub fn read_vec(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        let mut buf = vec![0; len];
        self.read_exact_at(&mut buf, offset)?;
        Ok(buf)
    }

    /// Reads up to `max` bytes from `offset`, stopping early at the end of the file.
    pub fn read_up_to(&self, offset: u64, max: usize) -> Result<Vec<u8>> {
        let available = self.len.saturating_sub(offset).min(max as u64) as usize;
        self.read_vec(offset, available)
    }

    pub fn read_u32(&self, offset: u64) -> Result<u32> {
        let mut b = [0; 4];
        self.read_exact_at(&mut b, offset)?;
        Ok(u32::from_le_bytes(b))
    }

    pub fn read_u64(&self, offset: u64) -> Result<u64> {
        let mut b = [0; 8];
        self.read_exact_at(&mut b, offset)?;
        Ok(u64::from_le_bytes(b))
    }

    /// A streaming `Read` over `[start, end)`, for feeding a decompressor.
    pub fn range_reader(&self, start: u64, end: u64) -> RangeReader<'_> {
        RangeReader { file: self, pos: start, end: end.min(self.len) }
    }
}

pub struct RangeReader<'a> {
    file: &'a ZimFile,
    pos: u64,
    end: u64,
}

impl Read for RangeReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = (self.end.saturating_sub(self.pos)).min(buf.len() as u64) as usize;
        if n == 0 {
            return Ok(0);
        }
        read_exact_at(&self.file.file, &mut buf[..n], self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
