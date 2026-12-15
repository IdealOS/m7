//! Sending a job while it's still being drawn: one thread writes pages, another
//! reads them as the body of a request. Unlike an ordinary pipe, the reader can tell
//! a finished job from one whose writer gave up, so half a job isn't sent as if it
//! were whole.

use std::io::{self, Read, Write};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

/// How much is written at once, and how many such pieces may wait.
const PIECE: usize = 64 * 1024;
const WAITING: usize = 4;

/// The two ends of a job.
pub fn pipe() -> (JobWriter, JobReader) {
    let (to, from) = sync_channel(WAITING);
    (
        JobWriter { to, piece: Vec::with_capacity(PIECE) },
        JobReader { from, piece: Vec::new(), at: 0, ended: false },
    )
}

pub struct JobWriter {
    to: SyncSender<Vec<u8>>,
    piece: Vec<u8>,
}

impl JobWriter {
    /// The job is complete. Dropping the writer without this fails the reader.
    pub fn finish(mut self) -> io::Result<()> {
        self.flush()?;
        self.send(Vec::new())
    }

    fn send(&self, piece: Vec<u8>) -> io::Result<()> {
        self.to
            .send(piece)
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the printer stopped taking the job"))
    }
}

impl Write for JobWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.piece.extend_from_slice(bytes);
        if self.piece.len() >= PIECE {
            self.flush()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.piece.is_empty() {
            return Ok(());
        }
        let piece = std::mem::replace(&mut self.piece, Vec::with_capacity(PIECE));
        self.send(piece)
    }
}

pub struct JobReader {
    from: Receiver<Vec<u8>>,
    piece: Vec<u8>,
    at: usize,
    ended: bool,
}

impl Read for JobReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at == self.piece.len() && !self.ended {
            self.piece = self.from.recv().map_err(|_| io::Error::other("the job broke off"))?;
            self.at = 0;
            self.ended = self.piece.is_empty();
        }
        let n = out.len().min(self.piece.len() - self.at);
        out[..n].copy_from_slice(&self.piece[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_job_is_read_whole() {
        let (mut w, mut r) = pipe();
        let bytes: Vec<u8> = (0..500_000u32).map(|i| i as u8).collect();
        let sent = bytes.clone();
        let writer = std::thread::spawn(move || {
            for part in sent.chunks(1000) {
                w.write_all(part).unwrap();
            }
            w.finish().unwrap();
        });
        let mut got = Vec::new();
        r.read_to_end(&mut got).unwrap();
        writer.join().unwrap();
        assert!(got == bytes);
        assert_eq!(r.read(&mut [0; 8]).unwrap(), 0, "and stays ended");
    }

    #[test]
    fn a_job_given_up_on_is_an_error_not_an_end() {
        let (mut w, mut r) = pipe();
        w.write_all(b"half a page").unwrap();
        w.flush().unwrap();
        drop(w);
        assert!(r.read_to_end(&mut Vec::new()).is_err());
    }

    #[test]
    fn a_writer_hears_that_nobody_is_reading() {
        let (mut w, r) = pipe();
        drop(r);
        assert_eq!(w.write_all(&vec![0; PIECE]).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }
}
