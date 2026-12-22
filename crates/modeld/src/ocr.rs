//! OCR with [ocrs](https://github.com/robertknight/ocrs), a pure Rust engine: the
//! `ocr-worker` program that reads pages, sandboxed, and [`Ocrs`], modeld's side
//! of it.
//!
//! A PDF is untrusted, so modeld never opens one. It starts `ocr-worker`
//! sandboxed (another user, no network, nowhere to write, reading only its models,
//! [`WORKER_MEMORY`] of address space), with one end of a socket pair as its
//! standard input. It sends the PDF's bytes as a descriptor, with the pages to
//! read as JSON (an [`Ask`]). The worker draws each page with hayro at about
//! [`DPI`], has ocrs find and read its lines, and answers each page with a line of
//! JSON (an [`Answer`]), in order.
//!
//! Everything the worker says is checked. A page that kills the worker, or takes
//! longer than [`PAGE_TIME`], fails alone: the worker is started again for the
//! pages after it. The time it's held for an import (see [`crate::hold`]) doesn't
//! count.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::Ocr;
use crate::hold::Hold;

/// The models, under the models directory: ocrs's own, as `tools/install-ocr-models`
/// puts them.
pub const DETECTION_MODEL: &str = "ocrs/text-detection.onnx";
pub const RECOGNITION_MODEL: &str = "ocrs/text-recognition.onnx";
/// The engine, as a DocumentOcr records it.
pub const ENGINE: &str = "ocrs 0.14";

/// How finely a page is drawn for OCR: an A4 page is 1,240 × 1,754 pixels. On a
/// Pi 4 a dense page takes about 30 s and 350 MB at 150 dpi, against 430 MB at
/// 200 dpi for no better reading; at 120 dpi it misses lines.
pub const DPI: f32 = 150.0;
/// The largest side a page is drawn at, whatever it says its size is.
pub const MAX_SIDE: u32 = 3_000;
/// The address space a worker may use. The two models and one page's tensors
/// peak at about 350 MB on a Pi 4 (more with more threads); hayro needs its own
/// room (Spike H).
pub const WORKER_MEMORY: u64 = 1536 * 1024 * 1024;
/// The Unix user workers run as, when modeld runs as root: it owns nothing.
pub const WORKER_USER: u32 = 61_013;
/// How long one page may take, drawing and reading.
pub const PAGE_TIME: Duration = Duration::from_secs(180);
/// How long opening the document and loading the models may take.
pub const OPEN_TIME: Duration = Duration::from_secs(60);
/// The biggest PDF a worker reads.
pub const MAX_PDF_BYTES: u64 = 128 * 1024 * 1024;
/// The longest line the worker may answer with.
const MAX_ANSWER: usize = 256 * 1024;

/// What modeld asks the worker, with the PDF's descriptor.
#[derive(Debug, Serialize, Deserialize)]
pub struct Ask {
    /// Pages to read, from 1.
    pub pages: Vec<u32>,
}

/// The worker's answer for one page, or for the whole document (no `page`) when
/// it can't be read at all.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// The worker's side.

/// Serve one document on `sock`: read the ask and the PDF, then answer each page.
/// `models` is the models directory.
pub fn serve(sock: &UnixStream, models: &Path, threads: usize) -> io::Result<()> {
    let mut buf = vec![0; 64 * 1024];
    let mut fds = Vec::new();
    let n = protocol::unix::recv_with_fds(sock.as_fd(), &mut buf, &mut fds)?;
    if fds.is_empty() {
        return answer(sock, &Answer { error: Some("no PDF was sent".into()), ..Answer::default() });
    }
    let fd = fds.remove(0);
    let ask: Ask = serde_json::from_slice(&buf[..n]).map_err(io::Error::other)?;
    let mut bytes = Vec::new();
    std::fs::File::from(fd).take(MAX_PDF_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return answer(sock, &Answer { error: Some("the PDF is too big".into()), ..Answer::default() });
    }
    let doc = match pdf::Document::open(bytes) {
        Ok(d) => d,
        Err(pdf::OpenError::Locked) => {
            return answer(sock, &Answer { error: Some("the PDF is locked".into()), ..Answer::default() });
        }
        Err(pdf::OpenError::Invalid) => {
            return answer(
                sock,
                &Answer { error: Some("not a PDF it can read".into()), ..Answer::default() },
            );
        }
    };
    let engine = match engine(models, threads) {
        Ok(e) => e,
        Err(e) => return answer(sock, &Answer { error: Some(e), ..Answer::default() }),
    };
    for page in ask.pages {
        let result = read_page(&doc, &engine, page, DPI);
        let a = match result {
            Ok(text) => Answer { page: Some(page), text: Some(text), error: None },
            Err(e) => Answer { page: Some(page), text: None, error: Some(e) },
        };
        answer(sock, &a)?;
    }
    Ok(())
}

