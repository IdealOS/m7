//! A file on a web server, read as if it were here ([`HttpFile`]): `Read` and
//! `Seek` (and symphonia's `MediaSource`) over HTTP `Range` requests, for
//! videod and audiod to play a stream from a Jellyfin server as they play a
//! file.
//!
//! A thread of its own reads ahead of where the reader is, up to [`AHEAD`]
//! bytes, over one connection held open, so playing doesn't wait on the network
//! a read at a time and a short stall doesn't show. It keeps [`BEHIND`] bytes
//! already read, for the small steps back a demuxer takes. A seek outside what
//! it holds starts a new request there. A dropped connection is opened again
//! where it left off, a few times, before a read fails; a read that waits longer
//! than [`Config::stall`] fails too, so a dead server doesn't hang the player.
//! A read kept waiting a while is told to a [`Waiting`], so a player can say
//! it's buffering rather than look stuck.
//!
//! The URL may carry a token (Jellyfin's `api_key`): it's never logged.
//!
//! [`HttpStream`] reads a stream the server makes as it goes, which has no
//! length and can't seek.

mod live;
pub use live::HttpStream;

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How far ahead of the reader the thread reads, in bytes.
pub const AHEAD: u64 = 16 * 1024 * 1024;
/// How much already read is kept, in bytes.
pub const BEHIND: u64 = 2 * 1024 * 1024;
/// A seek forward by no more than this past what's held waits for the thread
/// to read up to it, rather than starting a new request.
const SKIP: u64 = 1024 * 1024;
/// What the thread reads at a time.
const CHUNK: usize = 64 * 1024;
/// A read kept waiting this long is told to the file's [`Waiting`]: shorter
/// waits (a new request after a seek, on a quick network) aren't worth showing.
pub const WAIT_TOLD: Duration = Duration::from_millis(300);

/// Whether a read is being kept waiting on the network (for longer than
/// [`WAIT_TOLD`]): the reader's position isn't read yet, the connection is
/// being opened again, or the server has gone quiet. Shared by every
/// [`HttpFile`] [`HttpFile::watched_by`] it, and told to whoever asked with
/// [`Waiting::on_change`] as it changes, from the reading thread.
#[derive(Clone, Default)]
pub struct Waiting(Arc<Mutex<Watch>>);

type Tell = Box<dyn Fn(bool) + Send>;

#[derive(Default)]
struct Watch {
    waiting: bool,
    tell: Option<Tell>,
    /// The latest file watched, and its length.
    file: Option<(Shared, u64)>,
}

impl Waiting {
    /// Call `tell` with each change from now on, and at once if a read is waiting
    /// already. It's called with a lock held: it must be quick and not read the file.
    pub fn on_change(&self, tell: impl Fn(bool) + Send + 'static) {
        let mut w = self.0.lock().expect("httpfile waiting");
        if w.waiting {
            tell(true);
        }
        w.tell = Some(Box::new(tell));
    }

    /// Whether a read is waiting now.
    pub fn is_waiting(&self) -> bool {
        self.0.lock().expect("httpfile waiting").waiting
    }

    /// Say whether a read is waiting: for a reader of a kind of its own.
    pub fn tell(&self, waiting: bool) {
        self.set(waiting);
    }

    /// How much of the file watched has been read ahead of its reader, as a part of
    /// all of it; 1 if that's the rest. `None` before there's a file.
    pub fn ahead(&self) -> Option<f64> {
        let (shared, len) = self.0.lock().expect("httpfile waiting").file.clone()?;
        let s = shared.0.lock().expect("httpfile state");
        if s.restart.is_some() {
            return Some(0.0);
        }
        if s.eof {
            return Some(1.0);
        }
        let end = s.start + s.buf.len() as u64;
        Some(end.saturating_sub(s.want) as f64 / len.max(1) as f64)
    }

    fn set(&self, waiting: bool) {
        let mut w = self.0.lock().expect("httpfile waiting");
        if w.waiting != waiting {
            w.waiting = waiting;
            if let Some(tell) = &w.tell {
                tell(waiting);
            }
        }
    }
}

/// How patient to be.
#[derive(Debug, Clone)]
pub struct Config {
    /// Connecting, and the server answering a request.
    pub connect: Duration,
    /// Connecting again, while reading: shorter, so that once a network that was
    /// lost is back a new try finds it soon, rather than the last one's next packet,
    /// each sent twice as long after the one before.
    pub reconnect: Duration,
    /// How long a read waits for bytes before it fails.
    pub stall: Duration,
    /// Tries at a request before giving up: each failure waits a little longer.
    pub retries: u32,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            connect: Duration::from_secs(10),
            reconnect: Duration::from_secs(3),
            stall: Duration::from_secs(30),
            retries: 10,
        }
    }
}

