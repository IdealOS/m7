//! Local restore points: every document as it was at a moment, mail left out but for
//! emails still to be sent.
//!
//! A copy of the database's pages would be gigabytes on a device with mail, so a
//! restore point is per document, like an offsite backup:
//! each live document's Loro snapshot and the updates logged since
//! ([`crate::export::DocParts`]), each stored once however many points hold it. An
//! hour's edits cost those edits, and a Pi full of mail starts from about 3 MB.
//!
//! Points are kept in a file of their own ([`FILE`]), so damage to the database
//! leaves them. Blobs aren't copied, being immutable files already: a point lists
//! those its documents refer to, and history compaction keeps them while it does
//! ([`Points::held_blobs`]). A document erased for good leaves the points too
//! ([`crate::erase()`]).
//!
//! [`Store::go_back`] puts documents back as they were in a point, as one ordinary
//! change set: undoable, synced like any edit, and with mail left alone.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::erase::{Forgotten, Leaving, SeenBlobs, needed};
use crate::export::{DocParts, Read};
use crate::import::{assemble, hold_unsent, insert_doc};
use crate::retention::DAY_MS;
use crate::{
    Before, Error, Result, Store, change_set, delete_row, invalid, load, log_change, log_state, loro_json,
    now_ms, refs, restore_row, schemas, sha256, sync, write_tx,
};

/// The file restore points are kept in.
pub const FILE: &str = "points.db";
/// Every point younger than this stays: dbd takes one an hour.
pub const KEEP_ALL: i64 = DAY_MS;
/// Then the last of each day stays until it's this old, and the last of each week
/// until it's [`KEEP_WEEKLY`].
pub const KEEP_DAILY: i64 = 30 * DAY_MS;
pub const KEEP_WEEKLY: i64 = 365 * DAY_MS;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pieces (
    hash TEXT PRIMARY KEY,          -- SHA-256 of the piece
    data BLOB NOT NULL              -- it, as lz4 with its size in front
) STRICT;
CREATE TABLE IF NOT EXISTS points (
    taken      INTEGER PRIMARY KEY, -- ms since the epoch, which names it
    change_set INTEGER NOT NULL,    -- the newest it holds, 0 if none
    docs       INTEGER NOT NULL,
    body       BLOB NOT NULL        -- its documents and blobs (Body), as JSON, lz4
) STRICT;
";

/// One restore point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointInfo {
    /// When it was taken, in ms since the epoch: its name.
    pub taken: i64,
    /// The newest change set it holds.
    pub change_set: i64,
    /// How many documents it holds.
    pub docs: u64,
}

/// What a point holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Body {
    docs: Vec<Entry>,
    /// The blobs they refer to.
    blobs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    id: String,
    #[serde(rename = "type")]
    doc_type: String,
    created: i64,
    updated: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    creator: Option<String>,
    /// Its snapshot's hash, then its updates', oldest first.
    pieces: Vec<String>,
}

/// The restore points in one directory.
pub struct Points {
    conn: Connection,
}

