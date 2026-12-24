//! The worker that reads one document for pdfd, `pdf-worker`, and the thread
//! in pdfd that drives it.
//!
//! pdfd starts the worker sandboxed (another user, no network, nowhere to write,
//! [`WORKER_MEMORY`] of address space), with one end of a socket pair as its
//! standard input, and sends it the document's bytes as a descriptor (`o`, then
//! the descriptor). The worker answers with the page count and sizes, then draws
//! the pages it's asked for (`r`, the page from 0, the width and the height, each
//! a big-endian u32), one at a time. Each answer is a length (big-endian u32), a
//! JSON [`Reply`], and for a page, its pixels.
//!
//! For selecting text it reads a page's lines and where they are (`t`, the page
//! from 0), answered with a header alone.
//!
//! For printing it draws a page on a whole sheet of paper instead (`p`, the page,
//! then a [`Sheet`] as words), and answers with the sheet's rows, grey or RGB, as
//! fast as they're read: a Letter sheet at 600 dpi is 135 MB as RGBA, which the
//! worker holds once and its reader never does. A JPEG or PNG is read too, as a
//! document of one page (`pdf::picture`), to print pictures.
//!
//! Everything the worker says is checked, as anything from a process that read
//! an untrusted file may be wrong. A page that kills the worker, or takes longer
//! than [`PAGE_TIME`], fails alone: the worker is started again for the next.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use pdf::Sheet;
use protocol::pdf::{MAX_SIZE_RUNS, MAX_TEXT_CHARS, PageSizes, TextLine, TextResult, size_runs};
use serde::{Deserialize, Serialize};

use crate::surface::Frame;

/// The address space a worker may use. Real documents took 47–157 MB on the
/// Pi 4 in Spike H; hostile ones asked for more than 1 GB.
pub const WORKER_MEMORY: u64 = 384 * 1024 * 1024;
/// The Unix user workers run as, when pdfd runs as root: it owns nothing.
pub const WORKER_USER: u32 = 61_001;
/// How long a page may take to draw: the slowest page that drew on the Pi 4 in
/// Spike H took 11.9 s.
pub const PAGE_TIME: Duration = Duration::from_secs(20);
/// How long a page may take to draw for printing: many more pixels than a screen's.
pub const SHEET_TIME: Duration = Duration::from_secs(120);
/// How long reading a page's text may take.
pub const TEXT_TIME: Duration = Duration::from_secs(20);
/// How long opening a document may take.
pub const OPEN_TIME: Duration = Duration::from_secs(30);
/// The biggest PDF a worker reads.
pub const MAX_PDF_BYTES: u64 = 128 * 1024 * 1024;
/// The most pages a document may say it has.
pub const MAX_PAGES: u32 = 100_000;
/// How long the reader must have stayed put before a page is drawn ahead. A page
/// being drawn can't be stopped, so one drawn ahead between two steps of a zoom, or
/// two jumps, holds up the page wanted next.
pub const AHEAD_AFTER: Duration = Duration::from_millis(300);
/// The longest reply header.
const MAX_HEADER: usize = 1024 * 1024;
/// How many pages in a row may fail before the document is given up on.
pub const MAX_FAILURES: u32 = 3;

/// What the worker says, before any pixels.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The PDF needs a password.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sizes: Option<Vec<PageSizes>>,
    /// A drawn page's size; its pixels follow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// A page's text, for `t`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<TextResult>,
}

fn failed(error: impl Into<String>) -> Reply {
    Reply { error: Some(error.into()), ..Reply::default() }
}

pub fn write_reply(mut out: impl Write, reply: &Reply, tail: &[u8]) -> io::Result<()> {
    let header = serde_json::to_vec(reply).map_err(io::Error::other)?;
    out.write_all(&(header.len() as u32).to_be_bytes())?;
    out.write_all(&header)?;
    out.write_all(tail)
}

fn read_header(mut input: impl Read) -> io::Result<Reply> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_HEADER {
        return Err(io::Error::other(format!("a {len}-byte reply")));
    }
    let mut header = vec![0; len];
    input.read_exact(&mut header)?;
    serde_json::from_slice(&header).map_err(io::Error::other)
}

// The worker's side.