/// What the reader and the thread share.
#[derive(Default)]
struct State {
    /// Where `buf` starts in the file.
    start: u64,
    buf: VecDeque<u8>,
    /// Where the reader is: the thread reads up to `AHEAD` past it.
    want: u64,
    /// Start again from here (a seek outside what's held).
    restart: Option<u64>,
    /// Bumped by each restart, so bytes from the connection before don't land.
    generation: u64,
    /// The thread read to the end of the file.
    eof: bool,
    /// Why the thread gave up, if it did.
    error: Option<String>,
    /// The reader is gone: the thread stops.
    closed: bool,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

/// A file on a web server, read from where it's asked.
pub struct HttpFile {
    shared: Shared,
    pos: u64,
    len: u64,
    stall: Duration,
    waiting: Waiting,
}

/// The path and host of a URL, for messages: no query string (it may hold a token).
fn shown(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

/// An agent that finds `.local` names (a Jellyfin server at `tv.local`) over mDNS.
/// It waits `connect` for a connection.
fn agent(config: &Config, connect: Duration) -> ureq::Agent {
    mdns::agent(
        ureq::Agent::config_builder()
            .timeout_connect(Some(connect))
            .timeout_recv_response(Some(config.connect))
            .http_status_as_error(false)
            .user_agent("idealos-httpfile")
            .build(),
    )
}

/// GET `url` from byte `from`: the response, checked to be the part asked for.
fn get_from(agent: &ureq::Agent, url: &str, from: u64) -> Result<ureq::http::Response<ureq::Body>, String> {
    let resp = agent
        .get(url)
        .header("Range", &format!("bytes={from}-"))
        .call()
        .map_err(|e| format!("reading {}: {e}", shown(url)))?;
    match resp.status().as_u16() {
        206 => Ok(resp),
        // The whole file, from a server that ignores Range: only right from the top.
        200 if from == 0 => Ok(resp),
        200 => Err(format!("{} can't be read from the middle (no Range support)", shown(url))),
        s => Err(format!("{} answered {s}", shown(url))),
    }
}

/// Read all of `url`, no more than `most` bytes of it, from a server that may take
/// `patience` to start answering (it's making what's asked for).
pub fn get(url: &str, most: u64, patience: Duration) -> Result<Vec<u8>, String> {
    let config = Config { connect: patience, ..Config::default() };
    let failed = |e: &dyn std::fmt::Display| format!("reading {}: {e}", shown(url));
    let resp = agent(&config, Config::default().connect)
        .get(url)
        .config()
        .timeout_recv_body(Some(patience))
        .build()
        .call()
        .map_err(|e| failed(&e))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("{} answered {status}", shown(url)));
    }
    let mut out = Vec::new();
    resp.into_body().into_reader().take(most + 1).read_to_end(&mut out).map_err(|e| failed(&e))?;
    if out.len() as u64 > most {
        return Err(format!("{} is too big", shown(url)));
    }
    Ok(out)
}

/// The file's length, from a `Content-Range: bytes a-b/LEN` or a `Content-Length`.
fn length_of(resp: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok());
    if let Some(range) = header("content-range") {
        return range.rsplit('/').next().and_then(|n| n.trim().parse().ok());
    }
    if resp.status().as_u16() == 200 {
        return header("content-length").and_then(|n| n.trim().parse().ok());
    }
    None
}

impl HttpFile {
    /// Open `url`: ask for its length (the server must take `Range`), and start
    /// reading from the top.
    pub fn open(url: &str) -> Result<HttpFile, String> {
        HttpFile::open_with(url, Config::default())
    }

    pub fn open_with(url: &str, config: Config) -> Result<HttpFile, String> {
        let first = get_from(&agent(&config, config.connect), url, 0)?;
        let agent = agent(&config, config.reconnect);
        let len = length_of(&first).ok_or_else(|| format!("{} doesn't say how long it is", shown(url)))?;
        let shared: Shared = Arc::default();
        let (s, u, c) = (shared.clone(), url.to_owned(), config.clone());
        std::thread::Builder::new()
            .name("httpfile".into())
            .spawn(move || fetch(s, agent, u, c, len, first))
            .map_err(|e| e.to_string())?;
        Ok(HttpFile { shared, pos: 0, len, stall: config.stall, waiting: Waiting::default() })
    }

    /// Tell `waiting` when this file's reads are kept waiting on the network.
    pub fn watched_by(mut self, waiting: Waiting) -> HttpFile {
        waiting.0.lock().expect("httpfile waiting").file = Some((self.shared.clone(), self.len));
        self.waiting = waiting;
        self
    }

    /// The file's length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Drop for HttpFile {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        lock.lock().expect("httpfile state").closed = true;
        cv.notify_all();
    }
}

impl Read for HttpFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut told = false;
        let r = self.read_waiting(out, &mut told);
        if told {
            self.waiting.set(false);
        }
        r
    }
}

