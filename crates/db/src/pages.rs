//! The page store behind snapshots: each snapshot is the list of the database's
//! pages as they were, and each distinct page is stored once, however many
//! snapshots hold it.
//!
//! Pages are read from the live database through `sqlite_dbpage` (SQLite built with
//! `SQLITE_ENABLE_DBPAGE_VTAB`, set in `.cargo/config.toml`), inside one read
//! transaction, so they're one consistent state, WAL included. The live file keeps
//! its layout from day to day (SQLite changes pages in place and reuses free ones),
//! so most pages are the same as in the last snapshot; a `VACUUM INTO` copy, which
//! renumbers every page, would share almost none.
//!
//! The store is a SQLite file of its own (`pages.db`, in WAL mode): `pages` holds
//! each distinct page, lz4-compressed when that's smaller, found by an xxh3 hash
//! of its bytes and then compared byte for byte, so a hash collision costs a
//! duplicate page, never a wrong one. `snaps` holds each snapshot's list of page
//! ids. A snapshot is written in one transaction, so one cut short leaves nothing;
//! deleting snapshots deletes the pages no other snapshot holds and gives the space
//! back to the file system (`auto_vacuum = INCREMENTAL`). New pages take the ids
//! of deleted ones, so they fill the holes deleting leaves in the table's pages:
//! simulated over months of daily snapshots, the file stays about 1.2 times the
//! bytes it holds, where always taking new ids lets it grow to 1.7.
//!
//! `sizes` holds each stored page's length, so listing snapshots (what each costs)
//! reads a few bytes a page, not the pages: `length(data)` reads the pages, which
//! fill the table's leaves, and reading them all is a gigabyte or more for a mail
//! database, over half a minute on a Pi's SD card. Stores made before `sizes`
//! existed fill it in the first time it's needed ([`SIZED`]).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use xxhash_rust::xxh3::xxh3_64;

use crate::{Error, Result};

/// The store's file, in the snapshot directory.
pub const FILE: &str = "pages.db";

/// `PRAGMA user_version` once `sizes` has a row for every page: a store made
/// before it was added has 0 until it's filled in.
const SIZED: i64 = 1;

/// The store's own SQLite page size: big enough that a stored 4 KB page (a row of
/// up to 4 KB) fits in a leaf beside others rather than spilling to an overflow
/// page.
const STORE_PAGE_SIZE: i64 = 65536;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pages (
    id   INTEGER PRIMARY KEY,
    hash INTEGER NOT NULL,          -- xxh3-64 of the page's bytes
    data BLOB NOT NULL              -- lz4 block, or the page as it is if that's no bigger
) STRICT;
CREATE INDEX IF NOT EXISTS pages_hash ON pages (hash);
CREATE TABLE IF NOT EXISTS snaps (
    name       TEXT PRIMARY KEY,    -- snapshot-<taken>-<change set>.db
    taken      INTEGER NOT NULL,
    change_set INTEGER NOT NULL,    -- the newest it holds, 0 if none
    newest_at  INTEGER,             -- when that change set was made
    page_size  INTEGER NOT NULL,
    pages      BLOB NOT NULL        -- page ids in page order, as zigzag varint deltas
) STRICT;
-- Ids of deleted pages, given to new ones, so they fill the holes deleting left
-- in the table rather than all going at its end.
CREATE TABLE IF NOT EXISTS free_ids (id INTEGER PRIMARY KEY) STRICT;
-- Each page's stored length (of `data`), kept beside it so it's read without it.
CREATE TABLE IF NOT EXISTS sizes (id INTEGER PRIMARY KEY, size INTEGER NOT NULL) STRICT;
";

/// One snapshot in the store.
#[derive(Debug, Clone, PartialEq)]
pub struct Snap {
    pub name: String,
    pub taken: i64,
    pub change_set: i64,
    pub newest_at: Option<i64>,
    /// What keeping it costs beyond the snapshots newer than it: the stored bytes
    /// of the pages no newer one holds, and its page list.
    pub bytes: u64,
}