/// Serve pdfd on `sock` until it closes it: open the document it sends, then
/// draw the pages it asks for.
pub fn serve(sock: &UnixStream) -> io::Result<()> {
    let mut first = [0u8; 1];
    let mut fds = Vec::new();
    if protocol::unix::recv_with_fds(sock.as_fd(), &mut first, &mut fds)? == 0 {
        return Ok(());
    }
    let (Some(fd), b'o') = (fds.pop(), first[0]) else {
        return Err(io::Error::other("pdfd didn't send a document"));
    };
    let (reply, doc) = open(&File::from(fd));
    write_reply(sock, &reply, &[])?;
    let Some(doc) = doc else { return Ok(()) };
    loop {
        let mut what = [0u8; 1];
        match (&*sock).read_exact(&mut what) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        let [page, width, height] = match what[0] {
            b'r' => read_words(sock)?,
            b'p' => {
                serve_sheet(sock, &doc)?;
                continue;
            }
            b't' => {
                let [page] = read_words(sock)?;
                write_reply(sock, &Reply { text: Some(page_text(&doc, page)), ..Reply::default() }, &[])?;
                continue;
            }
            _ => return Err(io::Error::other("pdfd asked for something unknown")),
        };
        let drawn = match &doc {
            Source::Pdf(doc) => doc.render(page as usize, width, height),
            Source::Picture(p) if page == 0 => p.render(width, height),
            Source::Picture(_) => None,
        };
        match drawn {
            Some((w, h, rgba)) => {
                write_reply(sock, &Reply { width: Some(w), height: Some(h), ..Reply::default() }, &rgba)?
            }
            None => write_reply(sock, &failed(format!("page {} has nothing to draw", page + 1)), &[])?,
        }
    }
}

/// Page `page`'s (from 0) lines and where they are, as many as [`MAX_TEXT_CHARS`]
/// allow. A picture has none; a turned page gives none yet.
fn page_text(doc: &Source, page: u32) -> TextResult {
    let Source::Pdf(doc) = doc else { return TextResult::default() };
    let index = page as usize;
    if doc.page_turned(index) {
        return TextResult { lines: Vec::new(), turned: true };
    }
    let mut chars = 0;
    let mut lines = Vec::new();
    for l in doc.page_lines(index).unwrap_or_default() {
        chars += l.xs.len();
        if chars > MAX_TEXT_CHARS {
            break;
        }
        let xs = l.xs.iter().map(|&x| x as f32).collect();
        lines.push(TextLine {
            text: l.text,
            x0: l.x0 as f32,
            y0: l.y0 as f32,
            x1: l.x1 as f32,
            y1: l.y1 as f32,
            xs,
        });
    }
    TextResult { lines, turned: false }
}

/// What the worker was sent: a PDF, or a picture, which is one page.
enum Source {
    Pdf(pdf::Document),
    Picture(pdf::picture::Picture),
}

/// `N` big-endian words.
fn read_words<const N: usize>(mut input: impl Read) -> io::Result<[u32; N]> {
    let mut words = [0; N];
    for word in &mut words {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes)?;
        *word = u32::from_be_bytes(bytes);
    }
    Ok(words)
}

/// A page on a sheet, as the words of a `p` request.
fn sheet_words(page: u32, s: &Sheet) -> [u32; 8] {
    let flags = [s.turned, s.mirror_x, s.mirror_y, s.gray];
    let flags = flags.iter().enumerate().map(|(i, &on)| u32::from(on) << i).sum();
    [page, s.width, s.height, s.x, s.y, s.page_width, s.page_height, flags]
}

/// The page and sheet those words ask for.
fn words_sheet([page, width, height, x, y, page_width, page_height, flags]: [u32; 8]) -> (u32, Sheet) {
    let on = |bit: u32| flags & (1 << bit) != 0;
    let (turned, mirror_x, mirror_y, gray) = (on(0), on(1), on(2), on(3));
    (page, Sheet { width, height, x, y, page_width, page_height, turned, mirror_x, mirror_y, gray })
}