/// Read `pages` of the PDF at `path` and print each one's text and time: the
/// worker's `--read`, for trying OCR by hand.
pub fn read_file(path: &Path, pages: &[u32], models: &Path, threads: usize, dpi: f32) -> io::Result<()> {
    let doc = pdf::Document::open(std::fs::read(path)?).map_err(|e| io::Error::other(format!("{e:?}")))?;
    let started = std::time::Instant::now();
    let engine = engine(models, threads).map_err(io::Error::other)?;
    println!("models loaded in {:.2} s", started.elapsed().as_secs_f64());
    for &page in pages {
        let started = std::time::Instant::now();
        let result = read_page(&doc, &engine, page, dpi);
        println!("--- page {page}: {:.2} s", started.elapsed().as_secs_f64());
        match result {
            Ok(text) => println!("{text}"),
            Err(e) => println!("(failed: {e})"),
        }
    }
    Ok(())
}

fn answer(mut sock: &UnixStream, a: &Answer) -> io::Result<()> {
    let mut line = serde_json::to_vec(a).map_err(io::Error::other)?;
    line.push(b'\n');
    sock.write_all(&line)
}

/// The engine, with both models loaded from `models`, running on `threads` threads.
fn engine(models: &Path, threads: usize) -> Result<ocrs::OcrEngine, String> {
    // ocrs's own steps run on rayon's global pool, the models on rten's pool,
    // which RTEN_NUM_THREADS sizes (the worker sets it before starting threads).
    let _ = rayon::ThreadPoolBuilder::new().num_threads(threads.max(1)).build_global();
    let load = |name: &str| {
        rten::Model::load_file(models.join(name)).map_err(|e| format!("can't load the model {name}: {e}"))
    };
    let params = ocrs::OcrEngineParams {
        detection_model: Some(load(DETECTION_MODEL)?),
        recognition_model: Some(load(RECOGNITION_MODEL)?),
        ..Default::default()
    };
    ocrs::OcrEngine::new(params).map_err(|e| format!("can't start ocrs: {e}"))
}

/// Page `page` (from 1) drawn at `dpi` and read: its lines.
fn read_page(doc: &pdf::Document, engine: &ocrs::OcrEngine, page: u32, dpi: f32) -> Result<String, String> {
    let index = page.checked_sub(1).ok_or("pages count from 1")? as usize;
    let (w, h) = doc.page_size(index).ok_or("no such page")?;
    let side = |pts: f32| ((pts * dpi / 72.0).round() as u32).clamp(1, MAX_SIDE);
    let (pw, ph, rgba) = doc.render(index, side(w), side(h)).ok_or("the page can't be drawn")?;
    // Grey is all ocrs uses, and a quarter of the memory.
    let grey: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000) as u8)
        .collect();
    drop(rgba);
    let source =
        ocrs::ImageSource::from_bytes(&grey, (pw, ph)).map_err(|e| format!("the page as a picture: {e}"))?;
    let input = engine.prepare_input(source).map_err(|e| format!("ocrs: {e}"))?;
    let words = engine.detect_words(&input).map_err(|e| format!("ocrs found no words: {e}"))?;
    let lines = engine.find_text_lines(&input, &words);
    let read = engine.recognize_text(&input, &lines).map_err(|e| format!("ocrs couldn't read: {e}"))?;
    // A one-character "line" is nearly always a speck taken for a letter.
    let text: Vec<String> =
        read.into_iter().flatten().map(|l| l.to_string()).filter(|l| l.trim().chars().count() > 1).collect();
    Ok(text.join("\n"))
}