impl Points {
    /// The points in `dir`, which is created if needed.
    pub fn open(dir: &Path) -> Result<Points> {
        std::fs::create_dir_all(dir).map_err(|e| Error::Io(format!("{}: {e}", dir.display())))?;
        let conn = Connection::open(dir.join(FILE))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // They're for when something went wrong: safe on the disk before they count.
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Points { conn })
    }

    /// Write one point of `live` as a file of its own at `path`, which must not exist:
    /// a backup on a drive. The caller syncs it.
    pub fn write_file(path: &Path, live: &Read, left_out: &[String], now: i64) -> Result<PointInfo> {
        let conn = Connection::open(path)?;
        // One file, with no journal beside it: half-written, it's thrown away.
        conn.pragma_update(None, "journal_mode", "OFF")?;
        conn.pragma_update(None, "synchronous", "OFF")?;
        conn.execute_batch(SCHEMA)?;
        let info = Points { conn }.take(live, left_out, now)?;
        Ok(info.expect("the first point is always taken"))
    }

    /// The point in the file [`Points::write_file`] wrote at `path`, read-only.
    pub fn open_file(path: &Path) -> Result<(Points, PointInfo)> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let points = Points { conn };
        let info = points.list()?.first().copied();
        Ok((points, info.ok_or_else(|| Error::Invalid(format!("{} holds nothing", path.display())))?))
    }

    /// Whether point `taken` holds just what point `other_taken` of `other` does.
    pub fn same(&self, taken: i64, other: &Points, other_taken: i64) -> Result<bool> {
        Ok(read_body(&self.conn, taken)? == read_body(&other.conn, other_taken)?)
    }

    /// The blobs the documents in point `taken` refer to.
    pub fn blobs(&self, taken: i64) -> Result<Vec<String>> {
        Ok(read_body(&self.conn, taken)?.blobs)
    }

    /// Take a point of `live`, leaving out the types `left_out`, unless the newest
    /// holds the same. Returns the new one, if any.
    pub fn take(&mut self, live: &Read, left_out: &[String], now: i64) -> Result<Option<PointInfo>> {
        let change_set = live.newest_change_set()?.map_or(0, |(id, _)| id);
        let newest = self.list()?.first().copied();
        if newest.is_some_and(|n| n.change_set == change_set) {
            return Ok(None);
        }
        let tx = self.conn.transaction()?;
        let mut docs = Vec::new();
        live.each_doc(left_out, |d| {
            let mut pieces = Vec::with_capacity(1 + d.changes.len());
            for piece in std::iter::once(&d.snapshot).chain(&d.changes) {
                let hash = sha256::hex(piece);
                if !tx.prepare_cached("SELECT 1 FROM pieces WHERE hash = ?1")?.exists([&hash])? {
                    tx.prepare_cached("INSERT INTO pieces (hash, data) VALUES (?1, ?2)")?
                        .execute(params![hash, lz4_flex::compress_prepend_size(piece)])?;
                }
                pieces.push(hash);
            }
            docs.push(Entry {
                id: d.id,
                doc_type: d.doc_type,
                created: d.created,
                updated: d.updated,
                creator: d.creator,
                pieces,
            });
            Ok(())
        })?;
        let blobs = live.blobs(left_out)?.into_iter().map(|(hash, _)| hash).collect();
        let body = Body { docs, blobs };
        // Only mail changed, which no point holds.
        if let Some(n) = newest
            && read_body(&tx, n.taken)? == body
        {
            return Ok(None);
        }
        // Never before the newest, whatever the clock says: the time is its name.
        let taken = newest.map_or(now, |n| now.max(n.taken + 1));
        let info = PointInfo { taken, change_set, docs: body.docs.len() as u64 };
        tx.execute(
            "INSERT INTO points (taken, change_set, docs, body) VALUES (?1, ?2, ?3, ?4)",
            params![taken, change_set, info.docs as i64, pack_body(&body)?],
        )?;
        tx.commit()?;
        Ok(Some(info))
    }

    /// The points, newest first.
    pub fn list(&self) -> Result<Vec<PointInfo>> {
        let mut stmt =
            self.conn.prepare_cached("SELECT taken, change_set, docs FROM points ORDER BY taken DESC")?;
        let rows = stmt.query_map([], |r| {
            Ok(PointInfo { taken: r.get(0)?, change_set: r.get(1)?, docs: r.get::<_, i64>(2)? as u64 })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The documents in point `taken`: all of them, or those with the ids `only`.
    /// Every piece is checked against its hash.
    pub fn read(&self, taken: i64, only: Option<&[String]>) -> Result<Vec<DocParts>> {
        let body = read_body(&self.conn, taken)?;
        let wanted = |id: &String| only.is_none_or(|ids| ids.contains(id));
        let mut out = Vec::new();
        for e in body.docs.into_iter().filter(|e| wanted(&e.id)) {
            out.push(read_doc(&self.conn, e)?);
        }
        if let Some(id) = only.and_then(|ids| ids.iter().find(|id| !out.iter().any(|d| d.id == **id))) {
            return Err(Error::NotFound(format!("document {id} in restore point {taken}")));
        }
        Ok(out)
    }

    /// Every blob a point needs.
    pub fn held_blobs(&self) -> Result<HashSet<String>> {
        let mut out = HashSet::new();
        for p in self.list()? {
            out.extend(read_body(&self.conn, p.taken)?.blobs);
        }
        Ok(out)
    }

    /// Delete the points [`to_prune`] picks as of `now`, with the pieces only they
    /// held. Returns how many points went.
    pub fn prune(&mut self, now: i64) -> Result<usize> {
        let taken: Vec<i64> = self.list()?.iter().map(|p| p.taken).collect();
        let old = to_prune(&taken, now);
        if old.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        for taken in &old {
            tx.execute("DELETE FROM points WHERE taken = ?1", [taken])?;
        }
        let kept: Vec<i64> = tx
            .prepare("SELECT taken FROM points")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut needed = HashSet::new();
        for taken in kept {
            needed.extend(read_body(&tx, taken)?.docs.into_iter().flat_map(|d| d.pieces));
        }
        let all: Vec<String> = tx
            .prepare("SELECT hash FROM pieces")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for hash in all.iter().filter(|h| !needed.contains(*h)) {
            tx.prepare_cached("DELETE FROM pieces WHERE hash = ?1")?.execute([hash])?;
        }
        tx.commit()?;
        Ok(old.len())
    }

    /// Take the documents in `leaving` out of every point, with the pieces only they
    /// needed, and say which of the files they used nothing needs now: not `live`, nor
    /// another document in a point. `live` is to be read once these points are this
    /// caller's alone: a point taken before it then holds nothing erased after.
    ///
    /// It reads every point, which takes seconds on a device with many documents. Points
    /// share most of them, so what's found of one is kept for the next.
    pub fn forget(&mut self, live: &Read, leaving: &Leaving) -> Result<Forgotten> {
        let db = live.connection();
        let ids = &leaving.ids;
        let list = self.list()?;
        let tx = self.conn.transaction()?;
        let mut seen = SeenBlobs::new();
        let mut pieces = HashSet::new();
        let mut used = leaving.blobs.clone();
        for p in &list {
            let json = read_json(&tx, p.taken)?;
            if !may_mention(&json, ids.keys()) {
                continue;
            }
            for e in parse_body(&json, p.taken)?.docs {
                let Some(everywhere) = ids.get(&e.id) else { continue };
                // One too damaged to read says nothing of its blobs, and goes all the same.
                for hash in entry_blobs(&tx, &e, &mut seen).iter().flatten() {
                    *used.entry(hash.clone()).or_default() |= everywhere;
                }
                pieces.extend(e.pieces);
            }
        }
        let mut loose = HashMap::new();
        for (hash, everywhere) in used {
            if !needed(db, &hash)? {
                loose.insert(hash, everywhere);
            }
        }
        let mut held = HashSet::new();
        // Documents, as they were last asked about: when they changed, and whether
        // that's how they are in `live`.
        let mut now: HashMap<String, (i64, bool)> = HashMap::new();
        for p in &list {
            let json = read_json(&tx, p.taken)?;
            if !may_mention(&json, ids.keys().chain(loose.keys()).chain(&pieces)) {
                continue;
            }
            let mut body = parse_body(&json, p.taken)?;
            drop(json);
            let before = (body.docs.len(), body.blobs.len());
            body.docs.retain(|e| !ids.contains_key(&e.id));
            // A point lists its blobs, not whose they are. Which of the loose ones its
            // other documents use, only those documents say.
            let listed: HashSet<&String> = body.blobs.iter().filter(|h| loose.contains_key(*h)).collect();
            let mut wanted = HashSet::new();
            if !listed.is_empty() {
                for e in &body.docs {
                    let same = match now.get(&e.id) {
                        Some(&(updated, same)) if updated == e.updated => same,
                        _ => {
                            let same = same_now(db, e)?;
                            now.insert(e.id.clone(), (e.updated, same));
                            same
                        }
                    };
                    // As it was in the point, it uses none of them: `live` would need them.
                    if same {
                        continue;
                    }
                    match entry_blobs(&tx, e, &mut seen) {
                        Some(blobs) => wanted.extend(blobs.iter().filter(|h| listed.contains(h)).cloned()),
                        // Unreadable: it may use any.
                        None => wanted.extend(listed.iter().map(|h| h.to_string())),
                    }
                }
            }
            body.blobs.retain(|h| !loose.contains_key(h) || wanted.contains(h));
            held.extend(wanted);
            for hash in body.docs.iter().flat_map(|e| &e.pieces) {
                pieces.remove(hash);
            }
            if (body.docs.len(), body.blobs.len()) != before {
                tx.execute(
                    "UPDATE points SET docs = ?2, body = ?3 WHERE taken = ?1",
                    params![p.taken, body.docs.len() as i64, pack_body(&body)?],
                )?;
            }
        }
        let mut bytes = 0;
        for hash in pieces {
            let size: Option<i64> = tx
                .prepare_cached("DELETE FROM pieces WHERE hash = ?1 RETURNING length(data)")?
                .query_row([hash], |r| r.get(0))
                .optional()?;
            bytes += size.unwrap_or(0) as u64;
        }
        tx.commit()?;
        loose.retain(|hash, _| !held.contains(hash));
        Ok(Forgotten { blobs: loose, bytes })
    }

    /// Bytes the points take on disk.
    pub fn bytes(&self) -> Result<u64> {
        crate::file_bytes(&self.conn)
    }

    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// Whether the document in entry `e` is live in `db` and hasn't changed since.
fn same_now(db: &Connection, e: &Entry) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT 1 FROM documents WHERE id = ?1 AND updated = ?2 AND deleted IS NULL")?
        .exists(params![e.id, e.updated])?)
}

/// The blobs the document in entry `e` refers to, or none if it can't be read.
fn entry_blobs<'a>(conn: &Connection, e: &Entry, seen: &'a mut SeenBlobs) -> &'a Option<HashSet<String>> {
    seen.entry(e.pieces.clone()).or_insert_with(|| {
        let doc = read_doc(conn, e.clone()).and_then(|parts| assemble(&parts)).ok()?;
        let found = refs::find(&serde_json::Value::Object(loro_json::read(&doc))).ok()?;
        let hash = |r| if let refs::Ref::Blob { hash, .. } = r { Some(hash) } else { None };
        Some(found.into_iter().filter_map(hash).collect())
    })
}