/// Answer a `p` request: the sheet's size, then its rows.
fn serve_sheet(sock: &UnixStream, doc: &Source) -> io::Result<()> {
    let (page, sheet) = words_sheet(read_words(sock)?);
    let drawn = match doc {
        Source::Pdf(doc) => doc.draw_sheet(page as usize, sheet),
        Source::Picture(p) if page == 0 => p.draw_sheet(sheet),
        Source::Picture(_) => None,
    };
    let Some(drawn) = drawn else {
        return write_reply(sock, &failed(format!("page {} has nothing to print", page + 1)), &[]);
    };
    let size = Reply { width: Some(sheet.width), height: Some(sheet.height), ..Reply::default() };
    write_reply(sock, &size, &[])?;
    let mut out = io::BufWriter::with_capacity(64 * 1024, sock);
    drawn.rows(|row| out.write_all(row))?;
    out.flush()
}

/// Open the PDF or picture in `file`: the reply saying what it is, and the document.
fn open(file: &File) -> (Reply, Option<Source>) {
    let len = match file.metadata() {
        Ok(m) => m.len(),
        Err(e) => return (failed(format!("reading it: {e}")), None),
    };
    if len > MAX_PDF_BYTES {
        return (failed(format!("it's over {} MB", MAX_PDF_BYTES / (1024 * 1024))), None);
    }
    let mut bytes = vec![0; len as usize];
    // From the start whatever the descriptor's offset: an earlier worker read it too.
    if let Err(e) = file.read_exact_at(&mut bytes, 0) {
        return (failed(format!("reading it: {e}")), None);
    }
    if pdf::picture::is_picture(&bytes) {
        return match pdf::picture::Picture::read(&bytes) {
            Ok(p) => {
                let sizes = size_runs([p.page_size()]);
                let reply = Reply { pages: Some(1), sizes: Some(sizes), ..Reply::default() };
                (reply, Some(Source::Picture(p)))
            }
            Err(why) => (failed(why), None),
        };
    }
    match pdf::Document::open(bytes) {
        Ok(doc) => {
            let pages = doc.page_count().min(MAX_PAGES as usize);
            let sizes = size_runs((0..pages).map(|i| doc.page_size(i).unwrap_or((0.0, 0.0))));
            let reply = Reply { pages: Some(pages as u32), sizes: Some(sizes), ..Reply::default() };
            (reply, Some(Source::Pdf(doc)))
        }
        Err(pdf::OpenError::Locked) => (Reply { locked: true, ..Reply::default() }, None),
        Err(pdf::OpenError::Invalid) => (failed("it isn't a PDF that can be read"), None),
    }
}

// pdfd's side.

/// What a document has, as its worker said.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub pages: u32,
    pub sizes: Vec<PageSizes>,
}

impl Opened {
    /// The size of page `page` (from 1), in points.
    pub fn page_size(&self, page: u32) -> Option<(f32, f32)> {
        page_size(&self.sizes, page)
    }
}

/// The size of page `page` (from 1), in points, from a document's runs of sizes.
pub fn page_size(sizes: &[PageSizes], page: u32) -> Option<(f32, f32)> {
    let mut first = 1;
    for run in sizes {
        if page < first + run.count {
            return (page >= first).then_some((run.width, run.height));
        }
        first += run.count;
    }
    None
}

/// Why a document didn't open.
#[derive(Debug, Clone, PartialEq)]
pub enum OpenFailure {
    Locked,
    Unreadable(String),
}

/// A page as the worker drew it: width, height and RGBA.
pub type Drawn = (u32, u32, Vec<u8>);

/// The worker for one document, started again whenever it has failed.
pub struct Worker {
    program: PathBuf,
    /// The document's bytes, sent to each worker started.
    blob: OwnedFd,
    /// The address space it may use, in bytes.
    memory: u64,
    running: Option<(Child, UnixStream)>,
}

impl Worker {
    /// A worker that will run `program` (`pdf-worker`) on the PDF in `blob`,
    /// with `memory` bytes of address space ([`WORKER_MEMORY`] on the device).
    pub fn new(program: PathBuf, blob: OwnedFd, memory: u64) -> Worker {
        Worker { program, blob, memory, running: None }
    }