/// The page store in a snapshot directory.
pub struct PageStore {
    conn: Connection,
    path: PathBuf,
}

impl PageStore {
    /// The store in directory `dir`, made if it isn't there.
    pub fn open(dir: &Path) -> Result<PageStore> {
        let path = dir.join(FILE);
        let conn = Connection::open(&path)?;
        // A snapshot being written holds the write lock for as long as the copy takes.
        conn.busy_timeout(Duration::from_secs(10 * 60))?;
        let fresh: i64 = conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
        if fresh == 0 {
            // Both only take effect on an empty database.
            conn.pragma_update(None, "page_size", STORE_PAGE_SIZE)?;
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // Snapshots are what a restore falls back on: don't lose a committed one.
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.execute_batch(SCHEMA)?;
        if fresh == 0 {
            conn.pragma_update(None, "user_version", SIZED)?;
        }
        Ok(PageStore { conn, path })
    }

    /// Give every page a row in `sizes`, if the store was made before it was
    /// added: reads every page, once.
    fn ensure_sizes(&self) -> Result<()> {
        let sized = |c: &Connection| -> Result<bool> {
            Ok(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? >= SIZED)
        };
        if sized(&self.conn)? {
            return Ok(());
        }
        // The write lock first, then look again: another connection (dbd has two)
        // may have just done it.
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if !sized(&tx)? {
            tx.execute("INSERT OR REPLACE INTO sizes (id, size) SELECT id, length(data) FROM pages", [])?;
            tx.pragma_update(None, "user_version", SIZED)?;
        }
        tx.commit()?;
        // As after a snapshot: the WAL isn't left holding what was written.
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        Ok(())
    }

    /// Bytes the store's files take on disk.
    pub fn file_bytes(&self) -> u64 {
        let len = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let mut wal = self.path.as_os_str().to_owned();
        wal.push("-wal");
        len(&self.path) + len(Path::new(&wal))
    }

    /// Store the current state of `src`'s main database as a snapshot taken at
    /// `taken`, named by [`crate::snapshot::name`]; `taken` goes up while the name
    /// is in use (by the store or, as `in_use` says, elsewhere). Adding more
    /// than `limit` bytes to the disk (the new pages, written twice: to the WAL and
    /// the file) is refused, with nothing kept. Returns the snapshot's name.
    pub fn put(
        &mut self,
        src: &Connection,
        mut taken: i64,
        limit: u64,
        in_use: &dyn Fn(&str) -> bool,
    ) -> Result<String> {
        if !src.is_autocommit() {
            return Err(Error::Invalid("can't snapshot inside a transaction".into()));
        }
        // The store's write lock first (another snapshot may hold it a while), then
        // one read transaction on the source: the change set and every page are the
        // same state.
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        src.execute_batch("BEGIN")?;
        let put = (|| -> Result<String> {
            let newest: Option<(i64, i64)> = src
                .query_row("SELECT id, at FROM change_sets ORDER BY id DESC LIMIT 1", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            let page_size: i64 = src.pragma_query_value(None, "page_size", |r| r.get(0))?;
            let mut find = tx.prepare_cached("SELECT id, data FROM pages WHERE hash = ?1")?;
            let mut insert = tx.prepare_cached("INSERT INTO pages (id, hash, data) VALUES (?1, ?2, ?3)")?;
            let mut size = tx.prepare_cached("INSERT OR REPLACE INTO sizes (id, size) VALUES (?1, ?2)")?;
            let mut reuse = tx.prepare_cached(
                "DELETE FROM free_ids WHERE id = (SELECT min(id) FROM free_ids) RETURNING id",
            )?;
            let mut read =
                src.prepare("SELECT data FROM sqlite_dbpage('main') ORDER BY pgno").map_err(|e| {
                    Error::Invalid(format!(
                        "this build's SQLite can't read pages (build it with \
                         LIBSQLITE3_FLAGS=-DSQLITE_ENABLE_DBPAGE_VTAB): {e}"
                    ))
                })?;
            let mut rows = read.query([])?;
            let mut ids = Vec::new();
            let mut added = 0u64;
            let mut scratch = vec![0u8; page_size as usize];
            while let Some(row) = rows.next()? {
                let page = blob(row, 0)?;
                let hash = xxh3_64(page) as i64;
                let mut found = None;
                let mut same = find.query([hash])?;
                while let Some(r) = same.next()? {
                    if decode(blob(r, 1)?, &mut scratch).is_ok_and(|p| p == page) {
                        found = Some(r.get::<_, i64>(0)?);
                        break;
                    }
                }
                let id = match found {
                    Some(id) => id,
                    None => {
                        let data = encode(page);
                        added += data.len() as u64;
                        if added.saturating_mul(2) > limit {
                            return Err(Error::Io(format!(
                                "no room for a snapshot: it needs more than the {} MB that may be used",
                                limit >> 20
                            )));
                        }
                        let id: Option<i64> = reuse.query_row([], |r| r.get(0)).optional()?;
                        insert.execute(params![id, hash, data])?;
                        let id = tx.last_insert_rowid();
                        size.execute(params![id, data.len() as i64])?;
                        id
                    }
                };
                ids.push(id);
            }
            let change_set = newest.map_or(0, |n| n.0);
            let exists = |name: &str| -> Result<bool> {
                Ok(in_use(name)
                    || tx
                        .query_row("SELECT 1 FROM snaps WHERE name = ?1", [name], |_| Ok(()))
                        .optional()?
                        .is_some())
            };
            while exists(&crate::snapshot::name(taken, change_set))? {
                taken += 1;
            }
            let name = crate::snapshot::name(taken, change_set);
            tx.execute(
                "INSERT INTO snaps (name, taken, change_set, newest_at, page_size, pages) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![name, taken, change_set, newest.map(|n| n.1), page_size, encode_ids(&ids)],
            )?;
            Ok(name)
        })();
        let _ = src.execute_batch("COMMIT");
        let name = put?;
        tx.commit()?;
        // Keep the WAL from holding a whole first snapshot's worth of disk.
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        Ok(name)
    }

    /// Every snapshot, newest first, with what each costs beyond the newer ones:
    /// its share of the store's file, which also holds indexes and free space.
    pub fn list(&self) -> Result<Vec<Snap>> {
        self.ensure_sizes()?;
        let mut sizes: Vec<u32> = Vec::new();
        let mut stmt = self.conn.prepare("SELECT id, size FROM sizes")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (id, len): (i64, i64) = (r.get(0)?, r.get(1)?);
            let id = id as usize;
            if id >= sizes.len() {
                sizes.resize(id + 1, 0);
            }
            sizes[id] = len as u32;
        }
        let mut seen = vec![false; sizes.len()];
        let mut out = Vec::new();
        let mut stmt = self.conn.prepare(
            "SELECT name, taken, change_set, newest_at, pages FROM snaps ORDER BY taken DESC, name DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let pages = blob(r, 4)?;
            let mut bytes = pages.len() as u64;
            for id in decode_ids(pages)? {
                let id = id as usize;
                if id < seen.len() && !seen[id] {
                    seen[id] = true;
                    bytes += u64::from(sizes[id]);
                }
            }
            out.push(Snap {
                name: r.get(0)?,
                taken: r.get(1)?,
                change_set: r.get(2)?,
                newest_at: r.get(3)?,
                bytes,
            });
        }
        let held: u64 = out.iter().map(|s| s.bytes).sum();
        let file = self.file_bytes();
        if held > 0 && file > held {
            for s in &mut out {
                s.bytes = (s.bytes as u128 * file as u128 / held as u128) as u64;
            }
        }
        Ok(out)
    }

    /// Whether snapshot `name` is in the store.
    pub fn has(&self, name: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM snaps WHERE name = ?1", [name], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// When the newest change set in snapshot `name` was made: `None` if there's no
    /// such snapshot, `Some(None)` if it holds no change sets.
    pub fn newest_at(&self, name: &str) -> Result<Option<Option<i64>>> {
        Ok(self
            .conn
            .query_row("SELECT newest_at FROM snaps WHERE name = ?1", [name], |r| r.get(0))
            .optional()?)
    }

    /// How many bytes snapshot `name` is as a database file of its own.
    pub fn len(&self, name: &str) -> Result<Option<u64>> {
        self.conn
            .query_row("SELECT page_size, pages FROM snaps WHERE name = ?1", [name], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()?
            .map(|(size, pages)| Ok(size as u64 * decode_ids(&pages)?.len() as u64))
            .transpose()
    }

    /// Delete snapshots `names`, and the pages only they held.
    pub fn delete(&mut self, names: &[String]) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        self.ensure_sizes()?;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for name in names {
            tx.execute("DELETE FROM snaps WHERE name = ?1", [name])?;
        }
        let mut held = Vec::<bool>::new();
        {
            let mut stmt = tx.prepare("SELECT pages FROM snaps")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                for id in decode_ids(blob(r, 0)?)? {
                    let id = id as usize;
                    if id >= held.len() {
                        held.resize(id + 1, false);
                    }
                    held[id] = true;
                }
            }
            let unheld: Vec<i64> = tx
                .prepare("SELECT id FROM pages")?
                .query_map([], |r| r.get::<_, i64>(0))?
                .filter(|id| id.as_ref().map_or(true, |&id| !held.get(id as usize).copied().unwrap_or(false)))
                .collect::<rusqlite::Result<_>>()?;
            let mut delete = tx.prepare("DELETE FROM pages WHERE id = ?1")?;
            let mut unsize = tx.prepare("DELETE FROM sizes WHERE id = ?1")?;
            let mut free = tx.prepare("INSERT OR IGNORE INTO free_ids (id) VALUES (?1)")?;
            for id in unheld {
                delete.execute([id])?;
                unsize.execute([id])?;
                free.execute([id])?;
            }
        }
        if tx.query_row("SELECT 1 FROM pages LIMIT 1", [], |_| Ok(())).optional()?.is_none() {
            tx.execute("DELETE FROM free_ids", [])?;
        }
        tx.commit()?;
        // Each step gives back one free page: step to the end.
        let mut vacuum = self.conn.prepare("PRAGMA incremental_vacuum")?;
        let mut rows = vacuum.query([])?;
        while rows.next()?.is_some() {}
        drop(rows);
        drop(vacuum);
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        Ok(())
    }

    /// Write snapshot `name` to `out` as a database file of its own (rollback
    /// journal mode, whatever the live one was in). Returns the bytes written.
    pub fn export(&mut self, name: &str, out: &mut dyn Write, progress: &mut dyn FnMut(u64)) -> Result<u64> {
        // A read transaction, so pages being deleted meanwhile are still there.
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let (page_size, pages): (i64, Vec<u8>) = tx
            .query_row("SELECT page_size, pages FROM snaps WHERE name = ?1", [name], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("snapshot {name}")))?;
        let mut get = tx.prepare("SELECT data FROM pages WHERE id = ?1")?;
        let mut page = vec![0u8; page_size as usize];
        let mut written = 0u64;
        for (i, id) in decode_ids(&pages)?.into_iter().enumerate() {
            let data: Vec<u8> = get
                .query_row([id], |r| r.get(0))
                .optional()?
                .ok_or_else(|| Error::Invalid(format!("snapshot {name} is missing page {}", i + 1)))?;
            decode(&data, &mut page)
                .map_err(|e| Error::Invalid(format!("snapshot {name}: page {} is damaged: {e}", i + 1)))?;
            if i == 0 && page.len() > 19 {
                // The file format's write and read versions: 2 is WAL, 1 rollback. A
                // snapshot is one file, readable without a -wal beside it.
                page[18] = 1;
                page[19] = 1;
            }
            out.write_all(&page).map_err(|e| Error::Io(e.to_string()))?;
            written += page.len() as u64;
            progress(written);
        }
        Ok(written)
    }
}

