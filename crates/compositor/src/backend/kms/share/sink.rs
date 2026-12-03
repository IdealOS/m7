//! Where the coded frames go: a file and/or one viewer over TCP.
//!
//! The stream is raw H.264 Annex B, which players take as is:
//! `ffplay -probesize 32 -analyzeduration 0 -flags low_delay -framedrop -f h264 tcp://PI:5901`.
//! (Not `-fflags nobuffer`: it throws away the keyframe the probe read, and a still
//! screen sends the next one many seconds later.)
//!
//! A viewer that connects is only asked about: it waits, getting nothing, until the
//! caller [`Sink::admit`]s it (the user allowed it) or [`Sink::reject`]s it. The
//! caller hears of viewers joining and leaving from [`Sink::take_events`]. One
//! viewer watches and one waits at a time; a newer one waiting replaces an older
//! one waiting, and the one watching is replaced only once the new one is admitted.
//!
//! The socket never blocks the frame loop. A viewer starts at a keyframe (the encoder
//! is asked for one when it connects), and one that falls more than [`MAX_BACKLOG`]
//! behind has its backlog dropped and waits for the next keyframe, so a slow network
//! costs frames, not latency.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicU64, Ordering};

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

/// Viewer ids, unique for the life of the process (sharing can stop and start).
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A viewer joining or leaving, for the caller.
#[derive(Debug, Clone, PartialEq)]
pub enum SinkEvent {
    /// Viewer `id` connected from `address` and waits to be admitted or rejected.
    Joined { id: u64, address: String },
    /// Viewer `id` disconnected, or was replaced, while waiting or watching.
    Left { id: u64 },
}

/// A viewer that connected and waits for the user's answer.
struct Asking {
    id: u64,
    stream: TcpStream,
}

struct Viewer {
    id: u64,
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
    asking: Option<Asking>,
    events: Vec<SinkEvent>,
    pub stats: Stats,
}

