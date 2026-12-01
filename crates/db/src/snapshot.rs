//! Snapshots: whole copies of the database, taken while it's in use.
//!
//! A snapshot is a SQLite file made with `VACUUM INTO`, which reads one consistent
//! state of the database (in WAL mode, while writes go on) and writes it compactly,
//! without free pages. It can come from the store's own connection
//! ([`Snapshots::take`]) or from a connection of its own ([`Snapshots::take_file`]),
//! which leaves the store free to answer requests while a big database is copied.
//! Blobs are immutable files named by their hash, so a snapshot only needs the
//! database. Snapshots are named `snapshot-<taken ms>-<newest change set>.db`, after
//! what the copy holds, and live in one directory, by default next to the database.
//! A copy is written to a hidden `.snapshot-….db.tmp` file and renamed when done;
//! one that fails is deleted, and [`Snapshots::remove_partial`] clears any left by a
//! process that was killed mid-copy.
//!
//! Each snapshot is a whole copy, so which to keep is decided by age and by bytes
//! ([`to_prune`]): every one from the last day, then one a day for a week, and of
//! those only the newest that fit in a budget the caller sets from the disk.
//!
//! Restoring copies a snapshot back over the live database (SQLite's backup API),
//! after first taking a snapshot of the current state, so a restore can itself be
//! undone. A snapshot from an older build is migrated as it's restored; one from a
//! newer build is refused, and so is another device's, unless the restore adopts it:
//! a new device restoring a backup takes on the backed-up device's identity.
//!
//! Backups (`backupd`) are snapshots copied to a drive with the blobs they refer
//! to; [`describe`] reads what a snapshot file holds without opening it as a store.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, MAIN_DB, OpenFlags, OptionalExtension};

use crate::{Error, Result, SCHEMA_VERSION, Store, migrate, now_ms, read_peer, schema_version, schemas};

/// [`to_prune`] keeps every snapshot taken within this long (milliseconds): a day.
pub const RECENT_MS: i64 = 24 * 60 * 60 * 1000;
/// Then the newest of each day, for this many days.
pub const DAILY_DAYS: i64 = 7;

/// One snapshot on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotInfo {
    /// The file name, which is how a snapshot is restored.
    pub name: String,
    /// When it was taken, in milliseconds since the epoch.
    pub taken: i64,
    /// The newest change set it holds.
    pub change_set: i64,
    pub bytes: u64,
}

/// The snapshot directory.
pub struct Snapshots {
    dir: PathBuf,
}

