//! Where the coded frames go: a file and/or one viewer over TCP.
//!
//! The stream is raw H.264 Annex B, which players take as is:
//! `ffplay -fflags nobuffer -flags low_delay -framedrop -f h264 tcp://PI:5901`.
//!
//! The socket never blocks the frame loop. A viewer starts at a keyframe (the encoder
//! is asked for one when it connects), and one that falls more than [`MAX_BACKLOG`]
//! behind has its backlog dropped and waits for the next keyframe, so a slow network
//! costs frames, not latency.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;

/// Bytes queued for a viewer before its backlog is dropped: about half a second at
/// 8 Mbit/s.
pub const MAX_BACKLOG: usize = 512 * 1024;

/// NAL unit types in an Annex B buffer, in order.
pub fn nal_types(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            if let Some(&header) = data.get(i + 3) {
                out.push(header & 0x1f);
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

/// A keyframe a viewer can start from: SPS (7), PPS (8) and an IDR slice (5).
pub fn self_contained(data: &[u8]) -> bool {
    let t = nal_types(data);
    [7, 8, 5].iter().all(|n| t.contains(n))
}

struct Viewer {
    stream: TcpStream,
    backlog: Vec<u8>,
    /// Waiting for a keyframe to start (again) from.
    waiting: bool,
}

#[derive(Default)]
pub struct Stats {
    pub viewers: usize,
    pub sent_bytes: u64,
    /// Times a viewer's backlog was dropped because it fell behind.
    pub resyncs: usize,
}

pub struct Sink {
    file: Option<File>,
    listener: Option<TcpListener>,
    viewer: Option<Viewer>,
    pub stats: Stats,
}

impl Sink {
    pub fn new(file: Option<&str>, port: Option<u16>) -> Result<Sink, String> {
        let file = file.map(|p| File::create(p).map_err(|e| format!("{p}: {e}"))).transpose()?;
        let listener = port
            .map(|port| {
                let l = TcpListener::bind(("0.0.0.0", port))
                    .map_err(|e| format!("listen on port {port}: {e}"))?;
                l.set_nonblocking(true).map_err(|e| e.to_string())?;
                Ok::<_, String>(l)
            })
            .transpose()?;
        Ok(Sink { file, listener, viewer: None, stats: Stats::default() })
    }

    /// Accept a waiting viewer, if any. Returns true when one joined (the caller
    /// should ask the encoder for a keyframe). A new viewer replaces the old one.
    pub fn accept(&mut self) -> bool {
        let Some(l) = &self.listener else { return false };
        match l.accept() {
            Ok((stream, addr)) => {
                let _ = stream.set_nonblocking(true);
                let _ = stream.set_nodelay(true);
                log::info!("share: viewer {addr} joined");
                self.viewer = Some(Viewer { stream, backlog: Vec::new(), waiting: true });
                self.stats.viewers += 1;
                true
            }
            Err(_) => false,
        }
    }

    /// Send one coded frame on. Returns true if a viewer needs a keyframe.
    pub fn send(&mut self, data: &[u8], keyframe: bool) -> Result<bool, String> {
        if let Some(f) = &mut self.file {
            f.write_all(data).map_err(|e| format!("write the stream file: {e}"))?;
        }
        let Some(v) = &mut self.viewer else { return Ok(false) };
        if v.waiting && !keyframe {
            return Ok(false);
        }
        v.waiting = false;
        v.backlog.extend_from_slice(data);
        Ok(self.flush())
    }

    /// Write as much of the viewer's backlog as the socket takes now. Returns true
    /// if the viewer fell too far behind and needs a keyframe.
    pub fn flush(&mut self) -> bool {
        let Some(v) = &mut self.viewer else { return false };
        loop {
            if v.backlog.is_empty() {
                return false;
            }
            match v.stream.write(&v.backlog) {
                Ok(0) => break,
                Ok(n) => {
                    self.stats.sent_bytes += n as u64;
                    v.backlog.drain(..n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if v.backlog.len() > MAX_BACKLOG {
                        v.backlog.clear();
                        v.waiting = true;
                        self.stats.resyncs += 1;
                        return true;
                    }
                    return false;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        self.leave();
        false
    }

    /// The viewer's socket is readable: a viewer sends nothing, so this is it
    /// closing (or junk, which is dropped).
    pub fn read(&mut self) {
        let Some(v) = &mut self.viewer else { return };
        let mut junk = [0u8; 256];
        loop {
            match v.stream.read(&mut junk) {
                Ok(0) => return self.leave(),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(_) => return self.leave(),
            }
        }
    }

    fn leave(&mut self) {
        log::info!("share: viewer left");
        self.viewer = None;
    }

    pub fn serving(&self) -> bool {
        self.listener.is_some()
    }

    /// A viewer is connected.
    pub fn watched(&self) -> bool {
        self.viewer.is_some()
    }

    /// What to `poll()` for: the listener for viewers joining, and the viewer for
    /// closing (readable) and, while it has a backlog, for room to write.
    pub fn poll_fds(&self) -> Vec<libc::pollfd> {
        let mut fds = Vec::new();
        if let Some(l) = &self.listener {
            fds.push(libc::pollfd { fd: l.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        if let Some(v) = &self.viewer {
            let out = if v.backlog.is_empty() { 0 } else { libc::POLLOUT };
            fds.push(libc::pollfd { fd: v.stream.as_raw_fd(), events: libc::POLLIN | out, revents: 0 });
        }
        fds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPS: &[u8] = &[0, 0, 0, 1, 0x67, 0x64, 0x00];
    const PPS: &[u8] = &[0, 0, 0, 1, 0x68, 0xee];
    const IDR: &[u8] = &[0, 0, 1, 0x65, 0x88, 0x84];
    const P: &[u8] = &[0, 0, 0, 1, 0x41, 0x9a];

    #[test]
    fn reads_nal_types() {
        let key = [SPS, PPS, IDR].concat();
        assert_eq!(nal_types(&key), vec![7, 8, 5]);
        assert!(self_contained(&key));
        assert_eq!(nal_types(P), vec![1]);
        assert!(!self_contained(P));
        assert!(nal_types(&[0, 0]).is_empty());
    }

    /// A sink listening on a free port, with a viewer connected to it.
    fn joined() -> (Sink, TcpStream) {
        let mut sink = Sink::new(None, Some(0)).unwrap();
        let port = sink.listener.as_ref().unwrap().local_addr().unwrap().port();
        let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        for _ in 0..100 {
            if sink.accept() {
                return (sink, client);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the viewer never joined");
    }

    #[test]
    fn a_viewer_starts_at_a_keyframe() {
        let (mut sink, mut client) = joined();
        assert!(sink.watched());
        let key = [SPS, PPS, IDR].concat();
        sink.send(P, false).unwrap(); // before any keyframe: not sent
        sink.send(&key, true).unwrap();
        sink.send(P, false).unwrap();
        let want = [key.as_slice(), P].concat();
        let mut got = vec![0; want.len()];
        client.read_exact(&mut got).unwrap();
        assert_eq!(got, want);
        assert_eq!(sink.stats.sent_bytes, want.len() as u64);
    }

    #[test]
    fn a_viewer_closing_is_noticed_without_sending() {
        let (mut sink, client) = joined();
        // Polled for closing, not yet for writing: nothing is queued.
        let events: Vec<i16> = sink.poll_fds().iter().map(|p| p.events).collect();
        assert_eq!(events, [libc::POLLIN, libc::POLLIN]);
        sink.read();
        assert!(sink.watched(), "nothing to read yet");
        drop(client);
        for _ in 0..100 {
            sink.read();
            if !sink.watched() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the viewer leaving went unnoticed");
    }
}