    /// Start the worker and open the document.
    pub fn open(&mut self) -> Result<Opened, OpenFailure> {
        self.stop();
        let (child, sock) = self.start().map_err(|e| OpenFailure::Unreadable(format!("no worker: {e}")))?;
        self.running = Some((child, sock));
        let sock = &self.running.as_ref().expect("started").1;
        let answer = sock.set_read_timeout(Some(OPEN_TIME)).and_then(|()| {
            let sent = protocol::unix::send_with_fds(sock.as_fd(), b"o", &[self.blob.as_fd()])?;
            if sent != 1 {
                return Err(io::Error::other("a short send"));
            }
            read_header(sock)
        });
        let reply = match answer {
            Ok(reply) => reply,
            Err(e) => return Err(OpenFailure::Unreadable(self.why(e, OPEN_TIME))),
        };
        let opened = checked_open(reply);
        if opened.is_err() {
            self.stop();
        }
        opened
    }

    /// Draw page `page` (from 0) to fit `width` × `height` pixels, starting the
    /// worker (and opening the document again) if it isn't running.
    pub fn render(&mut self, page: u32, width: u32, height: u32) -> Result<Drawn, String> {
        let sock = self.ready()?;
        let mut ask = vec![b'r'];
        for word in [page, width, height] {
            ask.extend(word.to_be_bytes());
        }
        let answer = sock.set_read_timeout(Some(PAGE_TIME)).and_then(|()| {
            (&*sock).write_all(&ask)?;
            let reply = read_header(sock)?;
            let (w, h) = match (reply.error, reply.width, reply.height) {
                (Some(e), ..) => return Ok(Err(clean(&e))),
                (None, Some(w), Some(h)) => (w, h),
                _ => return Err(io::Error::other("a reply with no page")),
            };
            // hayro may round a side up by a pixel; any more is nonsense.
            if w == 0 || h == 0 || w > width + 1 || h > height + 1 {
                return Err(io::Error::other(format!("a {w}x{h} page, asked for {width}x{height}")));
            }
            let mut rgba = vec![0; w as usize * h as usize * 4];
            (&*sock).read_exact(&mut rgba)?;
            Ok(Ok((w, h, rgba)))
        });
        match answer {
            Ok(drawn) => drawn,
            Err(e) => Err(self.why(e, PAGE_TIME)),
        }
    }

    /// Page `page`'s (from 0) text and where it is, starting the worker if it
    /// isn't running.
    pub fn text(&mut self, page: u32) -> Result<TextResult, String> {
        let sock = self.ready()?;
        let mut ask = vec![b't'];
        ask.extend(page.to_be_bytes());
        let answer = sock.set_read_timeout(Some(TEXT_TIME)).and_then(|()| {
            (&*sock).write_all(&ask)?;
            read_header(sock)
        });
        match answer {
            Ok(Reply { error: Some(e), .. }) => Err(clean(&e)),
            Ok(Reply { text: Some(t), .. }) => {
                checked_text(t).ok_or_else(|| "the worker's text made no sense".into())
            }
            Ok(_) => Err("a reply with no text".into()),
            Err(e) => Err(self.why(e, TEXT_TIME)),
        }
    }

    /// Draw page `page` (from 0) on `sheet` for a printer, giving `each` its rows
    /// in order. What `each` takes to accept a row (a printer out of paper) isn't
    /// held against the worker; if it fails, the rest of the sheet is dropped.
    pub fn print(
        &mut self,
        page: u32,
        sheet: &Sheet,
        mut each: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(), String> {
        let sock = self.ready()?;
        let mut ask = vec![b'p'];
        for word in sheet_words(page, sheet) {
            ask.extend(word.to_be_bytes());
        }
        let begun = sock.set_read_timeout(Some(SHEET_TIME)).and_then(|()| {
            (&*sock).write_all(&ask)?;
            let reply = read_header(sock)?;
            match (reply.error, reply.width, reply.height) {
                (Some(e), ..) => Ok(Err(clean(&e))),
                (None, Some(w), Some(h)) if (w, h) == (sheet.width, sheet.height) => Ok(Ok(())),
                _ => Err(io::Error::other("a reply with no sheet")),
            }
        });
        match begun {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(e) => return Err(self.why(e, SHEET_TIME)),
        }
        let mut input = io::BufReader::with_capacity(64 * 1024, sock);
        let mut row = vec![0; sheet.row_bytes()];
        for _ in 0..sheet.height {
            if let Err(e) = input.read_exact(&mut row) {
                return Err(self.why(e, SHEET_TIME));
            }
            if let Err(e) = each(&row) {
                self.stop();
                return Err(e.to_string());
            }
        }
        Ok(())
    }

    /// The running worker's socket, starting it (and opening the document again) if
    /// it isn't running.
    fn ready(&mut self) -> Result<&UnixStream, String> {
        if self.running.is_none() {
            self.open().map_err(|e| match e {
                OpenFailure::Locked => "the document is locked".to_owned(),
                OpenFailure::Unreadable(why) => why,
            })?;
        }
        Ok(&self.running.as_ref().expect("started").1)
    }

    /// Why the worker's answer broke off, for a person; it's stopped.
    fn why(&mut self, e: io::Error, limit: Duration) -> String {
        let ended = self.stop_after_exit();
        if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) {
            format!("it took over {} s", limit.as_secs())
        } else {
            ended.map_or_else(|| format!("the worker failed ({e})"), |s| why_it_ended(s, self.memory))
        }
    }

