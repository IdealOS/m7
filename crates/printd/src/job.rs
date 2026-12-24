//! One job, from asking the printer what it takes to its last sheet. It runs on a
//! thread of its own, since drawing and talking to a printer both block.
//!
//! The pages are drawn by one more thread and sent by another, while this one looks
//! at the printer every so often: a printer that runs out of paper just stops reading,
//! and only says why when asked. So a job can be held up for as long as it takes
//! someone to fetch paper, and can be cancelled meanwhile.

use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use pdfd::worker::Worker;
use print::client::{Client, Failure, Progress};
use print::pipe::pipe;
use print::plan::{Plan, Wanted};
use print::printer::{Printer, problem, stops};

use crate::draw;

/// How often to see whether the job was cancelled.
const TICK: Duration = Duration::from_millis(200);

/// What to print, and where.
pub struct Work {
    pub uri: String,
    pub title: String,
    pub blob: OwnedFd,
    pub pages: Option<(u32, u32)>,
    pub wanted: Wanted,
    pub worker: PathBuf,
    pub worker_memory: u64,
    /// How often to look at the printer.
    pub look: Duration,
    /// How long a printer may be silent before the job fails.
    pub patience: Duration,
}

/// What a job says as it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// How many pages it has.
    Pages(u32),
    /// One more page is drawn (and all but the last of it sent).
    Page,
    /// The printer has it all.
    Sent,
    /// What's holding it up, or that nothing is any more.
    Problem(Option<String>),
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Done,
    Cancelled,
    Failed(String),
}

/// Do `work`, until it's over or `cancel` is set.
pub fn run(work: Work, cancel: &Arc<AtomicBool>, say: impl Fn(Said) + Send + Sync + 'static) -> End {
    let end = go(work, cancel, Arc::new(say));
    match end {
        // Whatever else went wrong on the way out, it's what was asked for.
        Err(_) if cancel.load(Ordering::Relaxed) => End::Cancelled,
        Err(why) => End::Failed(why),
        Ok(end) => end,
    }
}

const SILENT: &str = "the printer isn't answering; check that it's on and connected";

/// A failure in words for people; the details go in the log.
fn told(f: Failure) -> String {
    match f {
        Failure::Unreachable(why) => {
            log::info!("printd: {why}");
            SILENT.into()
        }
        Failure::Refused { why, .. } => why,
    }
}

