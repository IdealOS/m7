//! A stream a server makes as it's read, such as Jellyfin converting a film's
//! sound ([`HttpStream`]): read once from the top, with no length and no seeking.
//! To start somewhere else, the caller asks the server for a new stream.
//!
//! A thread reads ahead of the reader, up to [`AHEAD`] bytes, so
//! a short stall on the network doesn't show; a read that waits longer than
//! [`Config::stall`] fails. A connection that drops ends the stream (it can't be
//! picked up where it left off).

use std::io::{self, Read};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::Duration;

use crate::{Config, agent, shown};

/// How far ahead of the reader the thread reads, in bytes.
const AHEAD: usize = 16 * 1024 * 1024;
/// What the thread reads at a time.
const CHUNK: usize = 64 * 1024;

/// A stream read once from the top.
pub struct HttpStream {
    // In a mutex only so that it's Sync, as symphonia asks: one reader uses it.
    chunks: Mutex<Receiver<Result<Vec<u8>, String>>>,
    held: Vec<u8>,
    at: usize,
    done: bool,
    stall: Duration,
}

impl HttpStream {
    pub fn open(url: &str) -> Result<HttpStream, String> {
        HttpStream::open_with(url, Config::default())
    }

    /// GET `url`, and read its body on a thread of its own.
    pub fn open_with(url: &str, config: Config) -> Result<HttpStream, String> {
        let resp = agent(&config, config.connect)
            .get(url)
            .call()
            .map_err(|e| format!("reading {}: {e}", shown(url)))?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(format!("{} answered {status}", shown(url)));
        }
        let (tx, chunks) = sync_channel(AHEAD / CHUNK);
        let body = resp.into_body().into_reader();
        let name = shown(url).to_owned();
        std::thread::Builder::new()
            .name("httpstream".into())
            .spawn(move || pump(body, tx, name))
            .map_err(|e| e.to_string())?;
        Ok(HttpStream {
            chunks: Mutex::new(chunks),
            held: Vec::new(),
            at: 0,
            done: false,
            stall: config.stall,
        })
    }
}

/// Read `body` into `tx` until it ends, fails, or the reader is gone.
fn pump(mut body: impl Read, tx: SyncSender<Result<Vec<u8>, String>>, name: String) {
    loop {
        let mut chunk = vec![0; CHUNK];
        match body.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                chunk.truncate(n);
                if tx.send(Ok(chunk)).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                log::info!("httpfile: {name} stopped: {e}");
                let _ = tx.send(Err(format!("reading {name}: {e}")));
                return;
            }
        }
    }
}

impl Read for HttpStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at >= self.held.len() {
            if self.done || out.is_empty() {
                return Ok(0);
            }
            let next = self.chunks.get_mut().unwrap_or_else(|e| e.into_inner()).recv_timeout(self.stall);
            match next {
                Ok(Ok(chunk)) => {
                    self.held = chunk;
                    self.at = 0;
                }
                Ok(Err(e)) => {
                    self.done = true;
                    return Err(io::Error::other(e));
                }
                Err(RecvTimeoutError::Disconnected) => self.done = true,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "the server stopped sending"));
                }
            }
        }
        let n = out.len().min(self.held.len() - self.at);
        out[..n].copy_from_slice(&self.held[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl io::Seek for HttpStream {
    fn seek(&mut self, _: io::SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "a live stream can't seek"))
    }
}

impl symphonia::core::io::MediaSource for HttpStream {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}