/// Column `i` of `row`, a blob.
fn blob<'a>(row: &'a rusqlite::Row, i: usize) -> Result<&'a [u8]> {
    row.get_ref(i)?.as_blob().map_err(|e| Error::Invalid(format!("the page store is damaged: {e}")))
}

/// A page as stored: lz4 if that's smaller, else as it is.
fn encode(page: &[u8]) -> Vec<u8> {
    let packed = lz4_flex::block::compress(page);
    if packed.len() < page.len() { packed } else { page.to_vec() }
}

/// A stored page back into `page` (the database's page size): as it is if it's
/// that long, else unpacked.
fn decode<'a>(data: &[u8], page: &'a mut [u8]) -> std::result::Result<&'a [u8], String> {
    if data.len() == page.len() {
        page.copy_from_slice(data);
        return Ok(page);
    }
    match lz4_flex::block::decompress_into(data, page) {
        Ok(n) if n == page.len() => Ok(page),
        Ok(n) => Err(format!("{n} bytes, not {}", page.len())),
        Err(e) => Err(e.to_string()),
    }
}

/// Page ids as zigzag varint deltas: consecutive ids, the usual case, take a byte.
fn encode_ids(ids: &[i64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ids.len() + 8);
    let mut prev = 0i64;
    for &id in ids {
        let d = id.wrapping_sub(prev);
        prev = id;
        let mut z = ((d << 1) ^ (d >> 63)) as u64;
        loop {
            let b = (z & 0x7f) as u8;
            z >>= 7;
            if z == 0 {
                out.push(b);
                break;
            }
            out.push(b | 0x80);
        }
    }
    out
}