impl Snapshots {
    /// Snapshots kept in `dir`, which is created if needed.
    pub fn new(dir: impl Into<PathBuf>) -> Result<Snapshots> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir).map_err(|e| io(&dir, e))?;
        Ok(Snapshots { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Take a snapshot of `store`, unless the newest one already holds exactly its
    /// current state; either way, return that snapshot. The store's connection is
    /// busy until the copy is written; see [`Snapshots::take_file`].
    pub fn take(&self, store: &Store) -> Result<SnapshotInfo> {
        self.take_from(&store.conn)
    }

    /// [`Snapshots::take`] from the database file at `db`, on a connection of its
    /// own, so the store's connection stays free: in WAL mode the copy reads one
    /// consistent state while the store goes on writing.
    pub fn take_file(&self, db: &Path) -> Result<SnapshotInfo> {
        self.take_from(&open_source(db)?)
    }

    /// The newest snapshot, if it holds exactly the current state of the database
    /// file at `db`: taking one now would only return it.
    pub fn current(&self, db: &Path) -> Result<Option<SnapshotInfo>> {
        self.current_of(&open_source(db)?)
    }

    fn current_of(&self, conn: &Connection) -> Result<Option<SnapshotInfo>> {
        let newest = newest_change_set(conn)?;
        let Some(latest) = self.list()?.into_iter().next() else { return Ok(None) };
        if latest.change_set != newest {
            return Ok(None);
        }
        // The same change set id can come back after a restore, so check it's the
        // same change set too.
        let at_of = |conn: &Connection| -> Result<Option<i64>> {
            Ok(conn
                .query_row("SELECT at FROM change_sets WHERE id = ?1", [newest], |r| r.get(0))
                .optional()?)
        };
        let snap =
            Connection::open_with_flags(self.dir.join(&latest.name), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok((at_of(&snap)? == at_of(conn)?).then_some(latest))
    }

    fn take_from(&self, conn: &Connection) -> Result<SnapshotInfo> {
        if let Some(latest) = self.current_of(conn)? {
            return Ok(latest);
        }
        let mut taken = now_ms();
        // Two copies started in the same millisecond would share a temporary name.
        let tmp = loop {
            let tmp = self.dir.join(format!(".snapshot-{taken}.db.tmp"));
            if !tmp.exists() {
                break tmp;
            }
            taken += 1;
        };
        let copied = (|| -> Result<i64> {
            let path =
                tmp.to_str().ok_or_else(|| Error::Invalid("the snapshot directory isn't UTF-8".into()))?;
            conn.execute("VACUUM INTO ?1", [path])?;
            // A snapshot is one self-contained file, readable without -wal and -shm
            // files, whatever mode the live database is in.
            let copy = Connection::open(&tmp)?;
            copy.pragma_update(None, "journal_mode", "DELETE")?;
            // Writes may have landed since the newest change set was read; the
            // name says what the copy holds.
            newest_change_set(&copy)
        })();
        let change_set = match copied {
            Ok(c) => c,
            Err(e) => {
                remove_tmp(&tmp);
                return Err(e);
            }
        };
        while self.dir.join(name(taken, change_set)).exists() {
            taken += 1;
        }
        let final_path = self.dir.join(name(taken, change_set));
        if let Err(e) = std::fs::rename(&tmp, &final_path) {
            remove_tmp(&tmp);
            return Err(io(&final_path, e));
        }
        info(&final_path)?.ok_or_else(|| Error::Invalid("the snapshot vanished as it was written".into()))
    }

    /// Delete copies left half-written (`.snapshot-….db.tmp` and their journals) by a
    /// process stopped mid-copy. Only for when nothing is taking a snapshot here.
    /// Returns the names deleted.
    pub fn remove_partial(&self) -> Result<Vec<String>> {
        let mut removed = Vec::new();
        for entry in std::fs::read_dir(&self.dir).map_err(|e| io(&self.dir, e))? {
            let entry = entry.map_err(|e| io(&self.dir, e))?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            if name.starts_with(".snapshot-") && name.contains(".db.tmp") && entry.path().is_file() {
                std::fs::remove_file(entry.path()).map_err(|e| io(&entry.path(), e))?;
                removed.push(name);
            }
        }
        removed.sort();
        Ok(removed)
    }

    /// Every snapshot, newest first.
    pub fn list(&self) -> Result<Vec<SnapshotInfo>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&self.dir).map_err(|e| io(&self.dir, e))? {
            let entry = entry.map_err(|e| io(&self.dir, e))?;
            if let Some(i) = info(&entry.path())? {
                out.push(i);
            }
        }
        out.sort_by(|a, b| b.taken.cmp(&a.taken).then(b.name.cmp(&a.name)));
        Ok(out)
    }

    /// Delete the snapshots [`to_prune`] picks, as of `now` (milliseconds since the
    /// epoch) with `budget` bytes for all of them. Returns those deleted.
    pub fn prune_to(&self, now: i64, budget: u64) -> Result<Vec<SnapshotInfo>> {
        let old = to_prune(&self.list()?, now, budget);
        for s in &old {
            let path = self.dir.join(&s.name);
            std::fs::remove_file(&path).map_err(|e| io(&path, e))?;
        }
        Ok(old)
    }

    /// Delete all but the newest `keep` snapshots. Returns how many were deleted.
    pub fn prune(&self, keep: usize) -> Result<usize> {
        let old = self.list()?.into_iter().skip(keep).collect::<Vec<_>>();
        for s in &old {
            let path = self.dir.join(&s.name);
            std::fs::remove_file(&path).map_err(|e| io(&path, e))?;
        }
        Ok(old.len())
    }

    /// Replace `store`'s contents with snapshot `name`, first taking a snapshot of
    /// what's there now. Returns that snapshot, so the restore can be undone.
    pub fn restore(&self, store: &mut Store, name: &str) -> Result<SnapshotInfo> {
        self.restore_as(store, name, false)
    }

    /// [`Snapshots::restore`], but with `adopt` a snapshot of another device's
    /// database is taken too, and this device becomes that one (its Loro peer id).
    /// That's how a new device restores a backup.
    pub fn restore_as(&self, store: &mut Store, name: &str, adopt: bool) -> Result<SnapshotInfo> {
        let Some(snap) = parse_name(name) else {
            return Err(Error::Invalid(format!("not a snapshot name: {name:?}")));
        };
        let path = self.dir.join(name);
        if info(&path)?.is_none() {
            return Err(Error::NotFound(format!("snapshot {name}")));
        }
        check(&path, (!adopt).then_some(store.peer))?;
        let saved = self.take(store)?;
        store.conn.restore(MAIN_DB, &path, rusqlite::backup::NO_PROGRESS)?;
        // The restored copy came from a DELETE-mode file; keep the live one in WAL.
        if store.conn.path().is_some_and(|p| !p.is_empty()) {
            store.conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        migrate(&store.conn)?;
        schemas::sync_indexes(&store.conn)?;
        store.peer = read_peer(&store.conn)?;
        debug_assert_eq!(snap.1, store.newest_change_set()?);
        Ok(saved)
    }
}

/// Which of `list` (newest first, as [`Snapshots::list`] gives it) to delete, as of
/// `now` (milliseconds since the epoch). By age: every snapshot from the last
/// [`RECENT_MS`], then the newest of each day for [`DAILY_DAYS`] days; older ones
/// go. Then by size: of those, the newest that fit in `budget` bytes together, the
/// first that doesn't fit and all older. The newest is always kept, whatever its
/// age or size, so there's always one to restore.
pub fn to_prune(list: &[SnapshotInfo], now: i64, budget: u64) -> Vec<SnapshotInfo> {
    let mut days = HashSet::new();
    let mut used = 0u64;
    let mut full = false;
    let mut old = Vec::new();
    for (i, s) in list.iter().enumerate() {
        let age = now - s.taken;
        let by_age = i == 0 || age < RECENT_MS || {
            let day = age / RECENT_MS;
            day <= DAILY_DAYS && days.insert(day)
        };
        full = full || (i > 0 && used + s.bytes > budget);
        if by_age && !full {
            used += s.bytes;
        } else {
            old.push(s.clone());
        }
    }
    old
}

/// A connection of its own to the database file at `db`, to copy it from.
fn open_source(db: &Path) -> Result<Connection> {
    let conn =
        Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_secs(10))?;
    Ok(conn)
}

