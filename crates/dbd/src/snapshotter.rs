//! Taking and pruning snapshots off the store's thread.
//!
//! A snapshot reads every page of the database and stores the ones no snapshot
//! has yet ([`db::Snapshots`]). A big database (mail makes it gigabytes) takes a
//! while to read on an SD card, so snapshots are taken on a thread of their own,
//! reading the database file through a connection of their own
//! ([`db::Snapshots::take_file_within`]), while the store's thread goes on answering.
//!
//! dbd takes one a day when anything changed ([`SNAPSHOT_EVERY`]). It checks every
//! [`CHECK_EVERY`], first [`CHECK_FIRST`] after starting so it isn't part of booting,
//! and goes by the newest snapshot's age, so restarting dbd doesn't add any. Each
//! check prunes too. Which snapshots stay is [`db::snapshot::to_prune`]'s choice, in a
//! budget from the disk ([`budget`]): together they may use at most [`SHARE`] of the
//! file system, and never leave less than [`FLOOR`] of it free, or [`FLOOR_MAX`] on a
//! disk so big that's less (15% of a 1 TB disk is far more than needed to keep it
//! from filling, and would refuse every snapshot on a nearly full one). Before
//! taking one, room is made for what it's expected to add ([`upcoming`]): the whole
//! database when there's no page snapshot to share pages with, else [`CHANGED`] of
//! it. A snapshot that would eat into what's kept free is stopped, with an error and
//! nothing kept, rather than fill the disk.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use db::{Error, SnapshotInfo, Snapshots};

/// How often dbd takes a snapshot, when anything changed.
pub const SNAPSHOT_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How often dbd checks whether one is due, and prunes.
pub const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
/// How long after starting dbd first checks.
pub const CHECK_FIRST: Duration = Duration::from_secs(10 * 60);
/// The most of the file system snapshots may use together.
pub const SHARE: f64 = 0.25;
/// How much of the file system snapshots always leave free...
pub const FLOOR: f64 = 0.15;
/// ...or at most this many bytes.
pub const FLOOR_MAX: u64 = 2 << 30;
/// The share of the database a day's snapshot is expected to add once there's one
/// to share pages with: measured on a 1.2 GB mail database, a quiet day changed 6%
/// of its pages and a day of 2,000 new emails 21%, which lz4 brings to about 13%.
pub const CHANGED: f64 = 0.25;

/// The size of a file system and how much of it is free, in bytes.
type Space = dyn Fn(&Path) -> io::Result<(u64, u64)> + Send + Sync;

/// Takes and prunes snapshots of the database file at `db`, one at a time.
pub struct Snapshotter {
    snapshots: Snapshots,
    db: PathBuf,
    /// Held while a snapshot is being taken (and during a restore), so copies don't
    /// overlap.
    busy: Mutex<()>,
    space: Box<Space>,
}

impl Snapshotter {
    /// Snapshots of the database file at `db`, kept in `dir`.
    pub fn new(dir: &Path, db: PathBuf) -> db::Result<Snapshotter> {
        Ok(Snapshotter {
            snapshots: Snapshots::new(dir)?,
            db,
            busy: Mutex::new(()),
            space: Box::new(disk_space),
        })
    }

    /// Wait until no snapshot is being taken, and keep it so while the guard lives.
    pub fn hold(&self) -> MutexGuard<'_, ()> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take a snapshot now, or return the newest if it holds the current state:
    /// pruning first to make room, and after. Waits for one already being taken.
    pub fn take(&self) -> db::Result<SnapshotInfo> {
        let _busy = self.hold();
        self.take_held().map(|(s, _)| s)
    }

    /// [`Snapshotter::take`] with `busy` held. Also says whether it's a new one.
    fn take_held(&self) -> db::Result<(SnapshotInfo, bool)> {
        if let Some(s) = self.snapshots.current(&self.db)? {
            return Ok((s, false));
        }
        let len = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let mut wal = self.db.as_os_str().to_owned();
        wal.push("-wal");
        let upcoming = upcoming(len(&self.db) + len(Path::new(&wal)), self.snapshots.store_bytes());
        self.prune(upcoming)?;
        let (total, free) = (self.space)(self.snapshots.dir()).map_err(|e| Error::Io(e.to_string()))?;
        let floor = floor(total);
        if free < upcoming.saturating_add(floor) {
            return Err(Error::Io(format!(
                "no room for a snapshot: it needs about {} MB, and {} MB is free, of which {} MB stays free",
                upcoming >> 20,
                free >> 20,
                floor >> 20
            )));
        }
        let s = self.snapshots.take_file_within(&self.db, free - floor)?;
        self.prune(0)?;
        Ok((s, true))
    }