fn go(
    work: Work,
    cancel: &Arc<AtomicBool>,
    say: Arc<impl Fn(Said) + Send + Sync + 'static>,
) -> Result<End, String> {
    let cancelled = || cancel.load(Ordering::Relaxed);
    let remote = Arc::new(Client::new(&work.uri)?);
    let printer = remote.printer().map_err(told)?;
    let mut worker = Worker::new(work.worker, work.blob, work.worker_memory);
    let opened = draw::open(&mut worker)?;
    let pages = draw::pages(work.pages, opened.pages)?;
    let size = opened.page_size(*pages.start()).ok_or("it has no such page")?;
    let plan = Plan::new(&printer, &work.wanted, size)?;
    say(Said::Pages(pages.clone().count() as u32));
    if cancelled() {
        return Ok(End::Cancelled);
    }
    let mut job = None;
    if printer.makes_jobs {
        let made = remote.create(&plan, &printer, &work.title).map_err(told)?;
        job = Some(made.job.ok_or("the printer gave the job no number")?);
        log_ignored(&made.ignored);
    }

    // Draw and send it.
    // Set when the job is given up on, so the drawing stops even if the printer is stuck.
    let stop = Arc::new(AtomicBool::new(false));
    let (writer, reader) = pipe(stop.clone());
    let moved = Arc::new(AtomicU64::new(0));
    let reader = Counted { from: reader, moved: moved.clone() };
    let drawing = std::thread::spawn({
        let (plan, stop, say) = (plan.clone(), stop.clone(), say.clone());
        move || {
            let going = || !stop.load(Ordering::Relaxed);
            let writer = draw::draw(&mut worker, &opened, &plan, pages, writer, going, |_| say(Said::Page))?;
            writer.finish().map_err(|e| e.to_string())
        }
    });
    let (tell, sent) = channel();
    std::thread::spawn({
        let (remote, printer) = (remote.clone(), printer.clone());
        move || {
            let _ = tell.send(match job {
                Some(job) => remote.send_document(job, reader).map(|()| None),
                None => remote.print(&plan, &printer, &work.title, reader).map(|a| {
                    log_ignored(&a.ignored);
                    a.job
                }),
            });
        }
    });
    let mut look = Look {
        remote: &remote,
        say: &*say,
        every: work.look,
        patience: work.patience,
        next: Instant::now() + work.look,
        answered: Instant::now(),
        problem: None,
    };
    let mut seen = 0;
    let sent = loop {
        match sent.recv_timeout(TICK) {
            Ok(result) => break result,
            Err(RecvTimeoutError::Disconnected) => return Err("sending the job failed".into()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = moved.load(Ordering::Relaxed);
        if now != seen {
            // Some printers answer nothing else while they're being sent a job.
            (seen, look.answered) = (now, Instant::now());
        }
        let gone = look.look();
        if cancelled() || gone.is_err() {
            // The drawing ends now, and lets go of its worker; the sending when the
            // printer lets go of the connection.
            stop.store(true, Ordering::Relaxed);
            give_up(&remote, job);
            gone?;
            return Ok(End::Cancelled);
        }
    };
    let drawn = drawing.join().unwrap_or_else(|_| Err("drawing the pages failed".into()));
    let number = match (drawn, sent) {
        (Ok(()), Ok(number)) => job.or(number),
        (drawn, sent) => {
            give_up(&remote, job);
            // A printer that refuses a job stops reading it, so its reason is the real
            // one; a page that can't be drawn breaks the job off, and that is.
            return Err(match (drawn, sent) {
                (_, Err(f @ Failure::Refused { .. })) | (Ok(()), Err(f)) => told(f),
                (Err(e), Err(f)) if e.contains(print::pipe::STOPPED) => told(f),
                (Err(e), _) => e,
                (Ok(()), Ok(_)) => unreachable!("matched above"),
            });
        }
    };
    say(Said::Sent);

    // Follow it until the last sheet is out.
    let Some(job) = number else { return Ok(End::Done) };
    let mut next = Instant::now();
    loop {
        if cancelled() {
            give_up(&remote, Some(job));
            return Ok(End::Cancelled);
        }
        if Instant::now() >= next {
            match remote.job(job) {
                Ok(Progress::Going) => look.answered = Instant::now(),
                Ok(Progress::Done) => return Ok(End::Done),
                Ok(Progress::Cancelled) => return Ok(End::Cancelled),
                Ok(Progress::Aborted) => {
                    let why = remote.health().ok().and_then(|p| held_up(&p));
                    let why = why.map(|w| format!(": {w}")).unwrap_or_default();
                    return Err(format!("the printer gave up on it{why}"));
                }
                Err(f) => log::info!("printd: job {job}: {f}"),
            }
            next = Instant::now() + work.look;
        }
        look.look()?;
        std::thread::sleep(TICK);
    }
}

fn log_ignored(ignored: &[String]) {
    if !ignored.is_empty() {
        log::info!("printd: the printer ignored {}", ignored.join(", "));
    }
}

/// Have the printer drop the job, if it was given a number.
fn give_up(remote: &Client, job: Option<i32>) {
    if let Some(job) = job
        && let Err(e) = remote.cancel(job)
    {
        log::info!("printd: cancelling job {job}: {e}");
    }
}

/// What keeps `printer` from printing, in words.
pub fn held_up(printer: &Printer) -> Option<String> {
    let all: Vec<String> = printer.reasons.iter().filter(|r| stops(r)).map(|r| problem(r)).collect();
    match all.is_empty() {
        false => Some(all.join(", ")),
        true => printer.stopped.then(|| "the printer has stopped".into()),
    }
}

/// Looking at the printer every so often, and saying when what's holding it up changes.
struct Look<'a, F: Fn(Said)> {
    remote: &'a Client,
    say: &'a F,
    every: Duration,
    patience: Duration,
    next: Instant,
    /// When it last answered, or took something.
    answered: Instant,
    problem: Option<String>,
}

impl<F: Fn(Said)> Look<'_, F> {
    /// Look, if it's time. An error if it has been silent for too long.
    fn look(&mut self) -> Result<(), String> {
        if Instant::now() < self.next {
            return Ok(());
        }
        let problem = match self.remote.health() {
            Ok(p) => {
                self.answered = Instant::now();
                held_up(&p)
            }
            Err(f) => {
                log::debug!("printd: {f}");
                let silent = self.answered.elapsed();
                if silent > self.patience {
                    return Err(SILENT.into());
                }
                // One missed answer says nothing.
                if silent > self.every * 3 { Some("not answering".into()) } else { self.problem.clone() }
            }
        };
        self.next = Instant::now() + self.every;
        if problem != self.problem {
            self.problem = problem.clone();
            (self.say)(Said::Problem(problem));
        }
        Ok(())
    }
}

/// A reader that counts what's read.
struct Counted<R> {
    from: R,
    moved: Arc<AtomicU64>,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(out)?;
        self.moved.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}
