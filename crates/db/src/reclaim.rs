//! Getting space back: trimming documents' history, and vacuuming the file.
//!
//! Nothing else frees a document's bytes. Loro keeps every operation, so an update
//! that removes a field leaves its old value in the document's state; a deleted
//! document keeps its state for undo (unless it's mail: see `purge`); and history compaction (see `retention`)
//! thins `doc_versions` and blobs, not states. SQLite reuses the pages it frees,
//! but the file never shrinks by itself.
//!
//! [`Store::trim`] rewrites documents as Loro *shallow* snapshots of their current
//! state: their history is gone, and with it every value they ever held but no
//! longer do. It can remove fields as it goes (`unset`), without a trace in history.
//! Each trimmed document keeps one version, before and after both its current
//! state, so it still has a history to add to; undoing that version does nothing.
//! Later edits are recorded and undone as usual. Types that sync can't be trimmed.
//! A trim also makes the type's whole fields (see `loro_json`) one plain value
//! each in the documents written before there were any, which is most of what an
//! old email takes.
//!
//! [`Store::vacuum`] writes a compact copy of the database (`VACUUM INTO`) beside
//! it and swaps it in, giving freed pages back to the file system. Unlike an
//! in-place `VACUUM`, which needs room for a temporary copy and then for its
//! write-ahead log, this needs room for one copy. The copy is checked before it's
//! swapped in, and can shrink by itself from then on: [`Store::release_pages`]
//! gives back pages freed later a few at a time, so it needn't be vacuumed again.

use std::path::{Path, PathBuf};

use loro::ExportMode;
use protocol::db::{Query, valid_type};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};

use crate::{
    Error, Kind, Result, Store, change_set, checked_json, load, loro_json, now_ms, query, record_version,
    retention, schemas, sync::synced, write_tx, write_views,
};

/// Most documents [`Store::trim`] looks at in one call.
pub const MAX_TRIM_BATCH: u32 = 1000;

/// What one [`Store::trim`] call did.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Trimmed {
    /// Documents it looked at (of the type, after the cursor).
    pub looked_at: u64,
    /// Documents it trimmed: those that matched and had history or fields to drop.
    pub trimmed: u64,
    /// What the trimmed documents took before and after: their Loro state, logged
    /// updates and JSON copy, in bytes.
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Where to go on from, if there may be more: pass it back as `after`.
    pub next: Option<i64>,
}

/// Free pages [`Store::release_pages`] leaves for new documents to use: this many,
/// or one in fifty of the file's if that's more.
const KEEP_FREE_PAGES: u64 = 4096;

/// What [`Store::vacuum`] did: the database file's size (with its write-ahead
/// log) before and after.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vacuumed {
    pub bytes_before: u64,
    pub bytes_after: u64,
}