    /// The regular check: take a snapshot if the newest is [`SNAPSHOT_EVERY`] old (or
    /// there's none), and prune either way. Does nothing while one is being taken.
    /// Logs what it did.
    pub fn check(&self) {
        let _busy = match self.busy.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let due = match self.snapshots.list() {
            Ok(list) => list.first().is_none_or(|s| now_ms() - s.taken >= SNAPSHOT_EVERY.as_millis() as i64),
            Err(e) => {
                log::error!("dbd: listing snapshots: {e}");
                return;
            }
        };
        let done = if due {
            self.take_held().map(|(s, new)| {
                if new {
                    log::info!("dbd: snapshot {} ({} bytes)", s.name, s.bytes);
                }
            })
        } else {
            self.prune(0)
        };
        if let Err(e) = done {
            log::error!("dbd: snapshot: {e}");
        }
    }

    /// Delete the snapshots that don't fit, keeping room for one of `upcoming` bytes.
    fn prune(&self, upcoming: u64) -> db::Result<()> {
        let held = self.snapshots.list()?.iter().map(|s| s.bytes).sum();
        let (total, free) = (self.space)(self.snapshots.dir()).map_err(|e| Error::Io(e.to_string()))?;
        for s in self.snapshots.prune_to(now_ms(), budget(total, free, held, upcoming))? {
            log::info!("dbd: deleted snapshot {} ({} bytes)", s.name, s.bytes);
        }
        Ok(())
    }
}

/// How many bytes snapshots may use together on a file system of `total` bytes with
/// `free` free, when they hold `held` now and one of about `upcoming` is to be taken:
/// at most [`SHARE`] of the file system, and no more than leaves [`floor`] free, less
/// room for the one to come.
pub fn budget(total: u64, free: u64, held: u64, upcoming: u64) -> u64 {
    let share = (total as f64 * SHARE) as u64;
    let room = held.saturating_add(free).saturating_sub(floor(total));
    share.min(room).saturating_sub(upcoming)
}

/// About how many bytes the next snapshot of a database of `db` bytes adds to a
/// page store of `store` bytes: all of it, compressed, if the store holds less
/// than a quarter of that (no snapshot to share pages with yet), else [`CHANGED`].
pub fn upcoming(db: u64, store: u64) -> u64 {
    if store < db / 4 { db } else { (db as f64 * CHANGED) as u64 }
}

/// How much of a file system of `total` bytes snapshots leave free: [`FLOOR`] of it,
/// at most [`FLOOR_MAX`].
pub fn floor(total: u64) -> u64 {
    ((total as f64 * FLOOR) as u64).min(FLOOR_MAX)
}