/// Read and drop whatever `stream` has (a viewer sends nothing). Returns false
/// once it has closed.
fn drain(stream: &mut TcpStream) -> bool {
    let mut junk = [0u8; 256];
    loop {
        match stream.read(&mut junk) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
            Err(_) => return false,
        }
    }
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
        Ok(Sink { file, listener, viewer: None, asking: None, events: Vec::new(), stats: Stats::default() })
    }

    /// Take in viewers connecting; each becomes a [`SinkEvent::Joined`], waiting to
    /// be admitted.
    pub fn accept(&mut self) {
        let Some(l) = &self.listener else { return };
        while let Ok((stream, addr)) = l.accept() {
            let _ = stream.set_nonblocking(true);
            let _ = stream.set_nodelay(true);
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            log::info!("share: viewer {id} connected from {addr}; waiting for the user");
            if let Some(old) = self.asking.replace(Asking { id, stream }) {
                self.events.push(SinkEvent::Left { id: old.id });
            }
            self.events.push(SinkEvent::Joined { id, address: addr.to_string() });
        }
    }

    /// Viewers joining and leaving since the last call.
    pub fn take_events(&mut self) -> Vec<SinkEvent> {
        std::mem::take(&mut self.events)
    }

    /// Let waiting viewer `id` watch, in place of any viewer watching. Returns
    /// whether it was still there (the caller should ask the encoder for a keyframe).
    pub fn admit(&mut self, id: u64) -> bool {
        let Some(a) = self.asking.take_if(|a| a.id == id) else { return false };
        log::info!("share: viewer {id} allowed");
        let viewer = Viewer { id, stream: a.stream, backlog: Vec::new(), waiting: true };
        if let Some(old) = self.viewer.replace(viewer) {
            self.events.push(SinkEvent::Left { id: old.id });
        }
        self.stats.viewers += 1;
        true
    }

    /// Turn waiting viewer `id` away: its connection closes.
    pub fn reject(&mut self, id: u64) {
        if self.asking.take_if(|a| a.id == id).is_some() {
            log::info!("share: viewer {id} turned away");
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

    /// Notice viewers closing: a viewer sends nothing, so a readable socket is it
    /// closing (or junk, which is dropped).
    pub fn read(&mut self) {
        if let Some(a) = &mut self.asking
            && !drain(&mut a.stream)
        {
            log::info!("share: viewer {} left before the user answered", a.id);
            self.events.push(SinkEvent::Left { id: a.id });
            self.asking = None;
        }
        if let Some(v) = &mut self.viewer
            && !drain(&mut v.stream)
        {
            self.leave();
        }
    }

    fn leave(&mut self) {
        if let Some(v) = self.viewer.take() {
            log::info!("share: viewer {} left", v.id);
            self.events.push(SinkEvent::Left { id: v.id });
        }
    }

    pub fn serving(&self) -> bool {
        self.listener.is_some()
    }

    /// A viewer is admitted and watching.
    pub fn watched(&self) -> bool {
        self.viewer.is_some()
    }

    /// What to `poll()` for: the listener for viewers joining, the viewer waiting
    /// for closing, and the viewer watching for closing and, while it has a backlog,
    /// for room to write.
    pub fn poll_fds(&self) -> Vec<libc::pollfd> {
        let mut fds = Vec::new();
        if let Some(l) = &self.listener {
            fds.push(libc::pollfd { fd: l.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        if let Some(v) = &self.viewer {
            let out = if v.backlog.is_empty() { 0 } else { libc::POLLOUT };
            fds.push(libc::pollfd { fd: v.stream.as_raw_fd(), events: libc::POLLIN | out, revents: 0 });
        }
        if let Some(a) = &self.asking {
            fds.push(libc::pollfd { fd: a.stream.as_raw_fd(), events: libc::POLLIN, revents: 0 });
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

    /// Connect a viewer to `sink` and wait until it has joined. Returns the client
    /// end and the viewer's id.
    fn connect(sink: &mut Sink) -> (TcpStream, u64) {
        let port = sink.listener.as_ref().unwrap().local_addr().unwrap().port();
        let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        for _ in 0..100 {
            sink.accept();
            for e in sink.take_events() {
                if let SinkEvent::Joined { id, address } = e {
                    assert!(address.starts_with("127.0.0.1:"), "{address}");
                    return (client, id);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the viewer never joined");
    }

    /// A sink listening on a free port, with a viewer connected to it and admitted.
    fn joined() -> (Sink, TcpStream) {
        let mut sink = Sink::new(None, Some(0)).unwrap();
        let (client, id) = connect(&mut sink);
        assert!(sink.admit(id));
        (sink, client)
    }

    #[test]
    fn a_viewer_gets_nothing_until_admitted() {
        let mut sink = Sink::new(None, Some(0)).unwrap();
        let (mut client, id) = connect(&mut sink);
        assert!(!sink.watched());
        let key = [SPS, PPS, IDR].concat();
        sink.send(&key, true).unwrap();
        client.set_nonblocking(true).unwrap();
        let mut buf = [0u8; 64];
        assert!(
            matches!(client.read(&mut buf), Err(e) if e.kind() == ErrorKind::WouldBlock),
            "nothing sent while it waits"
        );
        assert!(!sink.admit(id + 1000), "not a viewer that's waiting");
        assert!(sink.admit(id));
        assert!(sink.watched());
        sink.send(&key, true).unwrap();
        client.set_nonblocking(false).unwrap();
        let mut got = vec![0; key.len()];
        client.read_exact(&mut got).unwrap();
        assert_eq!(got, key);
    }

    #[test]
    fn a_rejected_viewer_is_closed_and_a_newer_one_replaces_one_waiting() {
        let mut sink = Sink::new(None, Some(0)).unwrap();
        let (mut first, a) = connect(&mut sink);
        let (_second, b) = connect(&mut sink);
        assert!(!sink.admit(a), "replaced by the newer one");
        let mut buf = [0u8; 8];
        assert_eq!(first.read(&mut buf).unwrap(), 0, "closed");
        sink.reject(b);
        assert!(!sink.admit(b));
        assert!(!sink.watched());
    }

    #[test]
    fn a_viewer_leaving_while_it_waits_is_noticed() {
        let mut sink = Sink::new(None, Some(0)).unwrap();
        let (client, id) = connect(&mut sink);
        assert_eq!(sink.poll_fds().len(), 2, "the listener and the viewer waiting");
        drop(client);
        for _ in 0..100 {
            sink.read();
            if sink.take_events() == [SinkEvent::Left { id }] {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the viewer leaving went unnoticed");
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
                assert!(matches!(sink.take_events()[..], [SinkEvent::Left { .. }]));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the viewer leaving went unnoticed");
    }
}