/// The document in entry `e`, each piece checked against its hash.
fn read_doc(conn: &Connection, e: Entry) -> Result<DocParts> {
    let mut pieces = e.pieces.iter().map(|hash| read_piece(conn, hash));
    let snapshot =
        pieces.next().unwrap_or_else(|| invalid(format!("the restore point has nothing for {}", e.id)))?;
    Ok(DocParts {
        changes: pieces.collect::<Result<_>>()?,
        snapshot,
        id: e.id,
        doc_type: e.doc_type,
        created: e.created,
        updated: e.updated,
        creator: e.creator,
    })
}

fn read_piece(conn: &Connection, hash: &str) -> Result<Vec<u8>> {
    let data: Option<Vec<u8>> = conn
        .prepare_cached("SELECT data FROM pieces WHERE hash = ?1")?
        .query_row([hash], |r| r.get(0))
        .optional()?;
    let piece = data.and_then(|d| lz4_flex::decompress_size_prepended(&d).ok());
    match piece {
        Some(p) if sha256::hex(&p) == hash => Ok(p),
        _ => invalid(format!("restore point data {hash} is missing or damaged")),
    }
}

/// `body` as it's stored.
fn pack_body(body: &Body) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(body).map_err(|e| Error::Invalid(e.to_string()))?;
    Ok(lz4_flex::compress_prepend_size(&json))
}

