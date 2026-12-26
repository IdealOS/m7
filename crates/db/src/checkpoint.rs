//! Checkpoints off the store's thread.
//!
//! SQLite appends each commit to the write-ahead log, and copies the log into the
//! database file (a checkpoint) once it has grown. Left to itself it does that
//! inside whichever commit passes 1,000 pages: on the Pi's SD card (11 to 14 MB/s,
//! 4 ms an fsync) that write, and everything queued behind it, waited 0.3 s and
//! at times over a second.
//!
//! [`crate::Store::checkpoint_in_background`] starts a thread
//! that checkpoints through a connection of its own instead, as often as SQLite
//! would have. These are passive checkpoints, which hold up neither readers nor writers,
//! but for this: a commit made while the card is flushing one may wait for it. So
//! many small ones are better than a few big ones: put off to 8,000 pages, one
//! stalled a commit for 6 s.
//!
//! The log starts over from its beginning only when a commit finds all of it
//! copied. Writes that outrun the card don't allow that, so past [`LONG`] times the
//! usual size SQLite checkpoints inside commits after all, which slows them to what
//! the card can take. (A checkpoint that holds writes back while it catches up can
//! hold them for longer than a write waits, on a busy card: the write is refused.)

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};

use crate::Result;

/// When the log is checkpointed.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Pages (4 KB) not yet in the database file that get a checkpoint: as many as
    /// SQLite waits for by itself.
    pub pages: u32,
    /// How long after a commit the log is looked at, and under steady writes how
    /// often.
    pub settle: Duration,
    /// Quiet for this long, a log file that grew to several times `pages` is emptied.
    pub quiet: Duration,
}

impl Limits {
    fn most(&self) -> u32 {
        self.pages.saturating_mul(LONG)
    }
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { pages: 1_000, settle: Duration::from_millis(500), quiet: Duration::from_secs(30) }
    }
}

/// How long emptying the log waits for a write or a reader before leaving it.
const LOCK_WAIT: Duration = Duration::from_millis(100);

/// How many times [`Limits::pages`] the log may grow to before commits checkpoint
/// it themselves.
const LONG: u32 = 16;

/// How many more times a log that hasn't changed since a commit was heard of is looked at.
const LOOKS: u32 = 50;

/// The thread that checkpoints a store's log. It ends when this is dropped.
pub(crate) struct Checkpointer {
    commits: SyncSender<()>,
    /// Held while the thread has the database open.
    open: Arc<Mutex<()>>,
    /// The pages in the log past which commits checkpoint it themselves.
    most: u32,
}

impl Checkpointer {
    pub(crate) fn start(path: &Path, limits: Limits) -> std::io::Result<Checkpointer> {
        // One message waiting says all there is to say: something was committed.
        let (commits, committed) = sync_channel(1);
        let open = Arc::new(Mutex::new(()));
        let log = Log { path: path.into(), open: open.clone(), limits };
        std::thread::Builder::new().name("checkpoint".into()).spawn(move || log.follow(&committed))?;
        Ok(Checkpointer { commits, open, most: limits.most() })
    }

    /// Have `conn` leave checkpoints to the thread, short of a log gone wild, and tell it of each commit.
    pub(crate) fn attach(&self, conn: &mut Connection) -> Result<()> {
        conn.pragma_update(None, "wal_autocheckpoint", self.most)?;
        // And then what that setting does, done here so that it's timed: such a
        // checkpoint runs after the commit's statement has finished, where nothing
        // else counts it. (The setting still reads back as it was set.)
        let most = i32::try_from(self.most).unwrap_or(i32::MAX);
        conn.wal_hook(Some(move |wal: &mut rusqlite::hooks::Wal, pages: i32| {
            if pages >= most {
                let start = Instant::now();
                // One that can't run now (a reader, the thread's own) is left for the next commit.
                let _ = wal.checkpoint();
                crate::spent::checkpointed(u32::try_from(pages).unwrap_or(0), start.elapsed());
            }
            Ok(())
        }))?;
        let commits = self.commits.clone();
        conn.commit_hook(Some(move || {
            let _ = commits.try_send(());
            false // go on and commit
        }))?;
        Ok(())
    }

    /// The lock that keeps the thread from having the database open.
    pub(crate) fn gate(&self) -> Arc<Mutex<()>> {
        self.open.clone()
    }
}

pub(crate) fn lock(gate: &Mutex<()>) -> MutexGuard<'_, ()> {
    gate.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The log, in frames (a page each): how many it holds, and how many of those are