/// The size of the file system holding `path`, and how much of it an ordinary
/// process may still use, in bytes.
pub fn disk_space(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: statvfs fills in `st`, a plain C struct, from a NUL-terminated path.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // The block counts are 32-bit on macOS and 64-bit on Linux.
    #[allow(clippy::useless_conversion)]
    let (blocks, avail, size) = (u64::from(st.f_blocks), u64::from(st.f_bavail), u64::from(st.f_frsize));
    Ok((blocks * size, avail * size))
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::Store;
    use serde_json::json;

    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;

    #[test]
    fn the_budget_is_a_share_of_the_disk_and_leaves_some_free() {
        // 12 GB, mostly free: a quarter of it, less room for the next one.
        assert_eq!(budget(12 * GB, 10 * GB, 0, 0), 3 * GB);
        assert_eq!(budget(12 * GB, 10 * GB, 0, GB), 2 * GB);
        // Nearly full with other things: only what keeps 15% free. Snapshots held
        // now count as room, since pruning gives it back.
        let floor = super::floor(12 * GB);
        assert_eq!(floor, (12.0 * GB as f64 * FLOOR) as u64, "15% of a Pi's 12 GB");
        assert_eq!(budget(12 * GB, floor + 500 * MB, 0, 0), 500 * MB);
        assert_eq!(budget(12 * GB, floor + 500 * MB, GB, 0), GB + 500 * MB);
        // A nearly full 1 TB disk still leaves 2 GB free, not 150.
        assert_eq!(super::floor(1024 * GB), FLOOR_MAX);
        assert_eq!(budget(1024 * GB, 15 * GB, 0, 0), 13 * GB);
        // No room at all.
        assert_eq!(budget(12 * GB, MB, 0, 0), 0);
        assert_eq!(budget(12 * GB, 10 * GB, 0, 4 * GB), 0);
    }

    #[test]
    fn the_next_snapshot_is_expected_to_cost_what_changed() {
        // Nothing to share pages with: room for the whole database.
        assert_eq!(upcoming(1200 * MB, 0), 1200 * MB);
        assert_eq!(upcoming(1200 * MB, 100 * MB), 1200 * MB);
        // A page snapshot holds most of it: a quarter.
        assert_eq!(upcoming(1200 * MB, 800 * MB), 300 * MB);
    }

    #[test]
    fn disk_space_reads_the_file_system() {
        let (total, free) = disk_space(&std::env::temp_dir()).unwrap();
        assert!(total > 0 && free <= total);
        assert!(disk_space(Path::new("/no/such/dir")).is_err());
    }

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A store with a note in it, and a snapshotter for it on a pretend disk of
    /// `total` bytes with `free` free.
    fn setup(name: &str, total: u64, free: u64) -> (Dir, Store, Snapshotter) {
        let dir = Dir(std::env::temp_dir().join(format!("dbd-snapshotter-{name}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).unwrap();
        let db = dir.0.join("live.db");
        let mut store = Store::open(&db).unwrap();
        store.create("Note", json!({"v": 1}).as_object().unwrap(), "t").unwrap();
        let mut s = Snapshotter::new(&dir.0.join("snapshots"), db).unwrap();
        s.space = Box::new(move |_| Ok((total, free)));
        (dir, store, s)
    }

    #[test]
    fn a_check_takes_one_when_due_and_not_again_the_same_day() {
        let (_dir, mut store, s) = setup("due", 100 * GB, 90 * GB);
        s.check();
        let first = s.snapshots.list().unwrap();
        assert_eq!(first.len(), 1, "none yet, so one is due");
        // A change, but the newest is less than a day old: nothing new.
        store.create("Note", json!({"v": 2}).as_object().unwrap(), "t").unwrap();
        s.check();
        assert_eq!(s.snapshots.list().unwrap(), first);
        // Asked for, one is taken at once, with the change in it.
        let asked = s.take().unwrap();
        assert_eq!(asked.change_set, store.newest_change_set().unwrap());
        assert_eq!(s.take().unwrap(), asked, "nothing changed since");
    }

    #[test]
    fn a_snapshot_that_would_not_fit_is_skipped() {
        // Free space is below the 2 GB kept free.
        let (_dir, _store, s) = setup("full", 100 * GB, GB);
        let e = s.take().unwrap_err();
        assert!(e.to_string().contains("no room for a snapshot"), "{e}");
        s.check();
        assert_eq!(s.snapshots.list().unwrap(), []);
        // And nothing half-written is left: only the (empty) page store.
        assert_eq!(s.snapshots.list().unwrap(), []);
        for e in std::fs::read_dir(s.snapshots.dir()).unwrap() {
            let name = e.unwrap().file_name().into_string().unwrap();
            assert!(name.starts_with(db::snapshot::STORE_FILE), "{name}");
        }
    }

    #[test]
    fn taking_one_prunes_old_ones_to_the_budget() {
        let (_dir, mut store, s) = setup("prune", 100 * GB, 90 * GB);
        for v in 0..3 {
            store.create("Note", json!({"v": v}).as_object().unwrap(), "t").unwrap();
            s.take().unwrap();
        }
        let list = s.snapshots.list().unwrap();
        assert_eq!(list.len(), 3, "all recent and within budget");
        // Together they cost about one copy: the newest carries the database, the
        // older ones only the pages that changed after them.
        assert!(list[1].bytes + list[2].bytes < list[0].bytes, "{list:?}");
        // A disk whose quarter holds the newest and little more: the next take
        // keeps only itself.
        store.create("Note", json!({"v": 9}).as_object().unwrap(), "t").unwrap();
        let total = 4 * (list[0].bytes + 1);
        let mut s = s;
        s.space = Box::new(move |_| Ok((total, total)));
        let newest = s.take().unwrap();
        let kept = s.snapshots.list().unwrap();
        assert_eq!(kept.iter().map(|s| &s.name).collect::<Vec<_>>(), [&newest.name]);
    }
}
