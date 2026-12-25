//! A download read by another process: [`HttpFile::serve`] answers it over a
//! socket, whose other end that process reads with a [`Served`].
//!
//! The server says the file's length first. Then each read is asked for with a
//! place (8 bytes) and how much (4), and answered with how much there is (4)
//! and the bytes, or [`FAILED`], a length and why not. Numbers are little-endian.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::HttpFile;
use crate::cache::{Cache, ReaderId};

/// Said in place of a count: the read failed.
const FAILED: u32 = u32::MAX;
/// The most given at a time.
const MOST: u32 = 256 * 1024;
/// How much longer than the file's own patience its reader waits for an answer.
const GRACE: Duration = Duration::from_secs(10);

impl HttpFile {
    /// A socket another process can read the file from, for as long as there's an
    /// [`HttpFile`] of it here.
    pub fn serve(&self) -> io::Result<OwnedFd> {
        let (ours, theirs) = UnixStream::pair()?;
        let (cache, stall) = (self.cache.clone(), self.stall);
        std::thread::Builder::new().name("httpfile-serve".into()).spawn(move || {
            let reader = cache.add(false);
            // It ends when the other end closes, or the file does.
            let _ = answer(&cache, reader, ours, stall);
            cache.remove(reader);
        })?;
        Ok(theirs.into())
    }
}

fn answer(cache: &Cache, reader: ReaderId, mut to: UnixStream, stall: Duration) -> io::Result<()> {
    to.write_all(&cache.len().to_le_bytes())?;
    let mut out = Vec::new();
    loop {
        let (mut at, mut most) = ([0; 8], [0; 4]);
        to.read_exact(&mut at)?;
        to.read_exact(&mut most)?;
        out.resize(u32::from_le_bytes(most).min(MOST) as usize, 0);
        match cache.read(reader, u64::from_le_bytes(at), &mut out, stall, || {}) {
            Ok(n) => {
                to.write_all(&(n as u32).to_le_bytes())?;
                to.write_all(&out[..n])?;
            }
            Err(e) => {
                let why = e.to_string();
                to.write_all(&FAILED.to_le_bytes())?;
                to.write_all(&(why.len() as u32).to_le_bytes())?;
                to.write_all(why.as_bytes())?;
            }
        }
    }
}

/// A file another process downloads, through the socket from its [`HttpFile::serve`].
#[derive(Clone)]
pub struct Served {
    socket: Arc<Mutex<UnixStream>>,
    len: u64,
}

impl Served {
    /// Blocks until the other end says how long the file is.
    pub fn open(socket: OwnedFd) -> io::Result<Served> {
        let mut socket = UnixStream::from(socket);
        socket.set_read_timeout(Some(crate::Config::default().stall + GRACE))?;
        let mut len = [0; 8];
        socket.read_exact(&mut len)?;
        Ok(Served { socket: Arc::new(Mutex::new(socket)), len: u64::from_le_bytes(len) })
    }

    /// A reader of it, from the top.
    pub fn file(&self) -> ServedFile {
        ServedFile { from: self.clone(), pos: 0 }
    }

    /// Whether this is the same download as `other`.
    pub fn is(&self, other: &Served) -> bool {
        Arc::ptr_eq(&self.socket, &other.socket)
    }

    fn read_at(&self, at: u64, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || at >= self.len {
            return Ok(0);
        }
        let mut s = self.socket.lock().expect("served file");
        let r = ask(&mut s, at, out);
        if r.is_err() {
            // An answer given up on may still come: nothing after it would be right.
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        r?.map_err(io::Error::other)
    }
}

/// Ask for a read: what it gave, or why it failed there; an error if the socket did.
fn ask(s: &mut UnixStream, at: u64, out: &mut [u8]) -> io::Result<Result<usize, String>> {
    let most = out.len().min(MOST as usize);
    let mut ask = [0; 12];
    ask[..8].copy_from_slice(&at.to_le_bytes());
    ask[8..].copy_from_slice(&(most as u32).to_le_bytes());
    s.write_all(&ask)?;
    let mut number = || -> io::Result<u32> {
        let mut n = [0; 4];
        s.read_exact(&mut n)?;
        Ok(u32::from_le_bytes(n))
    };
    let n = number()?;
    if n == FAILED {
        let mut why = vec![0; number()?.min(4096) as usize];
        s.read_exact(&mut why)?;
        return Ok(Err(String::from_utf8_lossy(&why).into_owned()));
    }
    let given = out.get_mut(..n as usize).ok_or_else(|| io::Error::other("more than was asked for"))?;
    s.read_exact(given)?;
    Ok(Ok(n as usize))
}

/// A reader of a [`Served`].
pub struct ServedFile {
    from: Served,
    pos: u64,
}

impl Read for ServedFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read_at(self.pos, out)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for ServedFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = crate::seek(self.pos, self.from.len, to)?;
        Ok(self.pos)
    }
}

impl symphonia::core::io::MediaSource for ServedFile {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.from.len)
    }
}