// modeld's side.

/// OCR by `ocr-worker`, with ocrs's models from the models directory.
pub struct Ocrs {
    /// The `ocr-worker` program.
    pub worker: PathBuf,
    /// The models directory: `/data/models` on the device.
    pub models: PathBuf,
    /// Threads the worker uses. Two leave the Pi's other cores to the desktop: four
    /// read a dense page in 24 s, not 34, but use nearly twice the memory.
    pub threads: usize,
    /// The worker's address space, in bytes.
    pub memory: u64,
    /// Stops the worker while an import runs.
    pub hold: Hold,
}

impl Ocr for Ocrs {
    fn engine(&self) -> String {
        ENGINE.into()
    }

    fn available(&self) -> Result<(), String> {
        for m in [DETECTION_MODEL, RECOGNITION_MODEL] {
            if !self.models.join(m).is_file() {
                return Err(format!(
                    "{} is missing (tools/install-ocr-models installs it)",
                    self.models.join(m).display()
                ));
            }
        }
        if !self.worker.is_file() {
            return Err(format!("{} is missing", self.worker.display()));
        }
        Ok(())
    }

    fn hold(&self, held: bool) {
        self.hold.set(held);
    }

    fn read(&self, pdf: OwnedFd, pages: &[u32]) -> Vec<Result<String, String>> {
        let mut answers: Vec<Result<String, String>> = Vec::with_capacity(pages.len());
        // Each pass starts a worker for the pages still unread; a page that breaks
        // the worker fails alone, and the next pass starts after it.
        while answers.len() < pages.len() {
            let rest = &pages[answers.len()..];
            match self.pass(&pdf, rest, &mut answers) {
                Ok(()) => {}
                Err(Whole(why)) => {
                    // Nothing in this document can be read: every page left fails.
                    let left = pages.len() - answers.len();
                    answers.extend(std::iter::repeat_n(Err(why), left));
                }
            }
        }
        answers
    }
}

/// The whole document failed, and why.
struct Whole(String);