/// in the database file.
#[derive(Debug, Clone, Copy)]
struct Frames {
    held: u32,
    copied: u32,
}

impl Frames {
    fn left(self) -> u32 {
        self.held.saturating_sub(self.copied)
    }
}

struct Log {
    path: PathBuf,
    open: Arc<Mutex<()>>,
    limits: Limits,
}

impl Log {
    /// Checkpoint as commits come, until the store has gone.
    fn follow(&self, committed: &Receiver<()>) {
        // Whether everything committed has been looked at, and whether the file is
        // then to be emptied.
        let (mut settled, mut grown) = (true, false);
        // What the log held when last looked at, whether that has changed since the last
        // commit was heard of, and how often it was looked at in vain.
        let (mut held, mut changed, mut looks) = (0, true, 0);
        loop {
            let heard = match (settled, grown) {
                (true, false) => committed.recv().map_err(|_| RecvTimeoutError::Disconnected),
                (true, true) => committed.recv_timeout(self.limits.quiet),
                (false, _) => committed.recv_timeout(self.limits.settle),
            };
            let done = match heard {
                Ok(()) => {
                    (settled, changed, looks) = (false, false, 0);
                    std::thread::sleep(self.limits.settle);
                    let _ = committed.try_recv();
                    self.check()
                }
                Err(RecvTimeoutError::Timeout) if settled => {
                    grown = false;
                    self.empty().map(|()| 0)
                }
                Err(RecvTimeoutError::Timeout) => {
                    // SQLite tells of a commit before it writes it, which takes long on a
                    // busy card. Until it's there, there's nothing to look at.
                    looks += 1;
                    settled = changed || looks == LOOKS;
                    let done = self.check();
                    grown = self.file_pages() > u64::from(self.limits.most() / 4);
                    done
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            match done {
                Ok(now) => {
                    // Emptied isn't changed: vacuuming does that.
                    changed |= now != held && now > 0;
                    held = now;
                }
                Err(e) => log::warn!("db: checkpoint: {e}"),
            }
        }
    }

    /// Checkpoint if the log has enough to copy. Returns the pages the log holds.
    fn check(&self) -> Result<u32> {
        self.with(|conn| {
            let started = Instant::now();
            let before = checkpoint(conn, "NOOP")?;
            if before.left() < self.limits.pages {
                return Ok(before.held);
            }
            // Writes went on meanwhile, so there may be some more: a little, copied
            // quickly. Once none is left the next commit starts the log over. If
            // writes outrun the copying, trying again won't catch up.
            let mut now = copy(conn)?;
            let mut was = before.left();
            while now.left() > 0 && now.left() <= was / 2 {
                was = now.left();
                now = copy(conn)?;
            }
            log::debug!(
                "db: checkpointed {} pages in {:.0?}, {} left",
                before.left(),
                started.elapsed(),
                now.left()
            );
            Ok(now.held)
        })
    }

    /// Copy what's left and cut the file to nothing.
    fn empty(&self) -> Result<()> {
        self.with(|conn| {
            // Truncating holds writes back, so there must be nothing left to copy.
            if copy(conn)?.left() == 0 {
                checkpoint(conn, "TRUNCATE")?;
            }
            Ok(())
        })
    }

    /// Run `f` on a connection of its own, open only meanwhile: vacuuming needs the
    /// file to itself.
    fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let _open = lock(&self.open);
        // Not created: the store may have closed, and its file gone.
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(&self.path, flags)?;
        conn.busy_timeout(LOCK_WAIT)?;
        f(&conn)
    }

    fn file_pages(&self) -> u64 {
        let mut wal = self.path.as_os_str().to_owned();
        wal.push("-wal");
        std::fs::metadata(wal).map_or(0, |m| m.len() / 4096)
    }
}

/// A passive checkpoint, and how the log is after it: what the checkpoint says of
/// the log is from before it began.
fn copy(conn: &Connection) -> Result<Frames> {
    checkpoint(conn, "PASSIVE")?;
    checkpoint(conn, "NOOP")
}

/// Run a checkpoint of this kind (`NOOP` only counts). One that can't get a lock
/// copies what it can.
fn checkpoint(conn: &Connection, kind: &str) -> Result<Frames> {
    // Both are -1 for a database not in WAL mode.
    let frames = |n: i64| u32::try_from(n).unwrap_or(0);
    Ok(conn.query_row(&format!("PRAGMA wal_checkpoint({kind})"), [], |r| {
        Ok(Frames { held: frames(r.get(1)?), copied: frames(r.get(2)?) })
    })?)
}
