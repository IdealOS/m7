//! A file on a web server, read as if it were here ([`HttpFile`]): `Read` and
//! `Seek` (and symphonia's `MediaSource`) over HTTP `Range` requests, for
//! videod to play a film from a Jellyfin server as it plays a file.
//!
//! It's downloaded once however many read it: [`HttpFile::again`] is another
//! reader of it, and [`HttpFile::serve`] one in another process (audiod, for the
//! film's sound), which asks for bytes over a socket ([`Served`]) and never has
//! the address. What's downloaded is kept in memory by the block ([`cache`]). A
//! thread reads ahead of where the readers are, up to [`AHEAD`] bytes, over one
//! connection held open, so playing doesn't wait on the network a read at a time
//! and a short stall doesn't show. A seek to what isn't held starts a new
//! request there. A dropped connection is opened again where it left off, a few
//! times, before a read fails; a read that waits longer than [`Config::stall`]
//! fails too, so a dead server doesn't hang the player. A read kept waiting a
//! while is told to a [`Waiting`], so a player can say it's buffering rather than
//! look stuck.
//!
//! The URL may carry a token (Jellyfin's `api_key`): it's never logged.
//!
//! [`HttpStream`] reads a stream the server makes as it goes, which has no
//! length and can't seek.

mod cache;
mod live;
mod served;
pub use live::HttpStream;
pub use served::{Served, ServedFile};

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cache::{CHUNK, Cache, ReaderId};

/// How far ahead of its readers a file is read, in bytes: 24 s of a 16 Mbit/s film.
pub const AHEAD: u64 = 48 * 1024 * 1024;
/// How much already read is kept behind each reader at least, in bytes: for the small
/// steps back a demuxer takes, and the sound's reader a little behind the picture's.
pub const BEHIND: u64 = 4 * 1024 * 1024;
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
    /// The latest reader watched.
    file: Option<(Arc<Cache>, ReaderId)>,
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
    /// all of it; 1 if that's the rest, or as much as is ever read ahead. `None` before
    /// there's a file.
    pub fn ahead(&self) -> Option<f64> {
        let (cache, reader) = self.0.lock().expect("httpfile waiting").file.clone()?;
        cache.ahead(reader)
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

/// A reader of a file on a web server, from where it's asked. The download ends with
/// the last of them.
pub struct HttpFile {
    cache: Arc<Cache>,
    reader: ReaderId,
    pos: u64,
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
        let cache = Arc::new(Cache::new(len));
        let reader = cache.add(true);
        let (c, u, how) = (cache.clone(), url.to_owned(), config.clone());
        std::thread::Builder::new()
            .name("httpfile".into())
            .spawn(move || fetch(&c, &agent, &u, &how, first))
            .map_err(|e| e.to_string())?;
        Ok(HttpFile { cache, reader, pos: 0, stall: config.stall, waiting: Waiting::default() })
    }

    /// Another reader of the same download, from the top, watched as this one is.
    pub fn again(&self) -> HttpFile {
        let file = HttpFile {
            cache: self.cache.clone(),
            reader: self.cache.add(true),
            pos: 0,
            stall: self.stall,
            waiting: Waiting::default(),
        };
        file.watched_by(self.waiting.clone())
    }

    /// Tell `waiting` when this file's reads are kept waiting on the network.
    pub fn watched_by(mut self, waiting: Waiting) -> HttpFile {
        waiting.0.lock().expect("httpfile waiting").file = Some((self.cache.clone(), self.reader));
        self.waiting = waiting;
        self
    }

    /// What's told when this file's reads are kept waiting.
    pub fn waiting(&self) -> &Waiting {
        &self.waiting
    }

    /// The file's length in bytes.
    pub fn len(&self) -> u64 {
        self.cache.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Drop for HttpFile {
    fn drop(&mut self) {
        self.cache.remove(self.reader);
    }
}

impl Read for HttpFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut told = false;
        let r = self.cache.read(self.reader, self.pos, out, self.stall, || {
            told = true;
            self.waiting.set(true);
        });
        if told {
            self.waiting.set(false);
        }
        self.pos += *r.as_ref().unwrap_or(&0) as u64;
        r
    }
}

impl Seek for HttpFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = seek(self.pos, self.len(), to)?;
        Ok(self.pos)
    }
}

/// Where a seek `to` goes in a file of `len` bytes, from `pos`.
fn seek(pos: u64, len: u64, to: SeekFrom) -> io::Result<u64> {
    match to {
        SeekFrom::Start(n) => Some(n),
        SeekFrom::End(d) => len.checked_add_signed(d),
        SeekFrom::Current(d) => pos.checked_add_signed(d),
    }
    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "before the start"))
}

impl symphonia::core::io::MediaSource for HttpFile {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len())
    }
}

/// The thread: download what `cache` says its readers need next, until they're gone.
fn fetch(
    cache: &Cache,
    agent: &ureq::Agent,
    url: &str,
    config: &Config,
    first: ureq::http::Response<ureq::Body>,
) {
    // The connection: where it is in the file, and how much it's read.
    let mut body: Option<(u64, u64, ureq::BodyReader<'static>)> =
        Some((0, 0, first.into_body().into_reader()));
    let mut failures = 0u32;
    let mut chunk = vec![0u8; CHUNK as usize];
    while let Some(from) = cache.next(body.as_ref().map(|(at, run, _)| (*at, *run))) {
        let got = match &mut body {
            Some((at, _, reader)) if *at == from => reader.read(&mut chunk).map_err(|e| e.to_string()),
            _ => {
                // The old connection first, so that it's not still sending.
                body = None;
                let asked = Instant::now();
                get_from(agent, url, from).and_then(|resp| {
                    let mut reader = resp.into_body().into_reader();
                    let r = reader.read(&mut chunk).map_err(|e| e.to_string());
                    let ms = asked.elapsed().as_millis();
                    log::debug!("httpfile: a request from byte {from} gave its first bytes in {ms} ms");
                    body = Some((from, 0, reader));
                    r
                })
            }
        };
        let error = match got {
            Ok(n) if n > 0 => {
                cache.add_bytes(from, &chunk[..n]);
                if let Some((at, run, _)) = &mut body {
                    *at += n as u64;
                    *run += n as u64;
                }
                failures = 0;
                continue;
            }
            // The server closed it before the end: open it again.
            Ok(_) => format!("{} kept closing the connection", shown(url)),
            Err(e) => e,
        };
        body = None;
        failures += 1;
        if failures > config.retries {
            log::info!("httpfile: giving up: {error}");
            cache.fail(error);
            failures = 0;
            continue;
        }
        log::info!("httpfile: trying again ({failures}): {error}");
        std::thread::sleep(Duration::from_millis(200 * u64::from(failures.min(5))));
    }
}