    fn start(&self) -> io::Result<(Child, UnixStream)> {
        spawn(&self.program, WORKER_USER, self.memory)
    }

    /// Stop the worker, if it's running.
    pub fn stop(&mut self) {
        if let Some((mut child, sock)) = self.running.take() {
            drop(sock);
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Stop the worker after its answer broke off, and how it ended if it ended by
    /// itself: its socket closes as it exits, so give it a moment to be gone.
    fn stop_after_exit(&mut self) -> Option<std::process::ExitStatus> {
        let (mut child, sock) = self.running.take()?;
        drop(sock);
        for _ in 0..20 {
            if let Ok(Some(status)) = child.try_wait() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = child.kill();
        let _ = child.wait();
        None
    }
}

/// Start `program` as Unix user `user`, in the tightest sandbox there is, with `memory`
/// bytes of address space and one end of a socket pair, whose other end is returned, as
/// its standard input.
pub fn spawn(program: &Path, user: u32, memory: u64) -> io::Result<(Child, UnixStream)> {
    let (ours, theirs) = UnixStream::pair()?;
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::from(OwnedFd::from(theirs))).stdout(Stdio::null()).current_dir("/");
    if std::env::var_os("IDEALOS_NO_SANDBOX").is_none() {
        use sandbox::{Limit, Sandbox, Spec};
        let limits =
            vec![(Limit::Memory, memory), (Limit::FileSize, 0), (Limit::OpenFiles, 16), (Limit::CoreSize, 0)];
        let sb = Sandbox::prepare(&Spec::for_helper(program, user, limits))?;
        if cfg!(target_os = "linux") && !sb.limits_files() {
            log::warn!("this kernel has no Landlock, so {} has no file limits", program.display());
        }
        use std::os::unix::process::CommandExt;
        // SAFETY: enter only makes system calls, between fork and exec.
        unsafe { cmd.pre_exec(move || sb.enter()) };
    } else {
        log::warn!("starting {} without a sandbox (IDEALOS_NO_SANDBOX)", program.display());
    }
    Ok((cmd.spawn()?, ours))
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What an `open` reply says, if it makes sense.
fn checked_open(reply: Reply) -> Result<Opened, OpenFailure> {
    if reply.locked {
        return Err(OpenFailure::Locked);
    }
    if let Some(e) = reply.error {
        return Err(OpenFailure::Unreadable(clean(&e)));
    }
    let nonsense = |why: &str| Err(OpenFailure::Unreadable(format!("the worker said {why}")));
    let (Some(pages), Some(sizes)) = (reply.pages, reply.sizes) else {
        return nonsense("nothing about the pages");
    };
    if pages == 0 {
        return Err(OpenFailure::Unreadable("it has no pages".into()));
    }
    if pages > MAX_PAGES || sizes.len() > MAX_SIZE_RUNS {
        return nonsense("too much");
    }
    if sizes.iter().map(|s| u64::from(s.count)).sum::<u64>() != u64::from(pages) {
        return nonsense("the sizes of a different number of pages");
    }
    // A page with no size (an empty crop box) is drawn as nothing, but laid out
    // as something: a US Letter page.
    let sizes = sizes
        .into_iter()
        .map(|s| {
            let ok = |v: f32| v.is_finite() && v > 0.0 && v < 1.0e6;
            if ok(s.width) && ok(s.height) { s } else { PageSizes { width: 612.0, height: 792.0, ..s } }
        })
        .collect();
    Ok(Opened { pages, sizes })
}

/// A page's text from the worker, if it makes sense: within [`MAX_TEXT_CHARS`],
/// every number finite and sensible, and a start for each character.
fn checked_text(t: TextResult) -> Option<TextResult> {
    let ok = |v: f32| v.is_finite() && v.abs() < 1.0e6;
    let mut chars = 0;
    for l in &t.lines {
        chars += l.xs.len();
        if chars > MAX_TEXT_CHARS
            || l.xs.len() != l.text.chars().count()
            || ![l.x0, l.y0, l.x1, l.y1].into_iter().chain(l.xs.iter().copied()).all(ok)
        {
            return None;
        }
    }
    Some(t)
}

/// A message from the worker, safe to show: no control characters, not too long.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(200).collect()
}

/// Why the worker ended, for a person: Rust aborts a process (SIGABRT) when an
/// allocation fails, which in the sandbox means the page asked for more than
/// the `memory` bytes the worker may have.
pub fn why_it_ended(status: std::process::ExitStatus, memory: u64) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.signal(), status.code()) {
        (Some(libc::SIGABRT), _) => {
            format!("it needs more than the {} MB of memory a document may use", memory / (1024 * 1024))
        }
        (Some(signal), _) => format!("the worker crashed on it, signal {signal}"),
        (None, Some(code)) => format!("the worker exited with {code}"),
        (None, None) => "the worker stopped".into(),
    }
}

