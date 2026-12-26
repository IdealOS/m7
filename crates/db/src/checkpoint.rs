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
//! copied. Steady writes never leave such a moment: there is always a commit since
//! the thread last looked. Left at that, the log grew to [`LONG`] times the usual
//! size, where a commit checkpoints it itself, and copying the scattered pages of
//! the last half second took one write 3 to 5 s on the Pi's card (#1433).
//!
//! So past [`HELD`] times the usual size each commit asks the thread to catch up
//! and waits for it: [`NAP`] at first, and longer the longer the log has grown, up
//! to [`LONG_NAP`] at [`LONG`] times the usual size. While commits wait the thread
//! copies without a pause, each pass taking what was written during the one before,
//! until one ends with nothing left; the commit that was waiting goes on at once
//! and the next starts the log over. Writes that outrun the card are slowed to
//! what it can take a nap at a time, and none waits for seconds. (The card copies
//! about 300 scattered pages a second. With a nap of 40 ms however long the log,
//! a bulk load still outran it: the log reached 48,000 pages.)
//!
//! A commit checkpoints the log itself only past [`LONG`] times the usual size
//! with no thread to ask: it has failed, or a reader holds the log where it is. (A checkpoint that holds writes back while it catches up can
//! hold them for longer than a write waits, on a busy card: the write is refused.)

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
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

    fn held(&self) -> u32 {
        self.pages.saturating_mul(HELD)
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

/// How many times [`Limits::pages`] the log may grow to before each commit waits a
/// moment for the thread to catch it up.
const HELD: u32 = 4;

/// How long a commit waits for the thread to catch the log up, once the log is
/// [`HELD`] times the usual size: short of what a person notices.
const NAP: Duration = Duration::from_millis(40);

/// And how long once it is [`LONG`] times the usual size: a quarter of the card's
/// pace at its worst, and still half of what a save may take (500 ms, #1433).
const LONG_NAP: Duration = Duration::from_millis(250);

/// How long a commit that leaves `pages` in the log waits for the thread: from
/// [`NAP`] at `held` pages evenly up to [`LONG_NAP`] at `most` and beyond.
fn nap(pages: u32, held: u32, most: u32) -> Duration {
    let over = pages.saturating_sub(held).min(most.saturating_sub(held));
    let span = most.saturating_sub(held).max(1);
    NAP + (LONG_NAP - NAP) * over / span
}

/// How long the thread goes on catching up before it looks at what else there is.
const CATCH_UP: Duration = Duration::from_secs(2);

/// After a catch-up that got nowhere (a reader still needs the log), how long
/// commits don't ask for another.
const REST: Duration = Duration::from_secs(1);

/// What commits ask of the thread once the log is long, and its answer.
#[derive(Default)]
struct CatchUp {
    state: Mutex<Asked>,
    asked: Condvar,
    answered: Condvar,
}

#[derive(Default)]
struct Asked {
    wanted: bool,
    /// How many times the thread has answered.
    answers: u64,
    /// Until when there's no use asking.
    rest_until: Option<Instant>,
}

impl CatchUp {
    fn state(&self) -> MutexGuard<'_, Asked> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask the thread to catch the log up, and wait for its answer for `wait` at
    /// most. False if it was no use asking.
    fn ask(&self, wait: Duration) -> bool {
        let mut state = self.state();
        if state.rest_until.is_some_and(|until| Instant::now() < until) {
            return false;
        }
        state.wanted = true;
        self.asked.notify_one();
        let answers = state.answers;
        let _ = self.answered.wait_timeout_while(state, wait, |s| s.answers == answers);
        true
    }

    fn wanted(&self) -> bool {
        self.state().wanted
    }

    /// Wait for `time`, or until a commit asks.
    fn wait(&self, time: Duration) {
        let _ = self.asked.wait_timeout_while(self.state(), time, |s| !s.wanted);
    }

    /// The thread has done what it could: all of it, or with `rest`, nothing for now.
    fn answer(&self, rest: Option<Duration>) {
        let mut state = self.state();
        state.wanted = false;
        state.answers += 1;
        state.rest_until = rest.map(|rest| Instant::now() + rest);
        self.answered.notify_all();
    }
}

/// How many more times a log that hasn't changed since a commit was heard of is looked at.
const LOOKS: u32 = 50;

/// The thread that checkpoints a store's log. It ends when this is dropped.
pub(crate) struct Checkpointer {
    commits: SyncSender<()>,
    /// Held while the thread has the database open.
    open: Arc<Mutex<()>>,
    /// The pages in the log past which commits checkpoint it themselves.
    most: u32,
    /// The pages in the log past which commits wait for the thread to catch up.
    held: u32,
    catch_up: Arc<CatchUp>,
}

impl Checkpointer {
    pub(crate) fn start(path: &Path, limits: Limits) -> std::io::Result<Checkpointer> {
        // One message waiting says all there is to say: something was committed.
        let (commits, committed) = sync_channel(1);
        let open = Arc::new(Mutex::new(()));
        let catch_up = Arc::new(CatchUp::default());
        let log = Log { path: path.into(), open: open.clone(), limits, catch_up: catch_up.clone() };
        std::thread::Builder::new().name("checkpoint".into()).spawn(move || log.follow(&committed))?;
        Ok(Checkpointer { commits, open, most: limits.most(), held: limits.held(), catch_up })
    }

    /// Have `conn` leave checkpoints to the thread, short of a log gone wild, and tell it of each commit.
    pub(crate) fn attach(&self, conn: &mut Connection) -> Result<()> {
        let (held, most) = (self.held, self.most);
        let (catch_up, wake) = (self.catch_up.clone(), self.commits.clone());
        conn.wal_hook(Some(move |wal: &mut rusqlite::hooks::Wal, pages: i32| {
            let pages = u32::try_from(pages).unwrap_or(0);
            if pages < held {
                return Ok(());
            }
            let start = Instant::now();
            // The thread may be waiting to hear of a commit.
            let _ = wake.try_send(());
            if catch_up.ask(nap(pages, held, most)) {
                crate::spent::held_back(start.elapsed());
            } else if pages >= most {
                // What SQLite's own wal_autocheckpoint does, timed: it runs after the
                // commit's statement has finished, where nothing else counts it. One
                // that can't run now is left for the next commit.
                let _ = wal.checkpoint();
                crate::spent::checkpointed(pages, start.elapsed());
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
    catch_up: Arc<CatchUp>,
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
            if self.catch_up.wanted() {
                match self.catch_up() {
                    Ok(now) => held = now,
                    Err(e) => {
                        log::warn!("db: checkpoint: {e}");
                        self.catch_up.answer(Some(REST));
                    }
                }
                continue;
            }
            let heard = match (settled, grown) {
                (true, false) => committed.recv().map_err(|_| RecvTimeoutError::Disconnected),
                (true, true) => committed.recv_timeout(self.limits.quiet),
                (false, _) => committed.recv_timeout(self.limits.settle),
            };
            let done = match heard {
                Ok(()) => {
                    (settled, changed, looks) = (false, false, 0);
                    self.catch_up.wait(self.limits.settle);
                    let _ = committed.try_recv();
                    if self.catch_up.wanted() {
                        continue;
                    }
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

    /// Copy until nothing is left, while commits wait for it a nap at a time: each
    /// pass has less to copy than the one before. Returns the pages the log holds.
    fn catch_up(&self) -> Result<u32> {
        self.with(|conn| {
            let started = Instant::now();
            let mut now = copy(conn)?;
            let (first, mut passes) = (now, 1);
            // A reader that still needs the log stops the copying where it reads.
            let mut stuck = false;
            while now.left() > 0 && !stuck && started.elapsed() < CATCH_UP {
                let was = now.copied;
                now = copy(conn)?;
                passes += 1;
                stuck = now.copied == was;
            }
            log::debug!(
                "db: caught the log up in {passes} passes and {:.0?}: {} pages held, {} left",
                started.elapsed(),
                first.held,
                now.left()
            );
            if now.left() == 0 {
                self.catch_up.answer(None);
            } else if stuck {
                self.catch_up.answer(Some(REST));
            }
            // Else it goes on, after a look at what else there is.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_wait_longer_the_longer_the_log() {
        let ms = Duration::from_millis;
        assert_eq!(nap(4_000, 4_000, 16_000), ms(40));
        assert_eq!(nap(10_000, 4_000, 16_000), ms(145));
        assert_eq!(nap(16_000, 4_000, 16_000), ms(250));
        assert_eq!(nap(48_000, 4_000, 16_000), ms(250));
        // Limits that leave no room between the two.
        assert_eq!(nap(5, 5, 5), ms(40));
    }
}
