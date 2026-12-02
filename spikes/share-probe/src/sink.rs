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
use std::io::{ErrorKind, Write};
use std::net::{TcpListener, TcpStream};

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
                eprintln!("share-probe: viewer {addr} joined");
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
        loop {
            if v.backlog.is_empty() {
                return Ok(false);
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
                        return Ok(true);
                    }
                    return Ok(false);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        eprintln!("share-probe: viewer left");
        self.viewer = None;
        Ok(false)
    }

    pub fn serving(&self) -> bool {
        self.listener.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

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

    #[test]
    fn a_viewer_starts_at_a_keyframe() {
        let mut sink = Sink::new(None, Some(0)).unwrap();
        let port = sink.listener.as_ref().unwrap().local_addr().unwrap().port();
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut joined = false;
        for _ in 0..100 {
            if sink.accept() {
                joined = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(joined);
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
}