fn read_body(conn: &Connection, taken: i64) -> Result<Body> {
    parse_body(&read_json(conn, taken)?, taken)
}

/// Point `taken`'s [`Body`], still as JSON.
fn read_json(conn: &Connection, taken: i64) -> Result<String> {
    let body: Vec<u8> = conn
        .query_row("SELECT body FROM points WHERE taken = ?1", [taken], |r| r.get(0))
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("restore point {taken}")))?;
    let json = lz4_flex::decompress_size_prepended(&body).ok().and_then(|json| String::from_utf8(json).ok());
    json.ok_or_else(|| damaged(taken))
}

fn parse_body(json: &str, taken: i64) -> Result<Body> {
    serde_json::from_str(json).map_err(|_| damaged(taken))
}

fn damaged(taken: i64) -> Error {
    Error::Invalid(format!("restore point {taken} is damaged"))
}

/// Whether the body `json` may have any of `names` (ids and hashes, which JSON has as they
/// are). Looking for a few is far quicker than parsing it; for many it isn't tried.
fn may_mention<'a>(json: &str, names: impl Iterator<Item = &'a String>) -> bool {
    const FEW: usize = 16;
    names.enumerate().any(|(i, name)| i >= FEW || json.contains(name.as_str()))
}

/// Which of the points taken at `list` (newest first) to delete as of `now`: past [`KEEP_ALL`], all but
/// the last of each day; past [`KEEP_DAILY`], all but the last of each week; past
/// [`KEEP_WEEKLY`], all. The newest always stays.
pub fn to_prune(list: &[i64], now: i64) -> Vec<i64> {
    let mut seen = HashSet::new();
    let mut old = Vec::new();
    for (i, &taken) in list.iter().enumerate() {
        let age = now - taken;
        // Weeks are negative, so the two never collide.
        let keep = i == 0
            || age < KEEP_ALL
            || (age < KEEP_DAILY && seen.insert(taken.div_euclid(DAY_MS)))
            || (KEEP_DAILY..KEEP_WEEKLY).contains(&age) && seen.insert(-1 - taken.div_euclid(7 * DAY_MS));
        if !keep {
            old.push(taken);
        }
    }
    old
}

/// Whether a document is a setting that belongs to one device's hardware
/// ([`protocol::backup::of_one_device`]).
fn of_one_device(doc_type: &str, data: &Map<String, Value>) -> bool {
    doc_type == "Setting"
        && data.get("key").and_then(Value::as_str).is_some_and(protocol::backup::of_one_device)
}

/// What [`Store::go_back`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WentBack {
    /// The change set that did it, which [`Store::undo`] takes; none if there was
    /// nothing to do.
    pub change_set: Option<i64>,
    /// Documents whose data was put back as it was.
    pub changed: u64,
    /// Deleted documents brought back.
    pub brought_back: u64,
    /// Documents it didn't hold, deleted: only when asked to.
    pub deleted: u64,
    /// Documents that were as they had been.
    pub same: u64,
}