/// A page to draw at a size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    /// From 1.
    pub page: u32,
    pub width: u32,
    pub height: u32,
}

/// What a document's thread does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Draw(Job),
    /// Draw a page nobody has asked for yet.
    Ahead(Job),
    /// Read page `n`'s (from 1) text.
    Text(u32),
}

/// What a document's thread is to do: read a page's text, asked for by someone
/// selecting, first; then draw pages, the newest wanted first, as that's the one
/// just scrolled to; then, with nothing else to do, draw pages ahead. A page is
/// wanted at one size at a time.
#[derive(Default)]
pub struct Jobs {
    state: Mutex<JobState>,
    ready: Condvar,
}

#[derive(Default)]
struct JobState {
    draws: Vec<Job>,
    /// Pages to draw ahead, soonest needed first.
    ahead: Vec<Job>,
    /// When the reader last moved, or was last shown a page they waited for.
    moved: Option<Instant>,
    /// The page being drawn, and whether that's ahead.
    drawing: Option<(Job, bool)>,
    texts: Vec<u32>,
    closed: bool,
}

impl Jobs {
    /// Draw `job` next, instead of its page at any other size, and nothing ahead: the
    /// reader has moved. If it's being drawn already, that one will do.
    pub fn want(&self, job: Job) {
        let mut state = self.state.lock().expect("jobs");
        state.draws.retain(|j| j.page != job.page);
        state.ahead.clear();
        state.moved = Some(Instant::now());
        match &mut state.drawing {
            // Someone's waiting for it now.
            Some((drawing, ahead)) if *drawing == job => *ahead = false,
            _ => state.draws.push(job),
        }
        self.ready.notify_one();
    }

    /// A page was shown without being drawn: the reader has moved all the same.
    pub fn moved(&self) {
        self.state.lock().expect("jobs").moved = Some(Instant::now());
    }

    /// Draw `jobs` once there's nothing else to do and the reader has stayed put for
    /// [`AHEAD_AFTER`], instead of any set before.
    pub fn draw_ahead(&self, jobs: Vec<Job>) {
        self.state.lock().expect("jobs").ahead = jobs;
        self.ready.notify_one();
    }

    /// The page being drawn is done. Said before its frame is handed on, so a page
    /// wanted from then on is drawn again rather than waiting for one already sent.
    fn drawn(&self) {
        let mut state = self.state.lock().expect("jobs");
        if let Some((_, false)) = state.drawing.take() {
            state.moved = Some(Instant::now());
        }
    }