fn newest_change_set(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT IFNULL(MAX(id), 0) FROM change_sets", [], |r| r.get(0))?)
}

/// Delete a copy that failed, with any journal SQLite left beside it.
fn remove_tmp(tmp: &Path) {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut p = tmp.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(p);
    }
}

/// What a snapshot file holds, read without opening it as a store.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotFacts {
    /// The Loro peer id of the device it's from.
    pub peer: u64,
    pub schema_version: i64,
    /// The newest change set it holds (0 if none).
    pub change_set: i64,
    /// Every blob it records, with its size: what a backup must carry with it.
    pub blobs: Vec<(String, u64)>,
}

/// Read the snapshot file at `path`, refusing one that is damaged or from a newer
/// build.
pub fn describe(path: &Path) -> Result<SnapshotFacts> {
    check(path, None)?;
    let snap = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let change_set = snap.query_row("SELECT IFNULL(max(id), 0) FROM change_sets", [], |r| r.get(0))?;
    let blobs = blobs_in(&snap)?;
    Ok(SnapshotFacts { peer: read_peer(&snap)?, schema_version: schema_version(&snap)?, change_set, blobs })
}

/// The blobs the snapshot file at `path` records, without checking the file first
/// (as [`describe`] does): for going over many snapshots quickly.
pub fn blobs_of(path: &Path) -> Result<Vec<(String, u64)>> {
    blobs_in(&Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?)
}

