//! What an app shows, made into a PDF to print by a sandboxed `page-worker`.

use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bus_client::Client;
use bus_client::service::error;
use pages::Paper;
use pages::worker::{Done, Job, MAX_PDF, MAX_PICTURES, MEMORY, TIME, USER, read, write};
use print::printer::Media;
use protocol::print::{PrintPage, code};
use protocol::{BusError, db};
use serde_json::json;

use crate::Config;

/// The most pictures read for a page.
const MOST_PICTURES: usize = 200;

/// A page an app asked to print, and its pictures.
#[derive(Clone)]
pub struct Asked {
    page: PrintPage,
    /// By name, in lower case.
    pictures: Arc<Vec<(String, Vec<u8>)>>,
}

impl Asked {
    /// Read `page`'s pictures as `who`. One `who` can't read, or past what's allowed, is
    /// left out: a box is printed for it.
    pub async fn new(bus: &Client, who: &str, mut page: PrintPage) -> Asked {
        let mut pictures = Vec::new();
        let mut room = MAX_PICTURES;
        for (name, hash) in std::mem::take(&mut page.images).into_iter().take(MOST_PICTURES) {
            let mut params = json!({"hash": hash});
            if let Some(app) = who.strip_prefix("app:") {
                params["as"] = json!(app);
            }
            let reply = bus.request_with(db::SERVICE, db::method::GET_BLOB, params, Vec::new(), None).await;
            let Some(blob) = reply.ok().and_then(|mut r| r.fds.pop()) else { continue };
            let bytes = tokio::task::spawn_blocking(move || whole(blob, room)).await;
            let Ok(Ok(bytes)) = bytes else { continue };
            room -= bytes.len() as u64;
            pictures.push((name.to_ascii_lowercase(), bytes));
        }
        Asked { page, pictures: Arc::new(pictures) }
    }

    /// Its PDF, for `paper`.
    pub async fn make(self, config: &Config, paper: Paper) -> Result<pdfd::Fetched, BusError> {
        let program = config.page_worker.clone();
        let title = self.page.title.clone();
        let made = tokio::task::spawn_blocking(move || {
            let (mut child, sock) =
                pdfd::worker::spawn(&program, USER, MEMORY).map_err(|e| format!("no page-worker: {e}"))?;
            let made = self.talk(sock, paper);
            let ended = end(&mut child, made.is_ok());
            made.map_err(|e| match (e, ended) {
                (Failed::Said(why), _) => why,
                (Failed::Broke(e), _) if is_late(&e) => format!("it took over {} s", TIME.as_secs()),
                (Failed::Broke(_), Some(s)) if !s.success() => pdfd::worker::why_it_ended(s, MEMORY),
                (Failed::Broke(e), _) => format!("page-worker failed ({e})"),
            })
        });
        let (blob, pages) = made
            .await
            .map_err(|e| e.to_string())
            .and_then(|m| m)
            .map_err(|why| error(code::UNPRINTABLE, format!("it can't be printed: {why}")))?;
        Ok(pdfd::Fetched {
            blob,
            hash: None,
            title: Some(title).filter(|t| !t.trim().is_empty()),
            pages: Some(pages),
            picture: false,
        })
    }

    fn talk(&self, sock: UnixStream, paper: Paper) -> Result<(OwnedFd, u32), Failed> {
        let mut sock = Timed { sock, until: Instant::now() + TIME };
        let pictures = self.pictures.iter().map(|(name, b)| (name.clone(), b.len() as u64)).collect();
        write(&mut sock, &Job { page: self.page.clone(), paper, pictures })?;
        for (_, bytes) in self.pictures.iter() {
            sock.write_all(bytes)?;
        }
        let done: Done = read(&mut sock)?;
        if let Some(why) = done.error {
            let why = why.chars().filter(|c| !c.is_control()).take(200).collect();
            return Err(Failed::Said(why));
        }
        if done.len == 0 || done.len > MAX_PDF || done.pages == 0 || done.pages > pages::MAX_PAGES as u32 {
            return Err(Failed::Said("the worker's answer makes no sense".into()));
        }
        let mut pdf = pdfd::shm::buffer(0)?;
        if io::copy(&mut sock.take(done.len), &mut pdf)? != done.len {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        Ok((pdf.into(), done.pages))
    }
}

enum Failed {
    /// The worker says so, or what it says can't be.
    Said(String),
    Broke(io::Error),
}

impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Failed {
        Failed::Broke(e)
    }
}

/// The worker's socket, given up on at a time.
struct Timed {
    sock: UnixStream,
    until: Instant,
}

impl Timed {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(io::ErrorKind::TimedOut.into()) } else { Ok(Some(left)) }
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        open_still(self.sock.set_read_timeout(self.left()?))?;
        self.sock.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        open_still(self.sock.set_write_timeout(self.left()?))?;
        self.sock.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sock.flush()
    }
}

/// macOS refuses a timeout on a socket whose other end has closed, which can't keep
/// anyone waiting: what the worker said before it left is still there to read.
fn open_still(set: io::Result<()>) -> io::Result<()> {
    set.or_else(|e| if e.kind() == io::ErrorKind::InvalidInput { Ok(()) } else { Err(e) })
}

fn is_late(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// See the worker off, and how it ended if that was by itself.
fn end(child: &mut Child, well: bool) -> Option<std::process::ExitStatus> {
    if !well {
        // Its socket closes just before it's gone.
        for _ in 0..20 {
            if let Ok(Some(status)) = child.try_wait() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// A blob's bytes, if there are no more than `most`.
fn whole(blob: OwnedFd, most: u64) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::FileExt;
    let file = std::fs::File::from(blob);
    let len = file.metadata()?.len();
    if len > most {
        return Err(io::Error::other("too big"));
    }
    let mut bytes = vec![0; len as usize];
    file.read_exact_at(&mut bytes, 0)?;
    Ok(bytes)
}

/// A printer's paper as a page's, upright.
pub fn paper(media: &Media) -> Paper {
    let points = |v: u32| v as f32 * 72.0 / 2540.0;
    let (a, b) = (points(media.width), points(media.height));
    Paper { width: a.min(b), height: a.max(b) }
}

/// Whether two papers are the same but for rounding.
pub fn near(a: Paper, b: Paper) -> bool {
    (a.width - b.width).abs() < 3.0 && (a.height - b.height).abs() < 3.0
}