    /// Read page `page`'s (from 1) text, unless that's asked for already.
    pub fn want_text(&self, page: u32) {
        let mut state = self.state.lock().expect("jobs");
        if !state.texts.contains(&page) {
            state.texts.push(page);
        }
        self.ready.notify_one();
    }

    /// Page `page` isn't wanted any more.
    pub fn drop_page(&self, page: u32) {
        self.state.lock().expect("jobs").draws.retain(|j| j.page != page);
    }

    /// The document is closed: the thread stops after the page it's drawing.
    pub fn close(&self) {
        self.state.lock().expect("jobs").closed = true;
        self.ready.notify_one();
    }

    /// What to do next, waiting for something; None once closed.
    fn next(&self) -> Option<Work> {
        let mut state = self.state.lock().expect("jobs");
        loop {
            if state.closed {
                return None;
            }
            if !state.texts.is_empty() {
                return Some(Work::Text(state.texts.remove(0)));
            }
            if let Some(job) = state.draws.pop() {
                state.drawing = Some((job, false));
                return Some(Work::Draw(job));
            }
            if !state.ahead.is_empty() {
                let still = state.moved.map_or(AHEAD_AFTER, |at| at.elapsed());
                if still < AHEAD_AFTER {
                    state = self.ready.wait_timeout(state, AHEAD_AFTER - still).expect("jobs").0;
                    continue;
                }
                let job = state.ahead.remove(0);
                state.drawing = Some((job, true));
                return Some(Work::Ahead(job));
            }
            state = self.ready.wait(state).expect("jobs");
        }
    }
}

/// What a document's thread tells pdfd.
#[derive(Debug)]
pub enum Done {
    Opened(Result<Opened, OpenFailure>),
    /// A page drawn and centred on white at the size it was wanted.
    Rendered {
        job: Job,
        result: Result<Frame, String>,
        /// How long it took.
        took: Duration,
    },
    /// Page `page`'s (from 1) text, or why it couldn't be read.
    Text {
        page: u32,
        result: Result<TextResult, String>,
    },
    /// [`MAX_FAILURES`] pages in a row failed: the thread has stopped.
    Crashed(String),
}