fn blobs_in(snap: &Connection) -> Result<Vec<(String, u64)>> {
    Ok(snap
        .prepare("SELECT hash, size FROM blobs ORDER BY hash")?
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Refuse a snapshot that is damaged, from a newer build, or (given `peer`) from
/// another device.
fn check(path: &Path, peer: Option<u64>) -> Result<()> {
    let snap = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let ok: String = snap.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if ok != "ok" {
        return Err(Error::Invalid(format!("the snapshot is damaged: {ok}")));
    }
    let version = schema_version(&snap)?;
    if version > SCHEMA_VERSION {
        return Err(Error::Invalid(format!(
            "the snapshot's schema version {version} is newer than this build ({SCHEMA_VERSION})"
        )));
    }
    if peer.is_some_and(|p| read_peer(&snap).ok() != Some(p)) {
        return Err(Error::Invalid("the snapshot is of another device's database".into()));
    }
    Ok(())
}

/// The file name of a snapshot taken at `taken` holding up to `change_set`.
pub fn name(taken: i64, change_set: i64) -> String {
    format!("snapshot-{taken}-{change_set}.db")
}

/// (taken, change set) from a snapshot's file name, if it is one.
pub fn parse_name(name: &str) -> Option<(i64, i64)> {
    let (taken, set) = name.strip_prefix("snapshot-")?.strip_suffix(".db")?.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 19 && s.bytes().all(|b| b.is_ascii_digit());
    (digits(taken) && digits(set)).then(|| Some((taken.parse().ok()?, set.parse().ok()?)))?
}

/// The snapshot at `path`, if it's a snapshot file.
fn info(path: &Path) -> Result<Option<SnapshotInfo>> {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return Ok(None) };
    let Some((taken, change_set)) = parse_name(name) else { return Ok(None) };
    let meta = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(path, e)),
    };
    Ok(Some(SnapshotInfo { name: name.into(), taken, change_set, bytes: meta.len() }))
}

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::Io(format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * 60 * 1000;
    const NOW: i64 = 1_800_000_000_000;

    /// A snapshot taken `hours` ago, `mb` megabytes big.
    fn snap(hours: i64, mb: u64) -> SnapshotInfo {
        let taken = NOW - hours * HOUR;
        SnapshotInfo { name: name(taken, taken), taken, change_set: taken, bytes: mb << 20 }
    }

    fn ages(list: &[SnapshotInfo]) -> Vec<i64> {
        list.iter().map(|s| (NOW - s.taken) / HOUR).collect()
    }

    #[test]
    fn a_day_of_snapshots_then_one_a_day_for_a_week() {
        // Hourly for the last 30 hours, then every 6 hours back to 10 days.
        let mut list: Vec<_> = (0..30).map(|h| snap(h, 1)).collect();
        list.extend((5..40).map(|q| snap(q * 6, 1)));
        let gone = to_prune(&list, NOW, u64::MAX);
        let kept: Vec<i64> = ages(&list).into_iter().filter(|a| !ages(&gone).contains(a)).collect();
        // Everything under 24 hours, then the newest of each day: 24, 48, ... 168.
        let mut want: Vec<i64> = (0..24).collect();
        want.extend([24, 48, 72, 96, 120, 144, 168]);
        assert_eq!(kept, want);
    }

    #[test]
    fn the_budget_keeps_the_newest_that_fit() {
        let list = [snap(0, 400), snap(1, 400), snap(2, 400), snap(3, 100)];
        // 1000 MB fits two of 400; the third doesn't, so it and everything older go,
        // even the small one that would have fitted.
        assert_eq!(ages(&to_prune(&list, NOW, 1000 << 20)), [2, 3]);
        assert_eq!(ages(&to_prune(&list, NOW, 800 << 20)), [2, 3], "exactly full");
        assert_eq!(ages(&to_prune(&list, NOW, u64::MAX)), Vec::<i64>::new());
    }

    #[test]
    fn the_newest_is_always_kept() {
        // Bigger than the whole budget, and older than a week.
        assert_eq!(to_prune(&[snap(400, 2000), snap(500, 1)], NOW, 0), [snap(500, 1)]);
        assert_eq!(to_prune(&[snap(0, 2000)], NOW, 0), []);
        assert_eq!(to_prune(&[], NOW, 0), []);
    }

    #[test]
    fn a_snapshot_from_the_future_counts_as_recent() {
        // The clock was wrong, or was set back.
        assert_eq!(to_prune(&[snap(0, 1), snap(-5, 1)], NOW, u64::MAX), []);
    }
}