impl Store {
    /// Trim the history of up to `limit` live documents of `q`'s type matching its
    /// filter, in creation order from just after cursor `after` (0 to start), and
    /// remove the top-level fields `unset` from them. `q`'s order, limit, offset
    /// and fields don't count. Documents already trimmed, with none of `unset`,
    /// are left as they are. The trims are one change set by `origin`.
    pub fn trim(
        &mut self,
        q: &Query,
        unset: &[String],
        after: i64,
        limit: u32,
        origin: &str,
    ) -> Result<Trimmed> {
        if !valid_type(&q.doc_type) {
            return Err(Error::Invalid(format!("not a document type: {:?}", q.doc_type)));
        }
        if let Some(bad) = unset.iter().find(|f| f.is_empty() || f.starts_with('$')) {
            return Err(Error::Invalid(format!("not a field to unset: {bad:?}")));
        }
        let limit = limit.clamp(1, MAX_TRIM_BATCH);
        let peer = self.peer;
        let tx = write_tx(&mut self.conn)?;
        // Another device's change can't be merged once what it was made to is gone.
        if synced(&tx, &q.doc_type)? {
            return Err(Error::Invalid(format!("{} documents sync, which needs their history", q.doc_type)));
        }
        let rows: Vec<i64> = tx
            .prepare_cached("SELECT doc FROM doc_json WHERE type = ?1 AND doc > ?2 ORDER BY doc LIMIT ?3")?
            .query_map(params![q.doc_type, after, limit], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Trimmed {
            looked_at: rows.len() as u64,
            next: if rows.len() == limit as usize { rows.last().copied() } else { None },
            ..Trimmed::default()
        };
        let whole = schemas::whole_fields(&q.doc_type);
        let patch: Map<String, Value> = unset.iter().map(|f| (f.clone(), Value::Null)).collect();
        let mut set = None;
        let now = now_ms();
        for row in rows {
            if !q.filter.is_empty() {
                let probe = query::compile_probe(q, &[row])?;
                if !tx.prepare_cached(&probe.sql)?.exists(rusqlite::params_from_iter(&probe.params))? {
                    continue;
                }
            }
            let doc = load(&tx, row, peer)?;
            let had: Vec<&String> = unset.iter().filter(|f| loro_json::data(&doc).get(f).is_some()).collect();
            let logged: i64 =
                tx.query_row("SELECT count(*) FROM changes WHERE doc = ?1", [row], |r| r.get(0))?;
            // A whole field written before there were any is still a container for
            // each of its nodes.
            let nested = whole
                .iter()
                .any(|f| matches!(loro_json::data(&doc).get(f), Some(loro::ValueOrContainer::Container(_))));
            if had.is_empty()
                && !nested
                && logged == 0
                && doc.shallow_since_frontiers() == doc.oplog_frontiers()
            {
                continue; // trimmed already
            }
            out.bytes_before += doc_bytes(&tx, row)?;
            if !had.is_empty() {
                loro_json::merge(&loro_json::data(&doc), &patch, &[], &[])?;
                doc.commit();
            }
            if nested && loro_json::make_whole(&doc, whole)? {
                doc.commit();
            }
            let version = doc.oplog_frontiers();
            let snapshot = doc.export(ExportMode::shallow_snapshot(&version))?;
            tx.execute(
                "UPDATE doc_state SET snapshot = ?2, updates = 0 WHERE doc = ?1",
                params![row, snapshot],
            )?;
            tx.execute("DELETE FROM changes WHERE doc = ?1", [row])?;
            // Every recorded version is from before the new start, which can't be
            // read back; their blob records go with them.
            tx.execute("DELETE FROM doc_versions WHERE doc = ?1", [row])?;
            let set = match set {
                Some(s) => s,
                None => *set.insert(change_set(&tx, now, origin, None)?),
            };
            record_version(&tx, row, set, Kind::Update, &version, &version)?;
            if !had.is_empty() {
                let doc_type: String =
                    tx.query_row("SELECT type FROM documents WHERE doc = ?1", [row], |r| r.get(0))?;
                write_views(&tx, row, &doc_type, &checked_json(&doc)?, true)?;
                tx.execute("UPDATE documents SET updated = ?2 WHERE doc = ?1", params![row, now])?;
            }
            retention::record_blobs(&tx, row, set)?;
            out.bytes_after += doc_bytes(&tx, row)?;
            out.trimmed += 1;
        }
        tx.commit()?;
        Ok(out)
    }

    /// About how big the database file would be vacuumed: its pages in use.
    pub fn vacuumed_bytes(&self) -> Result<u64> {
        let pragma = |name: &str| -> Result<u64> {
            Ok(self.conn.pragma_query_value(None, name, |r| r.get::<_, i64>(0))? as u64)
        };
        Ok(pragma("page_count")?.saturating_sub(pragma("freelist_count")?) * pragma("page_size")?)
    }

    /// Rewrite the database file without its free pages, swapping a compact copy
    /// in for it. Takes as long as reading and writing what's in use; nothing else
    /// may have the file open meanwhile (it fails, changing nothing, if anything
    /// does), and no index may be left to build.
    pub fn vacuum(&mut self) -> Result<Vacuumed> {
        let Some(path) = self.conn.path().filter(|p| !p.is_empty()).map(PathBuf::from) else {
            return Err(Error::Invalid("an in-memory database has no file to vacuum".into()));
        };
        if !self.missing_indexes.is_empty() {
            return Err(Error::Invalid("indexes are still being built; vacuum once they're done".into()));
        }
        if self.bodies_layout()?.left.is_some() {
            return Err(Error::Invalid(
                "documents' bodies are still being moved; vacuum once they're done".into(),
            ));
        }
        let bytes_before = self.file_bytes()?;
        let tmp = sibling(&path, ".vacuum.tmp");
        remove_with_journal(&tmp);
        // For the copy, which keeps track of what points to each page (a page in
        // a thousand), so that free ones can be given back.
        self.conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        let copied = self
            .conn
            .execute("VACUUM INTO ?1", [tmp.to_string_lossy()])
            .map_err(Error::from)
            .and_then(|_| std::fs::File::open(&tmp).and_then(|f| f.sync_all()).map_err(|e| io(&tmp, e)))
            .and_then(|_| check_copy(&self.conn, &tmp));
        if let Err(e) = copied {
            remove_with_journal(&tmp);
            return Err(e);
        }
        // The checkpoint thread's connection would count as another one.
        let gate = self.checkpointer.as_ref().map(|c| c.gate());
        let _closed = gate.as_deref().map(crate::checkpoint::lock);
        // Close the live connection, which checkpoints the write-ahead log into the
        // file and deletes it: unless another connection has the file open.
        let old = std::mem::replace(&mut self.conn, Connection::open_in_memory()?);
        if let Err((conn, e)) = old.close() {
            self.conn = conn;
            remove_with_journal(&tmp);
            return Err(e.into());
        }
        let wal = sibling(&path, "-wal");
        if std::fs::metadata(&wal).is_ok_and(|m| m.len() > 0) {
            remove_with_journal(&tmp);
            self.reopen(&path)?;
            return Err(Error::Invalid("another connection has the database open; vacuum later".into()));
        }
        let swapped = std::fs::rename(&tmp, &path).map_err(|e| io(&path, e));
        if swapped.is_err() {
            remove_with_journal(&tmp);
        }
        let _ = std::fs::remove_file(sibling(&path, "-shm"));
        if let Some(dir) = path.parent().and_then(|d| std::fs::File::open(d).ok()) {
            let _ = dir.sync_all();
        }
        self.reopen(&path)?;
        swapped?;
        Ok(Vacuumed { bytes_before, bytes_after: self.file_bytes()? })
    }

    /// Give up to `most` free pages back to the file system, if the file can shrink
    /// by itself (it was vacuumed by a build that has this) and more are free than
    /// it's to keep. Whether there are more to give.
    pub fn release_pages(&self, most: u32) -> Result<bool> {
        const INCREMENTAL: i64 = 2;
        let pragma =
            |name: &str| -> Result<i64> { Ok(self.conn.pragma_query_value(None, name, |r| r.get(0))?) };
        if pragma("auto_vacuum")? != INCREMENTAL {
            return Ok(false);
        }
        let keep = KEEP_FREE_PAGES.max(pragma("page_count")? as u64 / 50);
        let spare = (pragma("freelist_count")? as u64).saturating_sub(keep);
        let now = spare.min(most.into());
        if now > 0 {
            // It frees a page each time it's stepped.
            let mut stmt = self.conn.prepare(&format!("PRAGMA incremental_vacuum({now})"))?;
            let mut rows = stmt.query([])?;
            while rows.next()?.is_some() {}
        }
        Ok(spare > now)
    }

    fn reopen(&mut self, path: &Path) -> Result<()> {
        self.conn = reopen(path);
        match &self.checkpointer {
            Some(c) => c.attach(&mut self.conn),
            None => Ok(()),
        }
    }
}

/// Document `row`'s bytes: its Loro state, logged updates, JSON copy and bodies.
pub(crate) fn doc_bytes(conn: &Connection, row: i64) -> Result<u64> {
    let n: Option<i64> = conn
        .query_row(
            "SELECT length(s.snapshot)
                    + (SELECT IFNULL(sum(length(bytes)), 0) FROM changes WHERE doc = ?1)
                    + IFNULL((SELECT octet_length(json) FROM doc_json WHERE doc = ?1), 0)
                    + IFNULL((SELECT length(fields) FROM bodies WHERE doc = ?1), 0)
             FROM doc_state s WHERE s.doc = ?1",
            [row],
            |r| r.get(0),
        )
        .optional()?;
    Ok(n.unwrap_or(0) as u64)
}

/// Whether the copy at `tmp` is whole: SQLite finds nothing wrong with it, and every
/// table has as many rows as in `live`.
fn check_copy(live: &Connection, tmp: &Path) -> Result<()> {
    let copy = Connection::open_with_flags(tmp, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let bad = |why: String| Err(Error::Io(format!("the compact copy isn't right, so it wasn't used: {why}")));
    let said: String = copy.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if said != "ok" {
        return bad(said);
    }
    let names = |conn: &Connection| -> Result<Vec<(String, bool)>> {
        let sql =
            "SELECT name, type = 'table' AND sql NOT LIKE 'CREATE VIRTUAL%' FROM sqlite_schema ORDER BY name";
        let rows = conn
            .prepare(sql)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    };
    let there = names(live)?;
    if names(&copy)? != there {
        return bad("it has other tables".into());
    }
    for (name, _) in there.iter().filter(|(_, table)| *table) {
        let sql = format!("SELECT count(*) FROM \"{name}\"");
        let rows = |conn: &Connection| conn.query_row(&sql, [], |r| r.get::<_, i64>(0));
        let (was, is) = (rows(live)?, rows(&copy)?);
        if was != is {
            return bad(format!("{name} has {is} rows, not {was}"));
        }
    }
    Ok(())
}

/// Delete a copy that a power cut or crash left unfinished beside `path`.
pub(crate) fn remove_unfinished_copy(path: &Path) {
    remove_with_journal(&sibling(path, ".vacuum.tmp"));
}

/// The store's connection to `path` again, set up as [`Store::open`] sets it up.
/// The file is there and was just open, so failing is a broken system: going on
/// with no database (or an empty one) would lose every write, so it panics, and
/// dbd's restart opens the file afresh.
fn reopen(path: &Path) -> Connection {
    crate::connect(path).unwrap_or_else(|e| panic!("cannot reopen {} after vacuuming: {e}", path.display()))
}

/// `path` with `suffix` added to its file name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Delete a copy and any journal SQLite left beside it.
fn remove_with_journal(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(sibling(path, "-journal"));
}

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::Io(format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_that_lost_something_or_is_damaged_is_refused() {
        let dir = std::env::temp_dir().join(format!("db-check-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Store::open(&dir.join("live.db")).unwrap();
        for n in 0..50 {
            let data = serde_json::json!({"n": n, "text": "word ".repeat(2000)});
            s.create("Memo", data.as_object().unwrap(), "t").unwrap();
        }
        let copy = dir.join("copy.db");
        let make = || {
            let _ = std::fs::remove_file(&copy);
            s.conn.execute("VACUUM INTO ?1", [copy.to_string_lossy()]).unwrap();
        };
        make();
        check_copy(&s.conn, &copy).unwrap();
        for sql in ["DELETE FROM doc_state WHERE doc = 7", "DROP TABLE cache_refs"] {
            make();
            Connection::open(&copy).unwrap().execute_batch(sql).unwrap();
            assert!(check_copy(&s.conn, &copy).is_err(), "{sql}");
        }
        make();
        let mut bytes = std::fs::read(&copy).unwrap();
        let middle = bytes.len() / 2 / 4096 * 4096;
        bytes[middle..middle + 4096 * 8].fill(0xff);
        std::fs::write(&copy, bytes).unwrap();
        assert!(check_copy(&s.conn, &copy).is_err(), "damaged pages");
        drop(s);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