impl HttpFile {
    /// Read, waiting for the thread to fetch it if need be: `told` is set if the
    /// wait was long enough to tell [`Waiting`].
    fn read_waiting(&mut self, out: &mut [u8], told: &mut bool) -> io::Result<usize> {
        if out.is_empty() || self.pos >= self.len {
            return Ok(0);
        }
        let (lock, cv) = &*self.shared;
        let mut s = lock.lock().expect("httpfile state");
        let began = Instant::now();
        let deadline = began + self.stall;
        loop {
            let end = s.start + s.buf.len() as u64;
            if self.pos >= s.start && self.pos < end {
                let at = (self.pos - s.start) as usize;
                let (a, b) = s.buf.as_slices();
                let src = if at < a.len() { &a[at..] } else { &b[at - a.len()..] };
                let n = src.len().min(out.len());
                out[..n].copy_from_slice(&src[..n]);
                self.pos += n as u64;
                s.want = self.pos;
                cv.notify_all();
                return Ok(n);
            }
            let held = s.restart.is_none() && self.pos >= s.start && self.pos <= end + SKIP;
            if !held && s.restart != Some(self.pos) {
                s.restart = Some(self.pos);
                s.generation += 1;
                s.error = None;
                s.want = self.pos;
                cv.notify_all();
            } else if held {
                s.want = self.pos;
                cv.notify_all();
            }
            if let Some(e) = s.error.clone().filter(|_| s.restart.is_none()) {
                return Err(io::Error::other(e));
            }
            if s.eof && s.restart.is_none() && self.pos >= end {
                return Ok(0);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "the server stopped sending"));
            }
            if !*told && now >= began + WAIT_TOLD {
                *told = true;
                self.waiting.set(true);
            }
            let until = if *told { deadline } else { (began + WAIT_TOLD).min(deadline) };
            s = cv.wait_timeout(s, until - now).expect("httpfile state").0;
        }
    }
}

impl Seek for HttpFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = pos.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "before the start"))?;
        Ok(self.pos)
    }
}

impl symphonia::core::io::MediaSource for HttpFile {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

/// The thread: keep `AHEAD` bytes read past where the reader is.
fn fetch(
    shared: Shared,
    agent: ureq::Agent,
    url: String,
    config: Config,
    len: u64,
    first: ureq::http::Response<ureq::Body>,
) {
    let (lock, cv) = &*shared;
    let mut body: Option<(u64, ureq::BodyReader<'static>)> = Some((0, first.into_body().into_reader()));
    let mut failures = 0u32;
    let mut chunk = vec![0u8; CHUNK];
    loop {
        // What to do next, decided under the lock.
        let (generation, from) = {
            let mut s = lock.lock().expect("httpfile state");
            loop {
                if s.closed {
                    return;
                }
                if let Some(at) = s.restart.take() {
                    s.start = at;
                    s.buf.clear();
                    s.eof = false;
                    s.error = None;
                    body = None;
                    failures = 0;
                }
                // Forget what's well behind the reader.
                let behind = s.want.saturating_sub(BEHIND);
                if behind > s.start {
                    let drop = ((behind - s.start) as usize).min(s.buf.len());
                    s.buf.drain(..drop);
                    s.start += drop as u64;
                }
                let end = s.start + s.buf.len() as u64;
                if end >= len {
                    s.eof = true;
                    cv.notify_all();
                } else if s.error.is_none() && end < s.want + AHEAD {
                    break (s.generation, end);
                }
                s = cv.wait(s).expect("httpfile state");
            }
        };
        // Read, without the lock.
        let got = match &mut body {
            Some((at, reader)) if *at == from => reader.read(&mut chunk).map_err(|e| e.to_string()),
            _ => match (Instant::now(), get_from(&agent, &url, from)) {
                (asked, Ok(resp)) => {
                    let mut reader = resp.into_body().into_reader();
                    let r = reader.read(&mut chunk).map_err(|e| e.to_string());
                    let ms = asked.elapsed().as_millis();
                    log::debug!("httpfile: a request from byte {from} gave its first bytes in {ms} ms");
                    body = Some((from, reader));
                    r
                }
                (_, Err(e)) => Err(e),
            },
        };
        let mut s = lock.lock().expect("httpfile state");
        if s.generation != generation || s.restart.is_some() {
            body = None;
            continue;
        }
        match got {
            Ok(0) => {
                // The server closed it before the end: open it again.
                body = None;
                failures += 1;
            }
            Ok(n) => {
                s.buf.extend(&chunk[..n]);
                if let Some((at, _)) = &mut body {
                    *at += n as u64;
                }
                failures = 0;
                cv.notify_all();
                continue;
            }
            Err(e) => {
                body = None;
                failures += 1;
                if failures > config.retries {
                    log::info!("httpfile: giving up: {e}");
                    s.error = Some(e);
                    cv.notify_all();
                    continue;
                }
                log::info!("httpfile: trying again ({failures}): {e}");
            }
        }
        if failures > config.retries {
            s.error = Some(format!("{} kept closing the connection", shown(&url)));
            cv.notify_all();
            continue;
        }
        drop(s);
        std::thread::sleep(Duration::from_millis(200 * u64::from(failures.min(5))));
    }
}