impl Store {
    /// Put `docs`, from a restore point, back as they were then, as one change set by
    /// `origin`. Documents made since aren't touched, unless `replace` says to delete
    /// those that aren't in `docs`, except of the types it lists. That's for another
    /// device's documents, so the settings that belong to one device's hardware stay as
    /// they are here, whatever `docs` has. All of it happens, or none.
    ///
    /// Their data is written back as a new edit, rather than their old Loro state put
    /// in place of the new: other devices may have the edits made since, and those
    /// stay in the history, so this can be undone.
    pub fn go_back(
        &mut self,
        docs: &[DocParts],
        replace: Option<&[String]>,
        origin: &str,
    ) -> Result<WentBack> {
        let peer = self.peer;
        let tx = write_tx(&mut self.conn)?;
        let now = now_ms();
        let mut out = WentBack::default();
        let set = change_set(&tx, now, origin, None)?;
        if let Some(except) = replace {
            let kept: HashSet<&str> = docs.iter().map(|d| d.id.as_str()).collect();
            let types = serde_json::to_string(except).expect("strings serialize");
            let live: Vec<(i64, String, String)> = tx
                .prepare(
                    "SELECT doc, id, type FROM documents
                     WHERE deleted IS NULL AND type NOT IN (SELECT value FROM json_each(?1))",
                )?
                .query_map([&types], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (row, _, doc_type) in live.iter().filter(|(_, id, _)| !kept.contains(id.as_str())) {
                let doc = load(&tx, *row, peer)?;
                if of_one_device(doc_type, &loro_json::read(&doc)) {
                    continue;
                }
                sync::mark_deleted(&tx, *row, doc_type, &doc, true, set)?;
                delete_row(&tx, *row, set, now, &doc.oplog_frontiers())?;
                out.deleted += 1;
            }
        }
        for parts in docs {
            let found: Option<(i64, String, bool)> = tx
                .query_row(
                    "SELECT doc, type, deleted IS NOT NULL FROM documents WHERE id = ?1",
                    [&parts.id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let was = loro_json::read(&assemble(parts)?);
            if replace.is_some() && of_one_device(&parts.doc_type, &was) {
                continue;
            }
            let unsent = protocol::mail::is_unsent(&parts.doc_type, &was);
            // Erased since: its old state is all there is.
            let Some((row, doc_type, deleted)) = found else {
                if unsent {
                    insert_doc(&tx, &hold_unsent(parts, peer)?, set)?;
                } else {
                    insert_doc(&tx, parts, set)?;
                }
                out.brought_back += 1;
                continue;
            };
            if doc_type != parts.doc_type {
                return invalid(format!(
                    "document {} was a {}, and is a {doc_type}",
                    parts.id, parts.doc_type
                ));
            }
            // Sent or discarded since, or still waiting: never back to being sent.
            if unsent {
                out.same += 1;
                continue;
            }
            let doc = load(&tx, row, peer)?;
            let before = Before::of(&doc);
            if loro_json::read(&doc) != was {
                let texts = schemas::text_fields(&doc_type);
                loro_json::make_patched_text(&doc, &was, texts)?;
                loro_json::replace(&loro_json::data(&doc), &was, texts, schemas::whole_fields(&doc_type))?;
                doc.commit();
                if loro_json::read(&doc) != was {
                    return invalid(format!("document {} couldn't be put back as it was", parts.id));
                }
            }
            let edited = doc.oplog_vv() != before.vv;
            if deleted && sync::is_erased(&doc) {
                continue;
            }
            match (deleted, edited) {
                (false, false) => out.same += 1,
                (false, true) => {
                    log_change(&tx, row, &doc_type, &doc, &before, set, now)?;
                    out.changed += 1;
                }
                (true, _) => {
                    if edited {
                        log_state(&tx, row, &doc, &before.vv, set)?;
                    }
                    sync::mark_deleted(&tx, row, &doc_type, &doc, false, set)?;
                    restore_row(&tx, row, &doc_type, &doc, set, now)?;
                    out.brought_back += 1;
                }
            }
        }
        // Nothing done: dropping the transaction forgets the empty change set.
        if out.changed + out.brought_back + out.deleted > 0 {
            tx.commit()?;
            out.change_set = Some(set);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Reader;
    use serde_json::json;
    use std::path::PathBuf;

    const HOUR: i64 = DAY_MS / 24;
    /// Noon, in late 2026.
    const NOW: i64 = 20_800 * DAY_MS + 12 * HOUR;

    struct Setup {
        dir: PathBuf,
        store: Store,
        points: Points,
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn setup(name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!("db-points-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("moxon.db")).unwrap();
        let points = Points::open(&dir.join("points")).unwrap();
        Setup { dir, store, points }
    }

    impl Setup {
        fn take(&mut self, now: i64) -> Option<PointInfo> {
            let mut reader = Reader::open(&self.dir.join("moxon.db")).unwrap();
            reader.read(|live| self.points.take(live, &["Letter".into()], now)).unwrap()
        }

        fn back(&mut self, taken: i64) -> WentBack {
            let docs = self.points.read(taken, None).unwrap();
            self.store.go_back(&docs, None, "t").unwrap()
        }
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn going_back_undoes_edits_and_deletes_and_can_itself_be_undone() {
        let mut s = setup("back");
        let nested = json!({"title": "a", "at": {"x": 1, "y": null}, "list": [1, {"z": 2}]});
        let edited = s.store.create("Note", &obj(nested.clone()), "t").unwrap().id;
        let gone = s.store.create("Note", &obj(json!({"title": "b"})), "t").unwrap().id;
        let erased = s.store.create("Note", &obj(json!({"title": "c"})), "t").unwrap().id;
        let same = s.store.create("Note", &obj(json!({"title": "d"})), "t").unwrap().id;
        let letter = s.store.create("Letter", &obj(json!({"subject": "old"})), "t").unwrap().id;
        let taken = s.take(NOW).unwrap();
        assert_eq!(taken.docs, 4, "letters are left out");

        let change = json!({"title": "changed", "at": {"x": null, "w": 5}, "list": null, "new": true});
        s.store.update(&edited, &obj(change), "t").unwrap();
        let after = s.store.get(&edited).unwrap().data;
        s.store.update(&gone, &obj(json!({"title": "changed, then deleted"})), "t").unwrap();
        s.store.delete(&gone, "t").unwrap();
        s.store.delete(&erased, "t").unwrap();
        s.store.update(&letter, &obj(json!({"subject": "new"})), "t").unwrap();
        let made_since = s.store.create("Note", &obj(json!({"title": "new"})), "t").unwrap().id;
        s.store
            .conn
            .execute("UPDATE documents SET deleted = ?1 WHERE id = ?2", params![NOW, erased])
            .unwrap();
        assert_eq!(s.store.purge_deleted(&["Note"], NOW + 1, 0, 10).unwrap().docs, 1);

        let done = s.back(taken.taken);
        assert_eq!((done.changed, done.brought_back, done.same), (1, 2, 1));
        assert_eq!(Value::Object(s.store.get(&edited).unwrap().data), nested);
        assert_eq!(s.store.get(&gone).unwrap().data["title"], "b");
        assert_eq!(s.store.get(&erased).unwrap().data["title"], "c");
        assert_eq!(s.store.get(&letter).unwrap().data["subject"], "new");
        assert_eq!(s.store.get(&made_since).unwrap().data["title"], "new");
        assert_eq!(s.store.search("b", Some("Note"), 10, &[]).unwrap().len(), 1, "search has it again");
        // Again: nothing to do, and no change set for it.
        let again = s.back(taken.taken);
        assert_eq!(again, WentBack { same: 4, ..WentBack::default() });

        s.store.undo(done.change_set.unwrap(), "t").unwrap();
        assert_eq!(s.store.get(&edited).unwrap().data, after);
        assert!(s.store.get(&gone).is_err() && s.store.get(&same).is_ok());
    }

    #[test]
    fn one_document_goes_back_alone() {
        let mut s = setup("one");
        let a = s.store.create("Note", &obj(json!({"n": 1})), "t").unwrap().id;
        let b = s.store.create("Note", &obj(json!({"n": 1})), "t").unwrap().id;
        let taken = s.take(NOW).unwrap().taken;
        for id in [&a, &b] {
            s.store.update(id, &obj(json!({"n": 2})), "t").unwrap();
        }
        let docs = s.points.read(taken, Some(std::slice::from_ref(&a))).unwrap();
        assert_eq!(s.store.go_back(&docs, None, "t").unwrap().changed, 1);
        assert_eq!(
            (&s.store.get(&a).unwrap().data["n"], &s.store.get(&b).unwrap().data["n"]),
            (&json!(1), &json!(2))
        );
        let unknown = uuid::Uuid::now_v7().to_string();
        assert!(matches!(s.points.read(taken, Some(&[unknown])), Err(Error::NotFound(_))));
    }

    #[test]
    fn a_point_is_taken_only_when_something_it_holds_changed_and_shares_the_rest() {
        let mut s = setup("shared");
        let a = s.store.create("Note", &obj(json!({"n": 1})), "t").unwrap().id;
        s.store.create("Note", &obj(json!({"n": 5})), "t").unwrap();
        assert!(s.take(NOW).is_some());
        assert_eq!(s.take(NOW + HOUR), None, "nothing changed");
        s.store.create("Letter", &obj(json!({"subject": "hi"})), "t").unwrap();
        assert_eq!(s.take(NOW + HOUR), None, "only a letter came");
        let pieces = |s: &Setup| -> i64 {
            s.points.conn.query_row("SELECT count(*) FROM pieces", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(pieces(&s), 2);
        s.store.update(&a, &obj(json!({"n": 2})), "t").unwrap();
        // The clock went back: still after the one before.
        assert_eq!(s.take(NOW - HOUR).unwrap().taken, NOW + 1);
        assert_eq!(pieces(&s), 3, "one edit, one more piece");
        // A year on, the first goes, and only what the newest doesn't need with it.
        assert_eq!(s.points.prune(NOW + 2 * KEEP_WEEKLY).unwrap(), 1);
        assert_eq!((s.points.list().unwrap().len(), pieces(&s)), (1, 3));
    }

    #[test]
    fn a_file_a_point_needs_outlives_its_history() {
        let mut s = setup("blobs");
        let blobs = crate::Blobs::new(s.dir.join("blobs")).unwrap();
        let (hash, size) = blobs.write(&mut &b"a photo"[..], crate::blobs::MAX_BLOB_BYTES).unwrap();
        s.store.add_blob(&hash, size).unwrap();
        let photo = s.store.create("Photo", &obj(json!({"file": {"$blob": hash}})), "t").unwrap().id;
        let taken = s.take(NOW).unwrap().taken;
        // Erased, history and all, and long ago.
        s.store.delete(&photo, "t").unwrap();
        s.store.create("Photo", &obj(json!({})), "t").unwrap();
        assert_eq!(s.store.purge_deleted(&["Photo"], i64::MAX, 0, 10).unwrap().docs, 1);
        let later = now_ms() + 2 * KEEP_WEEKLY;
        let r = crate::Retention::default();
        let held = s.points.held_blobs().unwrap();
        assert_eq!(crate::compact_history(&mut s.store, &blobs, later, &r, &held).unwrap().blobs, 0);
        assert_eq!(s.back(taken).brought_back, 1);
        assert_eq!(std::fs::read(blobs.path(&hash).unwrap()).unwrap(), b"a photo");

        s.store.delete(&photo, "t").unwrap();
        s.store.create("Photo", &obj(json!({})), "t").unwrap();
        s.store.purge_deleted(&["Photo"], i64::MAX, 0, 10).unwrap();
        assert_eq!(
            crate::compact_history(&mut s.store, &blobs, later, &r, &HashSet::new()).unwrap().blobs,
            1,
            "with no point holding it, it goes"
        );
    }

    #[test]
    fn a_point_in_a_file_replaces_another_devices_documents() {
        let mut old = setup("file-old");
        let note = old.store.create("Note", &obj(json!({"n": 1})), "t").unwrap().id;
        let file = old.dir.join("backup.docs");
        let left_out = ["Letter".to_string()];
        let mut reader = Reader::open(&old.dir.join("moxon.db")).unwrap();
        reader.read(|live| Points::write_file(&file, live, &left_out, NOW)).unwrap();

        let mut new = setup("file-new");
        let own = new.store.create("Note", &obj(json!({"n": 2})), "t").unwrap().id;
        let letter = new.store.create("Letter", &obj(json!({})), "t").unwrap().id;
        let (points, info) = Points::open_file(&file).unwrap();
        assert_eq!((info.taken, info.docs), (NOW, 1));
        let docs = points.read(NOW, None).unwrap();
        let done = new.store.go_back(&docs, Some(&left_out), "t").unwrap();
        assert_eq!((done.brought_back, done.deleted), (1, 1));
        assert_eq!(new.store.get(&note).unwrap().data["n"], 1);
        assert!(new.store.get(&own).is_err(), "its own documents are replaced");
        assert!(new.store.get(&letter).is_ok(), "but not its mail");
        new.store.undo(done.change_set.unwrap(), "t").unwrap();
        assert!(new.store.get(&own).is_ok() && new.store.get(&note).is_err());
    }

    #[test]
    fn another_devices_backup_leaves_this_ones_hardware_settings() {
        fn set(s: &mut Setup, key: &str, value: i64) -> String {
            s.store.create("Setting", &obj(json!({"key": key, "value": value})), "t").unwrap().id
        }
        let values = |s: &Setup| -> Vec<(String, i64)> {
            let all = s.store.query(&crate::Query::all("Setting")).unwrap();
            let one = |d: &crate::Doc| {
                (d.data["key"].as_str().unwrap().to_owned(), d.data["value"].as_i64().unwrap())
            };
            let mut v: Vec<_> = all.iter().map(one).collect();
            v.sort();
            v
        };
        let mut pi = setup("settings-pi");
        let brightness = set(&mut pi, "display.brightness", 90);
        for (key, value) in [("display.gamma", 2), ("desktop.grain", 3), ("input.key_repeat_delay", 4)] {
            set(&mut pi, key, value);
        }
        let file = pi.dir.join("backup.docs");
        let mut reader = Reader::open(&pi.dir.join("moxon.db")).unwrap();
        reader.read(|live| Points::write_file(&file, live, &[], NOW)).unwrap();
        let docs = Points::open_file(&file).unwrap().0.read(NOW, None).unwrap();

        let mut laptop = setup("settings-laptop");
        for (key, value) in [
            ("display.brightness", 50),
            ("input.tap_to_click", 1),
            ("desktop.grain", 7),
            ("audio.leveling", 8),
        ] {
            set(&mut laptop, key, value);
        }
        let before = values(&laptop);
        let done = laptop.store.go_back(&docs, Some(&[]), "t").unwrap();
        let own = |k: &str, v: i64| (k.to_owned(), v);
        assert_eq!(
            values(&laptop),
            [
                own("desktop.grain", 3),
                own("display.brightness", 50),
                own("input.key_repeat_delay", 4),
                own("input.tap_to_click", 1),
            ],
            "its screen and touchpad as they were, no gamma from the other, and the rest replaced"
        );
        assert_eq!((done.brought_back, done.deleted), (2, 2));
        laptop.store.undo(done.change_set.unwrap(), "t").unwrap();
        assert_eq!(values(&laptop), before);

        // Its own backup brings them all back.
        pi.store.update(&brightness, &obj(json!({"value": 10})), "t").unwrap();
        pi.store.go_back(&docs, None, "t").unwrap();
        assert_eq!(pi.store.get(&brightness).unwrap().data["value"], 90);
    }

    #[test]
    fn unsent_mail_is_kept_but_never_sent_by_going_back() {
        let mut s = setup("unsent");
        let mail = |outbox: bool| {
            let mut m =
                obj(json!({"from": {"address": "me@example.com"}, "threadId": "outbox-1", "date": NOW}));
            m.insert("subject".into(), "Milk".into());
            if outbox {
                m.insert("outbox".into(), true.into());
            }
            m
        };
        let left_out: Vec<String> = protocol::mail::TYPES.map(String::from).to_vec();
        let unsent = s.store.create("Email", &mail(true), "t").unwrap().id;
        let synced = s.store.create("Email", &mail(false), "t").unwrap().id;
        let file = s.dir.join("backup.docs");
        let mut reader = Reader::open(&s.dir.join("moxon.db")).unwrap();
        reader.read(|live| Points::write_file(&file, live, &left_out, NOW)).unwrap();
        let left = reader.read(|live| live.for_each_doc(&left_out, |_| Ok(()))).unwrap();
        assert_eq!(left.docs, 1, "only Gmail's");
        let docs = Points::open_file(&file).unwrap().0.read(NOW, None).unwrap();
        assert_eq!(docs.iter().map(|d| &d.id).collect::<Vec<_>>(), [&unsent]);

        // Sent since: it isn't made unsent again.
        s.store.update(&unsent, &obj(json!({"outbox": null, "gmailId": "g1"})), "t").unwrap();
        assert_eq!(s.store.go_back(&docs, None, "t").unwrap().change_set, None);
        // Discarded since: it stays so.
        s.store.delete(&unsent, "t").unwrap();
        assert_eq!(s.store.go_back(&docs, None, "t").unwrap().change_set, None);
        assert!(s.store.get(&synced).is_ok());

        // On a new card, nobody knows: it comes back held, to be checked with Gmail.
        let mut new = setup("unsent-new");
        assert_eq!(new.store.go_back(&docs, Some(&left_out), "t").unwrap().brought_back, 1);
        let data = new.store.get(&unsent).unwrap().data;
        assert_eq!((&data["outbox"], &data["subject"]), (&json!(true), &json!("Milk")));
        assert_eq!(data["sendError"], protocol::mail::RESTORED);
        assert_eq!(data["sendStarted"], true);
    }

    #[test]
    fn damage_is_noticed() {
        let mut s = setup("damage");
        s.store.create("Note", &obj(json!({"n": 1})), "t").unwrap();
        let taken = s.take(NOW).unwrap().taken;
        let bad = lz4_flex::compress_prepend_size(b"something else");
        s.points.conn.execute("UPDATE pieces SET data = ?1", [bad]).unwrap();
        assert!(matches!(s.points.read(taken, None), Err(Error::Invalid(_))));
    }

    #[test]
    fn hourly_for_a_day_then_daily_then_weekly() {
        // One an hour for two years, as if none had ever gone.
        let list: Vec<i64> = (0..2 * 365 * 24).map(|h| NOW - h * HOUR).collect();
        let old: HashSet<i64> = to_prune(&list, NOW).into_iter().collect();
        let kept: Vec<i64> = list.iter().filter(|t| !old.contains(t)).map(|t| NOW - t).collect();
        let between = |from: i64, to: i64| kept.iter().filter(|a| (from..to).contains(*a)).count();
        assert_eq!(between(0, KEEP_ALL), 24);
        assert_eq!(between(KEEP_ALL, KEEP_DAILY), 30, "29 whole days touch 30 dates");
        assert!(
            (47..=49).contains(&between(KEEP_DAILY, KEEP_WEEKLY)),
            "{}",
            between(KEEP_DAILY, KEEP_WEEKLY)
        );
        assert_eq!(between(KEEP_WEEKLY, i64::MAX), 0);
        // Pruning again as time goes on keeps the same days and weeks.
        let left: Vec<i64> = list.into_iter().filter(|t| !old.contains(t)).collect();
        assert_eq!(to_prune(&left, NOW), Vec::<i64>::new());
        // The newest stays, however old.
        assert_eq!(to_prune(&[NOW - 3 * KEEP_WEEKLY], NOW), Vec::<i64>::new());
    }
}