/// A document's thread: open it, then draw the pages wanted until it's closed.
pub fn run(mut worker: Worker, jobs: &Jobs, done: impl Fn(Done)) {
    let opened = worker.open();
    let ok = opened.is_ok();
    done(Done::Opened(opened));
    if !ok {
        return;
    }
    let mut failures = 0;
    while let Some(work) = jobs.next() {
        let (job, ahead) = match work {
            Work::Draw(job) => (job, false),
            Work::Ahead(job) => (job, true),
            Work::Text(page) => {
                // Reading text that fails is no reason to give up on the pages.
                done(Done::Text { page, result: worker.text(page - 1) });
                continue;
            }
        };
        let started = Instant::now();
        let result = worker
            .render(job.page - 1, job.width, job.height)
            .map(|(w, h, rgba)| Frame::centred(job.width, job.height, w, h, &rgba));
        failures = match &result {
            Ok(_) => 0,
            // Nobody asked for it: no reason to give up on the document.
            Err(_) if ahead => failures,
            Err(_) => failures + 1,
        };
        jobs.drawn();
        done(Done::Rendered { job, result, took: started.elapsed() });
        if failures >= MAX_FAILURES {
            done(Done::Crashed(format!("{MAX_FAILURES} pages in a row failed")));
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_worker_says_on_opening_is_checked() {
        let runs = |count| vec![PageSizes { width: 612.0, height: 792.0, count }];
        let reply = |pages, sizes| Reply { pages: Some(pages), sizes: Some(sizes), ..Reply::default() };
        assert_eq!(checked_open(reply(3, runs(3))), Ok(Opened { pages: 3, sizes: runs(3) }));
        assert!(matches!(checked_open(reply(3, runs(2))), Err(OpenFailure::Unreadable(_))));
        assert!(matches!(checked_open(reply(0, vec![])), Err(OpenFailure::Unreadable(_))));
        assert!(checked_open(reply(MAX_PAGES + 1, runs(MAX_PAGES + 1))).is_err());
        assert_eq!(checked_open(Reply { locked: true, ..Reply::default() }), Err(OpenFailure::Locked));
        assert_eq!(
            checked_open(failed("bad\u{7}\nfile")),
            Err(OpenFailure::Unreadable("badfile".into())),
            "no control characters"
        );
        let odd = vec![PageSizes { width: f32::NAN, height: -1.0, count: 1 }];
        assert_eq!(checked_open(reply(1, odd)).unwrap().sizes, runs(1), "laid out as Letter");
    }

    #[test]
    fn a_page_s_text_is_checked() {
        let line =
            |text: &str, xs: Vec<f32>| TextLine { text: text.into(), x0: 1.0, y0: 2.0, x1: 9.0, y1: 4.0, xs };
        let t = |lines| TextResult { lines, turned: false };
        assert!(checked_text(t(vec![line("ab", vec![1.0, 5.0])])).is_some());
        assert!(checked_text(t(vec![line("ab", vec![1.0])])).is_none(), "a start for each character");
        assert!(checked_text(t(vec![line("ab", vec![1.0, f32::NAN])])).is_none());
        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        assert!(checked_text(t(vec![line(&long, vec![1.0; MAX_TEXT_CHARS + 1])])).is_none(), "too much");
    }

    #[test]
    fn a_sheet_survives_being_asked_for() {
        let sheet = Sheet {
            width: 5100,
            height: 6600,
            x: 1,
            y: 2,
            page_width: 3,
            page_height: 4,
            turned: true,
            mirror_x: false,
            mirror_y: true,
            gray: true,
        };
        assert_eq!(words_sheet(sheet_words(7, &sheet)), (7, sheet));
        let other = Sheet { turned: false, mirror_x: true, mirror_y: false, gray: false, ..sheet };
        assert_eq!(words_sheet(sheet_words(0, &other)), (0, other));
    }

    #[test]
    fn the_newest_page_wanted_is_drawn_first_at_its_latest_size() {
        let jobs = Jobs::default();
        let job = |page, width| Job { page, width, height: 10 };
        jobs.want(job(1, 10));
        jobs.want(job(2, 10));
        jobs.want(job(1, 20));
        jobs.want(job(3, 10));
        jobs.drop_page(3);
        jobs.want_text(5);
        jobs.want_text(5);
        assert_eq!(jobs.next(), Some(Work::Text(5)), "text first, asked for once");
        assert_eq!(jobs.next(), Some(Work::Draw(job(1, 20))));
        assert_eq!(jobs.next(), Some(Work::Draw(job(2, 10))));
        jobs.close();
        assert_eq!(jobs.next(), None);
    }

    #[test]
    fn pages_are_drawn_ahead_only_when_theres_nothing_else_to_do_and_the_reader_stays_put() {
        let jobs = Jobs::default();
        let job = |page| Job { page, width: 10, height: 10 };
        jobs.want(job(1));
        jobs.draw_ahead(vec![job(2), job(3)]);
        assert_eq!(jobs.next(), Some(Work::Draw(job(1))));
        jobs.drawn();
        let shown = Instant::now();
        assert_eq!(jobs.next(), Some(Work::Ahead(job(2))));
        assert!(shown.elapsed() >= AHEAD_AFTER - Duration::from_millis(5), "a moment after page 1");
        jobs.drawn();
        let ahead = Instant::now();
        assert_eq!(jobs.next(), Some(Work::Ahead(job(3))));
        assert!(ahead.elapsed() < AHEAD_AFTER, "the next straight after");
        jobs.drawn();
        // A page shown from the cache starts the wait again.
        jobs.moved();
        jobs.draw_ahead(vec![job(2), job(3)]);
        let shown = Instant::now();
        assert_eq!(jobs.next(), Some(Work::Ahead(job(2))));
        assert!(shown.elapsed() >= AHEAD_AFTER - Duration::from_millis(5));
        // Scrolled to while it's being drawn: not drawn twice. Page 3 isn't next now.
        jobs.want(job(2));
        jobs.want(job(7));
        jobs.drawn();
        assert_eq!(jobs.next(), Some(Work::Draw(job(7))));
        jobs.drawn();
        // Wanted once its frame is on its way: drawn again.
        jobs.want(job(7));
        assert_eq!(jobs.next(), Some(Work::Draw(job(7))));
        jobs.close();
        assert_eq!(jobs.next(), None);
    }
}