impl Ocrs {
    /// Start a worker and read `pages` with it, pushing each page's answer onto
    /// `answers`. If the worker breaks partway, the page it was on gets the error
    /// and the rest are left for another pass.
    fn pass(
        &self,
        pdf: &OwnedFd,
        pages: &[u32],
        answers: &mut Vec<Result<String, String>>,
    ) -> Result<(), Whole> {
        let (mut child, sock) = self.start().map_err(|e| Whole(format!("no worker: {e}")))?;
        let worker = self.hold.worker(child.id());
        let result = (|| {
            let ask = serde_json::to_vec(&Ask { pages: pages.to_vec() }).map_err(|e| Whole(e.to_string()))?;
            let sent = protocol::unix::send_with_fds(sock.as_fd(), &ask, &[pdf.as_fd()])
                .map_err(|e| Whole(format!("can't send the PDF: {e}")))?;
            if sent != ask.len() {
                return Err(Whole("a short send to the worker".into()));
            }
            let mut lines = BufReader::new(&sock);
            for (i, page) in pages.iter().enumerate() {
                let limit = if i == 0 { OPEN_TIME + PAGE_TIME } else { PAGE_TIME };
                let _ = sock.set_read_timeout(Some(limit));
                let answer = match lines.buffer().is_empty() {
                    true => self.wait_for_answer(&sock, limit).and_then(|()| read_answer(&mut lines)),
                    false => read_answer(&mut lines),
                };
                match answer {
                    Ok(Answer { page: None, error, .. }) => {
                        return Err(Whole(error.unwrap_or_else(|| "the worker gave up".into())));
                    }
                    Ok(Answer { page: Some(p), text, error }) if p == *page => {
                        answers.push(match (text, error) {
                            (Some(t), None) => Ok(t),
                            (_, Some(e)) => Err(clean(&e)),
                            (None, None) => Err("the worker said nothing".into()),
                        });
                    }
                    Ok(a) => {
                        answers.push(Err(format!("the worker answered page {:?}, not {page}", a.page)));
                        return Ok(());
                    }
                    Err(e) => {
                        let why = if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) {
                            format!("it took over {} s", limit.as_secs())
                        } else {
                            ended(&mut child).unwrap_or_else(|| format!("the worker failed ({e})"))
                        };
                        answers.push(Err(why));
                        return Ok(());
                    }
                }
            }
            Ok(())
        })();
        drop(sock);
        drop(worker);
        let _ = child.kill();
        let _ = child.wait();
        result
    }

    /// Wait until the worker says something (or is gone), for at most `limit` of the
    /// time it isn't held.
    fn wait_for_answer(&self, sock: &UnixStream, limit: Duration) -> io::Result<()> {
        let (started, held) = (Instant::now(), self.hold.held_for());
        loop {
            // The hold first: read after the clock, it could count time not yet passed.
            let held = self.hold.held_for().saturating_sub(held);
            let left = limit.saturating_sub(started.elapsed().saturating_sub(held));
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // At most a second, as the worker may be held or let go meanwhile.
            let ms = left.min(Duration::from_secs(1)).as_millis() as libc::c_int + 1;
            let mut fd = libc::pollfd { fd: sock.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: `fd` is one valid pollfd for the whole call.
            match unsafe { libc::poll(&mut fd, 1, ms) } {
                0 => {}
                n if n > 0 => return Ok(()),
                _ => {
                    let e = io::Error::last_os_error();
                    if e.kind() != io::ErrorKind::Interrupted {
                        return Err(e);
                    }
                }
            }
        }
    }

    fn start(&self) -> io::Result<(Child, UnixStream)> {
        let (ours, theirs) = UnixStream::pair()?;
        let mut cmd = Command::new(&self.worker);
        cmd.arg("--models")
            .arg(&self.models)
            .arg("--threads")
            .arg(self.threads.to_string())
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .stdout(Stdio::null())
            .current_dir("/");
        // At the lowest CPU priority, so OCR only uses CPU nothing else wants. That
        // still slows the rest down (see crate::hold), so imports stop it altogether.
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: setpriority(2) only makes a system call, between fork and exec.
            unsafe {
                cmd.pre_exec(|| {
                    libc::setpriority(libc::PRIO_PROCESS, 0, 19);
                    Ok(())
                })
            };
        }
        if std::env::var_os("IDEALOS_NO_SANDBOX").is_none() {
            use sandbox::{Limit, Sandbox, Spec};
            let limits = vec![
                (Limit::Memory, self.memory),
                (Limit::FileSize, 0),
                (Limit::OpenFiles, 32),
                (Limit::CoreSize, 0),
            ];
            let mut spec = Spec::for_helper(&self.worker, WORKER_USER, limits);
            spec.read_exec.push(self.models.clone());
            let sb = Sandbox::prepare(&spec)?;
            use std::os::unix::process::CommandExt;
            // SAFETY: enter only makes system calls, between fork and exec.
            unsafe { cmd.pre_exec(move || sb.enter()) };
        } else {
            log::warn!("modeld: starting ocr-worker without a sandbox (IDEALOS_NO_SANDBOX)");
        }
        Ok((cmd.spawn()?, ours))
    }
}

/// One line of the worker's answer, bounded.
fn read_answer(lines: &mut impl BufRead) -> io::Result<Answer> {
    let mut line = Vec::new();
    lines.take(MAX_ANSWER as u64).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the worker hung up"));
    }
    if line.last() != Some(&b'\n') {
        return Err(io::Error::other("an answer too long"));
    }
    serde_json::from_slice(&line).map_err(io::Error::other)
}

/// How the worker ended, if it has, for a person: a crash or the memory cap.
fn ended(child: &mut Child) -> Option<String> {
    for _ in 0..20 {
        if let Ok(Some(status)) = child.try_wait() {
            use std::os::unix::process::ExitStatusExt;
            return Some(match status.signal() {
                Some(libc::SIGABRT) => "the worker ran out of memory".into(),
                Some(sig) => format!("the worker died (signal {sig})"),
                None => format!("the worker stopped ({status})"),
            });
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// An error from the worker, kept short and printable.
fn clean(e: &str) -> String {
    let e: String = e.chars().filter(|c| !c.is_control()).take(200).collect();
    if e.is_empty() { "the worker failed".into() } else { e }
}