fn decode_ids(mut bytes: &[u8]) -> Result<Vec<i64>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut prev = 0i64;
    while !bytes.is_empty() {
        let mut z = 0u64;
        let mut shift = 0;
        loop {
            let Some((&b, rest)) = bytes.split_first() else {
                return Err(Error::Invalid("a snapshot's page list is cut short".into()));
            };
            bytes = rest;
            if shift > 63 {
                return Err(Error::Invalid("a snapshot's page list is damaged".into()));
            }
            z |= u64::from(b & 0x7f) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                break;
            }
        }
        let d = ((z >> 1) as i64) ^ -((z & 1) as i64);
        prev = prev.wrapping_add(d);
        out.push(prev);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ids_round_trip() {
        for ids in [vec![], vec![1, 2, 3, 4], vec![5, 1, 900_000, 900_001, 2, i64::MAX, 0]] {
            assert_eq!(decode_ids(&encode_ids(&ids)).unwrap(), ids);
        }
        assert_eq!(encode_ids(&(1..=1000).collect::<Vec<_>>()).len(), 1000, "a byte each");
        assert!(decode_ids(&[0x80]).is_err());
    }

    #[test]
    fn pages_pack_when_that_is_smaller() {
        let zeros = vec![0u8; 4096];
        let packed = encode(&zeros);
        assert!(packed.len() < 100);
        let mut page = vec![1u8; 4096];
        assert!(decode(&packed, &mut page).unwrap() == &zeros[..]);
        // Bytes that don't compress are kept as they are.
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let noise: Vec<u8> = (0..4096)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        assert!(encode(&noise) == noise, "kept as it is");
        assert!(decode(&noise, &mut page).unwrap() == &noise[..]);
        assert!(decode(&packed[..packed.len() - 1], &mut page).is_err());
    }
}
