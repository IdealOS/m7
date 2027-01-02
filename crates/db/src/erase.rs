//! Erasing chosen documents for good, with the files only they used.
//!
//! A deleted document keeps its state and history so the delete can be undone, and
//! with them its blobs, for as long as it's in the database: deleting an album frees
//! nothing. [`erase`] is for when the user wants the space back, or the thing gone.
//! It takes documents by id, live or already deleted, and removes:
//!
//! - their rows: state, updates, every version (pinned ones too), links, search;
//! - their copies in this device's restore points (see `points`), so going back to
//!   one doesn't bring them back, and they don't hold files there;
//! - the blobs any version of them used that nothing else needs: no document, no
//!   kept version of one, no cache entry, and no document left in a restore point.
//!   The files don't wait the day unused blobs are otherwise given.
//!
//! The rows go at once, and the rest in two more steps, since every restore point has
//! to be read: seconds on a Pi, in which the database mustn't be held. [`erase`] notes
//! what's still to go in the transaction that removes the rows ([`LEAVING`]), so a crash
//! can't lose it. [`Points::forget`] takes it out of the points, on any thread, and
//! [`finish`] deletes the files. Until then [`Store::leaving`] says what not to bring back.
//!
//! It can't be undone. Backups already on a drive keep what they hold, and a server's
//! copy of files erased from every device goes 30 days later (see `erased_blobs`).
//! SQLite reuses the pages freed in the database rather than shrinking the file (see
//! [`Store::vacuum`]).
//!
//! **Types this device syncs** are erased from every device, or not at all. Other
//! devices hear of it from the document's own state (see `sync`), so that stays, marked
//! erased, without its files: each device lets go of them as it hears ([`let_go`]), and
//! nothing brings the document back. A caller has to say it means that
//! ([`Erase::everywhere`]).
//!
//! The newest row of `documents` can't go, since SQLite would give its number to the
//! next document made. When it's one of those erased, an empty row takes its place,
//! under an id of its own that nothing refers to; the next erase clears it away.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::reclaim::doc_bytes;
use crate::{
    Blobs, Error, Kind, Result, Store, change_set, delete_row, find, invalid, load, now_ms, record_version,
    refs, sync, write_tx,
};

/// The creator of the empty row left where the newest document was: not a name an
/// app or service can have.
const EMPTY_ROW: &str = "$erased";

/// The files of documents erased from every device, and when (ms since the epoch), for
/// offsite backup to have the server's copies removed ([`crate::export::Read::erased_blobs`]).
pub(crate) const ERASED: &str =
    "CREATE TABLE IF NOT EXISTS erased_blobs (hash TEXT PRIMARY KEY, at INTEGER NOT NULL) STRICT;";

/// What erased documents have still to leave: the restore points (`id`), and the disk
/// (`hash`, a file nothing in the database needed). `everywhere` if they were erased from
/// every device.
pub(crate) const LEAVING: &str = "CREATE TABLE IF NOT EXISTS leaving (
    n INTEGER PRIMARY KEY, id TEXT, hash TEXT, everywhere INTEGER NOT NULL) STRICT;";

/// What's noted as still to go ([`Store::leaving`]), each with whether it was erased from
/// every device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Leaving {
    pub ids: HashMap<String, bool>,
    pub blobs: HashMap<String, bool>,
    /// The last note read: any after it are for the next time.
    upto: i64,
}

impl Leaving {
    pub(crate) fn read(conn: &Connection) -> Result<Leaving> {
        let mut out = Leaving::default();
        let mut stmt = conn.prepare_cached("SELECT n, id, hash, everywhere FROM leaving ORDER BY n")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            out.upto = r.get(0)?;
            let everywhere: bool = r.get(3)?;
            for (of, name) in [(&mut out.ids, r.get(1)?), (&mut out.blobs, r.get(2)?)] {
                if let Some(name) = name {
                    *of.entry(name).or_default() |= everywhere;
                }
            }
        }
        Ok(out)
    }

    pub fn is_empty(&self) -> bool {
        self.upto == 0
    }
}

/// What [`Points::forget`](crate::Points::forget) found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Forgotten {
    /// The files to delete: nothing needs them, in the database or a restore point.
    pub blobs: HashMap<String, bool>,
    /// Bytes the documents took in restore points.
    pub bytes: u64,
}

/// What [`erase`] removed, or would.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Erased {
    /// Documents erased.
    pub docs: u64,
    /// Of those, the ones of types this device syncs: erased from the other devices too.
    pub synced: u64,
    /// What they took in the database, in bytes: free for other documents.
    pub bytes: u64,
    /// Blob files nothing else in the database needs, and their bytes: free on the disk
    /// once [`finish`] has run, unless another document in a restore point needs one.
    pub blobs: u64,
    pub blob_bytes: u64,
}

/// How to [`erase`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Erase<'a> {
    /// Change nothing: say what it would free.
    pub dry_run: bool,
    /// Erase those of types that sync from every device, as a change by this app or
    /// service. Without it they're refused.
    pub everywhere: Option<&'a str>,
}

/// Erase the documents `ids` for good from `store`: all of them, or none if one can't
/// be. With [`Erase::dry_run`] nothing changes, and the result is what erasing them now
/// would free. Their copies in restore points and their files go after
/// ([`Points::forget`](crate::Points::forget), [`finish`]).
///
/// A PDF's pages are documents too, which go only if they're among `ids`
/// ([`Store::with_pages`]).
pub fn erase(store: &mut Store, ids: &[String], how: Erase) -> Result<Erased> {
    let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let tx = write_tx(&mut store.conn)?;
    let synced = sync::read_types(&tx)?;
    let mut rows = Vec::with_capacity(ids.len());
    for id in &ids {
        let (row, doc_type, live): (i64, String, bool) = tx
            .prepare_cached("SELECT doc, type, deleted IS NULL FROM documents WHERE id = ?1")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?
            .ok_or_else(|| Error::NotFound(id.to_string()))?;
        let syncs = synced.contains(&doc_type);
        if syncs && how.everywhere.is_none() {
            return invalid(format!(
                "{doc_type} documents sync with other devices, so they can only be deleted, which keeps their files"
            ));
        }
        rows.push((row, live, syncs));
    }
    let mut out = Erased { docs: rows.len() as u64, ..Erased::default() };
    let mut used = uncache(&tx, &ids)?;
    let mut set = None;
    for (row, live, syncs) in rows {
        if let Some(by) = how.everywhere.filter(|_| syncs) {
            let now = now_ms();
            let set = match set {
                Some(s) => s,
                None => *set.insert(change_set(&tx, now, by, None)?),
            };
            out.synced += 1;
            used.extend(erase_everywhere(&tx, store.peer, row, live, set, now)?);
            continue;
        }
        used.extend(
            tx.prepare_cached(
                "SELECT hash FROM version_blobs WHERE doc = ?1 UNION SELECT hash FROM blob_refs WHERE doc = ?1",
            )?
            .query_map([row], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        out.bytes += doc_bytes(&tx, row)?;
        remove(&tx, row, live)?;
    }
    tx.execute(
        "DELETE FROM documents WHERE creator = ?1 AND doc < (SELECT max(doc) FROM documents)",
        [EMPTY_ROW],
    )?;

    note_leaving(tx, &ids, used, how, out)
}

/// Remove document `row`, leaving an empty row if it's the newest.
pub(crate) fn remove(tx: &Transaction, row: i64, live: bool) -> Result<()> {
    if live {
        tx.prepare_cached("DELETE FROM fts WHERE rowid = ?1")?.execute([row])?;
        find::delete(tx, row)?;
    }
    let newest: i64 = tx.prepare_cached("SELECT max(doc) FROM documents")?.query_row([], |r| r.get(0))?;
    erase_row(tx, row)?;
    if row == newest {
        tx.execute(
            "INSERT INTO documents (doc, id, type, created, updated, deleted, creator)
             VALUES (?1, ?2, 'Erased', ?3, ?3, ?3, ?4)",
            params![row, uuid::Uuid::now_v7().to_string(), now_ms(), EMPTY_ROW],
        )?;
    }
    Ok(())
}

/// Mark document `row`, of a type that syncs, erased, deleting it first if it's live.
/// Returns the blobs it used. Its rows stay, for other devices to hear of it from.
fn erase_everywhere(
    tx: &Transaction,
    peer: u64,
    row: i64,
    live: bool,
    set: i64,
    now: i64,
) -> Result<Vec<String>> {
    let doc = load(tx, row, peer)?;
    let before = doc.oplog_frontiers();
    sync::mark_erased(tx, row, &doc, set)?;
    let after = doc.oplog_frontiers();
    if live {
        delete_row(tx, row, set, now, &after)?;
    } else {
        // A version, which is how `sync_outgoing` finds it.
        record_version(tx, row, set, Kind::Update, &before, &after)?;
    }
    sync::let_go(tx, row)
}

/// Let go of the files of documents other devices erased, which [`Store::sync_import`]
/// heard of: noted as leaving, as with [`erase`]. Does nothing if there are none.
pub fn let_go(store: &mut Store) -> Result<Erased> {
    let gone = std::mem::take(&mut store.erased);
    if gone.ids.is_empty() {
        return Ok(Erased::default());
    }
    let ids: HashSet<&str> = gone.ids.iter().map(String::as_str).collect();
    let tx = write_tx(&mut store.conn)?;
    let mut used = uncache(&tx, &ids)?;
    used.extend(gone.blobs);
    let n = ids.len() as u64;
    let how = Erase { dry_run: false, everywhere: Some("sync") };
    note_leaving(tx, &ids, used, how, Erased { docs: n, synced: n, ..Erased::default() })
}

/// The end of erasing documents `ids` in `tx`: note that they're to leave restore points,
/// and which of the blobs they `used` nothing in the database needs any more.
fn note_leaving(
    tx: Transaction,
    ids: &HashSet<&str>,
    used: HashSet<String>,
    how: Erase,
    mut out: Erased,
) -> Result<Erased> {
    let everywhere = how.everywhere.is_some();
    for hash in &used {
        if needed(&tx, hash)? {
            continue;
        }
        let size: Option<i64> = tx
            .prepare_cached("SELECT size FROM blobs WHERE hash = ?1")?
            .query_row([hash], |r| r.get(0))
            .optional()?;
        if let Some(size) = size {
            out.blobs += 1;
            out.blob_bytes += size as u64;
        }
        tx.prepare_cached("INSERT INTO leaving (hash, everywhere) VALUES (?1, ?2)")?
            .execute(params![hash, everywhere])?;
    }
    if how.dry_run {
        return Ok(out); // the transaction is rolled back
    }
    for id in ids {
        tx.prepare_cached("INSERT INTO leaving (id, everywhere) VALUES (?1, ?2)")?
            .execute(params![id, everywhere])?;
    }
    tx.commit()?;
    Ok(out)
}

/// The end of erasing what's in `leaving`, once restore points forgot it: delete the files
/// in `forgotten` that nothing needs still, and the notes. Returns how many went, and
/// their bytes. Without restore points, `forgotten` is `leaving`'s own blobs.
pub fn finish(
    store: &mut Store,
    blobs: &Blobs,
    leaving: &Leaving,
    forgotten: Option<&Forgotten>,
) -> Result<(u64, u64)> {
    let tx = write_tx(&mut store.conn)?;
    let mut gone = Vec::new();
    for (hash, everywhere) in forgotten.map_or(&leaving.blobs, |f| &f.blobs) {
        // Stored again meanwhile, by someone about to use it ([`Store::add_blob`]).
        let again = leaving.blobs.contains_key(hash)
            && !tx.prepare_cached("SELECT 1 FROM leaving WHERE hash = ?1")?.exists([hash])?;
        if again || needed(&tx, hash)? {
            continue;
        }
        if *everywhere {
            tx.prepare_cached("INSERT OR REPLACE INTO erased_blobs (hash, at) VALUES (?1, ?2)")?
                .execute(params![hash, now_ms()])?;
        }
        let size: Option<i64> = tx
            .prepare_cached("DELETE FROM blobs WHERE hash = ?1 RETURNING size")?
            .query_row([hash], |r| r.get(0))
            .optional()?;
        if let Some(size) = size {
            gone.push((hash, size as u64));
        }
    }
    tx.execute("DELETE FROM leaving WHERE n <= ?1", [leaving.upto])?;
    tx.commit()?;
    let mut done = (0, 0);
    for (hash, size) in gone {
        // A file that won't go is one the database no longer knows, which the daily
        // compaction tries again.
        if blobs.remove(hash).is_ok() {
            done = (done.0 + 1, done.1 + size);
        }
    }
    Ok(done)
}

/// Remove everything about document `row` but its search rows, which only a live one
/// has. Its versions take their blob records with them.
pub(crate) fn erase_row(tx: &Transaction, row: i64) -> Result<()> {
    refs::clear(tx, row)?;
    for table in ["doc_json", "bodies", "doc_versions", "changes", "doc_state", "sync_sent", "documents"] {
        tx.prepare_cached(&format!("DELETE FROM {table} WHERE doc = ?1"))?.execute([row])?;
    }
    Ok(())
}

/// Whether any document, kept version or cache entry needs blob `hash`.
pub(crate) fn needed(conn: &Connection, hash: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 WHERE EXISTS (SELECT 1 FROM blob_refs WHERE hash = ?1)
                OR EXISTS (SELECT 1 FROM version_blobs WHERE hash = ?1)
                OR EXISTS (SELECT 1 FROM cache WHERE hash = ?1)",
        )?
        .exists([hash])?)
}

/// Let go of what's cached only for documents `ids`, returning every blob that was
/// cached for them.
fn uncache(tx: &Transaction, ids: &HashSet<&str>) -> Result<HashSet<String>> {
    let ids = serde_json::to_string(ids).expect("strings serialize");
    let hashes: HashSet<String> = tx
        .prepare("DELETE FROM cache_refs WHERE doc IN (SELECT value FROM json_each(?1)) RETURNING hash")?
        .query_map([ids], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for hash in &hashes {
        tx.prepare_cached(
            "DELETE FROM cache WHERE hash = ?1 AND NOT EXISTS (SELECT 1 FROM cache_refs WHERE hash = ?1)",
        )?
        .execute([hash])?;
    }
    Ok(hashes)
}

/// The blobs documents refer to, by the pieces they're made of: restore points share
/// most documents, so each is read once.
pub(crate) type SeenBlobs = HashMap<Vec<String>, Option<HashSet<String>>>;

impl Store {
    /// What erased documents have still to leave.
    pub fn leaving(&self) -> Result<Leaving> {
        Leaving::read(&self.conn)
    }

    /// Document `id`'s type, and whether it's live (rather than deleted).
    pub fn type_of_any(&self, id: &str) -> Result<(String, bool)> {
        self.conn
            .query_row("SELECT type, deleted IS NULL FROM documents WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or_else(|| Error::NotFound(id.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Reader;
    use serde_json::{Map, Value, json};
    use std::path::PathBuf;

    const NOW: i64 = 1_797_000_000_000;

    use crate::Points;

    struct Setup {
        dir: PathBuf,
        store: Store,
        points: Points,
        blobs: Blobs,
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn setup(name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!("db-erase-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Setup {
            store: Store::open(&dir.join("moxon.db")).unwrap(),
            points: Points::open(&dir.join("points")).unwrap(),
            blobs: Blobs::new(dir.join("blobs")).unwrap(),
            dir,
        }
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    impl Setup {
        fn blob(&mut self, text: &str) -> String {
            let (hash, size) = self.blobs.write(&mut text.as_bytes(), 1000).unwrap();
            self.store.add_blob(&hash, size).unwrap();
            hash
        }

        fn song(&mut self, audio: &str, cover: &str) -> String {
            let data = json!({"title": "A song", "audio": {"$blob": audio}, "artwork": {"$blob": cover}});
            self.store.create("Track", &obj(data), "t").unwrap().id
        }

        fn take(&mut self, now: i64) -> i64 {
            let mut reader = Reader::open(&self.dir.join("moxon.db")).unwrap();
            reader.read(|live| self.points.take(live, &[], now)).unwrap().unwrap().taken
        }

        fn erase(&mut self, ids: &[&String]) -> Result<Erased> {
            let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
            self.erase_as(&ids, Erase::default())
        }

        /// Erase, and everything that comes after it. The files are those that went.
        fn erase_as(&mut self, ids: &[String], how: Erase) -> Result<Erased> {
            let mut done = erase(&mut self.store, ids, how)?;
            (done.blobs, done.blob_bytes) = self.finish();
            Ok(done)
        }

        fn let_go(&mut self) {
            let_go(&mut self.store).unwrap();
            self.finish();
        }

        fn finish(&mut self) -> (u64, u64) {
            let mut reader = Reader::open(&self.dir.join("moxon.db")).unwrap();
            let (leaving, forgotten) = reader
                .read(|live| {
                    let leaving = live.leaving()?;
                    let forgotten = self.points.forget(live, &leaving)?;
                    Ok((leaving, forgotten))
                })
                .unwrap();
            let done = finish(&mut self.store, &self.blobs, &leaving, Some(&forgotten)).unwrap();
            assert!(self.store.leaving().unwrap().is_empty());
            done
        }

        fn on_disk(&self, hash: &str) -> bool {
            self.blobs.path(hash).unwrap().exists()
        }

        /// No row of any table is about a document that isn't there.
        fn assert_no_leftovers(&self) {
            for (table, key) in [
                ("doc_state", "doc"),
                ("changes", "doc"),
                ("doc_versions", "doc"),
                ("version_blobs", "doc"),
                ("doc_json", "doc"),
                ("bodies", "doc"),
                ("links", "src"),
                ("blob_refs", "doc"),
                ("absent_refs", "doc"),
                ("fts", "rowid"),
                ("titles", "rowid"),
            ] {
                let sql = format!("SELECT 1 FROM {table} WHERE {key} NOT IN (SELECT doc FROM documents)");
                assert!(!self.store.conn.prepare(&sql).unwrap().exists([]).unwrap(), "{table}");
            }
        }
    }

    #[test]
    fn live_and_deleted_documents_go_with_their_files_but_shared_files_stay() {
        let mut s = setup("files");
        let (one, two, three) = (s.blob("song one"), s.blob("song two"), s.blob("song three"));
        let (cover, old_cover) = (s.blob("the cover"), s.blob("the old cover"));
        let live = s.song(&one, &old_cover);
        let deleted = s.song(&two, &cover);
        let kept = s.song(&three, &cover);
        // Only an earlier, pinned version uses the old cover.
        s.store.update(&live, &obj(json!({"artwork": {"$blob": cover}})), "t").unwrap();
        let first = s.store.history(&live).unwrap()[0].change_set;
        s.store.pin(&live, first, true).unwrap();
        let undo = s.store.delete(&deleted, "t").unwrap();

        let ids = [live.clone(), deleted.clone()];
        let would = erase(&mut s.store, &ids, Erase { dry_run: true, ..Erase::default() }).unwrap();
        assert!(s.store.get(&live).is_ok() && s.on_disk(&one), "a dry run changes nothing");

        let done = s.erase(&[&live, &deleted, &live]).unwrap();
        assert_eq!(done, would);
        assert_eq!((done.docs, done.blobs), (2, 3));
        assert_eq!(done.blob_bytes, ("song one".len() + "song two".len() + "the old cover".len()) as u64);
        assert!(done.bytes > 0);
        for hash in [&one, &two, &old_cover] {
            assert!(!s.on_disk(hash) && s.store.blob_info(hash).is_err());
        }
        assert!(s.on_disk(&three) && s.on_disk(&cover), "another song needs them");
        assert!(matches!(s.store.history(&live), Err(Error::NotFound(_))));
        assert!(s.store.undo(undo, "t").is_err(), "the delete can't be undone");
        assert!(s.store.verify(&kept).unwrap());
        assert_eq!(s.store.search("song", None, 10, &[]).unwrap().len(), 1);
        s.assert_no_leftovers();
    }

    #[test]
    fn it_is_all_or_nothing() {
        let mut s = setup("whole");
        let (audio, cover) = (s.blob("audio"), s.blob("cover"));
        let song = s.song(&audio, &cover);
        let unknown = uuid::Uuid::now_v7().to_string();
        assert!(matches!(s.erase(&[&song, &unknown]), Err(Error::NotFound(id)) if id == unknown));
        assert!(s.store.get(&song).is_ok() && s.on_disk(&audio));
    }

    #[test]
    fn types_that_sync_are_refused() {
        let mut s = setup("synced");
        let note = s.store.create("Note", &obj(json!({"n": 1})), "t").unwrap().id;
        let (audio, cover) = (s.blob("audio"), s.blob("cover"));
        let song = s.song(&audio, &cover);
        s.store.set_sync_types(&["Note"]).unwrap();
        assert!(matches!(s.erase(&[&song, &note]), Err(Error::Invalid(_))));
        assert!(s.store.get(&song).is_ok() && s.store.get(&note).is_ok());
        assert_eq!(s.erase(&[&song]).unwrap().docs, 1);
    }

    /// Hand what each has to the others, as through the sync server, and let go of files.
    fn exchange(all: &mut [&mut Setup]) {
        for from in 0..all.len() {
            let out = all[from].store.sync_outgoing(100).unwrap();
            for to in (0..all.len()).filter(|to| *to != from) {
                let to = &mut *all[to];
                for r in &out.records {
                    to.store.sync_import(r, "sync").unwrap();
                }
                to.let_go();
            }
            all[from].store.sync_sent(&out).unwrap();
        }
    }

    #[test]
    fn erasing_everywhere_frees_the_files_on_every_device_and_lasts() {
        let (mut a, mut b, mut c) = (setup("every-a"), setup("every-b"), setup("every-c"));
        let files = |s: &mut Setup| (s.blob("audio"), s.blob("cover"), s.blob("other"));
        let (audio, cover, other) = files(&mut a);
        for s in [&mut b, &mut c] {
            files(s);
        }
        for s in [&mut a, &mut b, &mut c] {
            s.store.set_sync_types(&["Track"]).unwrap();
        }
        let song = a.song(&audio, &cover);
        let kept = a.song(&other, &cover);
        exchange(&mut [&mut a, &mut b, &mut c]);
        b.take(NOW);

        // C is away: it deletes the song, and takes that back.
        let deleted = c.store.delete(&song, "t").unwrap();
        c.store.undo(deleted, "t").unwrap();
        let how = |dry_run| Erase { dry_run, everywhere: Some("t") };
        let ids = [song.clone()];
        let would = erase(&mut a.store, &ids, how(true)).unwrap();
        assert!(a.store.get(&song).is_ok() && a.on_disk(&audio), "a dry run changes nothing");
        let done = a.erase_as(&ids, how(false)).unwrap();
        assert_eq!(done, would);
        assert_eq!((done.docs, done.synced, done.blobs), (1, 1, 1));
        exchange(&mut [&mut a, &mut b]);
        exchange(&mut [&mut a, &mut b, &mut c]);
        // What A and B sent while C was away, which the server kept for it.
        let all = a.store.loro(&song).unwrap().export(loro::ExportMode::Snapshot).unwrap();
        let record = crate::Record {
            id: song.clone(),
            doc_type: "Track".into(),
            created: 1,
            updated: None,
            bytes: all,
        };
        c.store.sync_import(&record, "sync").unwrap();
        c.let_go();
        exchange(&mut [&mut a, &mut b, &mut c]);

        for (name, s) in [("a", &mut a), ("b", &mut b), ("c", &mut c)] {
            assert!(matches!(s.store.get(&song), Err(Error::NotFound(_))), "{name}");
            assert!(!s.on_disk(&audio) && s.store.blob_info(&audio).is_err(), "{name}");
            assert!(s.on_disk(&cover) && s.store.get(&kept).is_ok(), "{name}: another song needs it");
            // Nothing brings it back.
            let sets: Vec<i64> = s.store.history(&song).unwrap().iter().map(|v| v.change_set).collect();
            for set in sets {
                let _ = s.store.undo(set, "t");
                assert!(s.store.put_back(&song, set, "t").is_err(), "{name}");
            }
            assert!(s.store.get(&song).is_err(), "{name}");
            let all = protocol::db::DeletedParams { system: true, ..Default::default() };
            assert!(s.store.deleted(&all).unwrap().docs.is_empty(), "{name}: nor offers to");
            s.assert_no_leftovers();
        }
        assert_eq!(b.points.list().unwrap()[0].docs, 1, "B's restore point forgot it");

        // Each says so, for the server's copy, until it's added again.
        let erased = |s: &Setup| -> Vec<(String, bool)> {
            let read = Reader::open(&s.dir.join("moxon.db")).unwrap().read(|r| r.erased_blobs()).unwrap();
            read.into_iter().map(|(hash, _, unwanted)| (hash, unwanted)).collect()
        };
        for s in [&a, &b, &c] {
            assert_eq!(erased(s), [(audio.clone(), true)]);
        }
        a.blob("audio");
        assert_eq!(erased(&a), [(audio, false)]);
    }

    #[test]
    fn a_pdfs_words_leave_search_with_it_and_are_erased_with_it() {
        let mut s = setup("pages");
        let (file, other_file) = (s.blob("the pdf"), s.blob("the other pdf"));
        let pdf = s
            .store
            .create(
                "Document",
                &obj(json!({"title": "Lease", "type": "application/pdf", "blob": {"$blob": file}})),
                "t",
            )
            .unwrap()
            .id;
        let other = s
            .store
            .create(
                "Document",
                &obj(json!({"title": "Other", "type": "application/pdf", "blob": {"$blob": other_file}})),
                "t",
            )
            .unwrap()
            .id;
        let page = |s: &mut Setup, of: &str, n: i64| {
            let data = json!({"document": {"$link": of}, "page": n, "text": "the landlord agrees"});
            s.store.create("DocumentText", &obj(data), "t").unwrap().id
        };
        let kept = page(&mut s, &other, 1);
        let pages = [page(&mut s, &pdf, 1), page(&mut s, &pdf, 2)];
        let ocr = json!({"document": {"$link": pdf}, "status": "not-needed"});
        let ocr = s.store.create("DocumentOcr", &obj(ocr), "t").unwrap().id;
        let taken = s.take(NOW);
        let found = |s: &Setup| {
            let hits = s.store.search("landlord", None, 10, &[]).unwrap();
            let find = protocol::db::FindParams { text: "landlord".into(), ..Default::default() };
            assert_eq!(s.store.find(&find).unwrap().len(), hits.len());
            hits.len()
        };
        assert_eq!(found(&s), 3);

        let undo = s.store.delete(&pdf, "t").unwrap();
        assert_eq!(found(&s), 1, "only the other PDF's page");
        s.store.undo(undo, "t").unwrap();
        assert_eq!(found(&s), 3);

        s.store.delete(&pdf, "t").unwrap();
        let ids = s.store.with_pages(std::slice::from_ref(&pdf)).unwrap();
        assert_eq!(ids.len(), 4);
        s.erase_as(&ids, Erase::default()).unwrap();
        for id in pages.iter().chain([&ocr, &pdf]) {
            assert!(s.store.type_of_any(id).is_err());
        }
        assert!(s.store.get(&kept).is_ok() && !s.on_disk(&file));
        let docs = s.points.read(taken, None).unwrap();
        assert_eq!(docs.len(), 2, "nor in restore points: the other PDF and its page");
        s.assert_no_leftovers();
    }

    #[test]
    fn a_pdf_erased_on_another_device_takes_the_words_read_here() {
        let (mut a, mut b) = (setup("pages-a"), setup("pages-b"));
        for s in [&mut a, &mut b] {
            s.blob("the pdf");
            s.store.set_sync_types(&["Document"]).unwrap();
        }
        let file = a.blob("the pdf");
        let pdf = json!({"title": "Lease", "type": "application/pdf", "blob": {"$blob": file}});
        let pdf = a.store.create("Document", &obj(pdf), "t").unwrap().id;
        exchange(&mut [&mut a, &mut b]);
        let page = json!({"document": {"$link": pdf}, "page": 1, "text": "the landlord agrees"});
        let page = b.store.create("DocumentText", &obj(page), "modeld").unwrap().id;
        b.take(NOW);

        let how = Erase { dry_run: false, everywhere: Some("t") };
        a.erase_as(std::slice::from_ref(&pdf), how).unwrap();
        exchange(&mut [&mut a, &mut b]);
        assert!(b.store.type_of_any(&page).is_err() && !b.on_disk(&file));
        assert!(b.store.search("landlord", None, 10, &[]).unwrap().is_empty());
        assert_eq!(b.points.list().unwrap()[0].docs, 0, "nor in a restore point");
        b.assert_no_leftovers();
    }

    #[test]
    fn one_already_deleted_is_erased_everywhere_too() {
        let (mut a, mut b) = (setup("later-a"), setup("later-b"));
        let (audio, cover) = (a.blob("audio"), a.blob("cover"));
        b.blob("audio");
        b.blob("cover");
        for s in [&mut a, &mut b] {
            s.store.set_sync_types(&["Track"]).unwrap();
        }
        let song = a.song(&audio, &cover);
        exchange(&mut [&mut a, &mut b]);
        a.store.delete(&song, "t").unwrap();
        exchange(&mut [&mut a, &mut b]);
        assert!(a.on_disk(&audio) && b.on_disk(&audio), "a plain delete keeps the files");
        let how = Erase { dry_run: false, everywhere: Some("t") };
        let done = a.erase_as(&[song], how).unwrap();
        assert_eq!((done.synced, done.blobs), (1, 2));
        exchange(&mut [&mut a, &mut b]);
        assert!(!b.on_disk(&audio) && !b.on_disk(&cover));
    }

    #[test]
    fn an_erased_documents_row_is_never_reused() {
        let mut s = setup("rows");
        let row = |s: &Setup, id: &str| -> i64 {
            s.store.conn.query_row("SELECT doc FROM documents WHERE id = ?1", [id], |r| r.get(0)).unwrap()
        };
        let rows = |s: &Setup| -> i64 {
            s.store.conn.query_row("SELECT count(*) FROM documents", [], |r| r.get(0)).unwrap()
        };
        let a = s.store.create("Note", &obj(json!({"n": 1})), "t").unwrap().id;
        let b = s.store.create("Note", &obj(json!({"n": 2})), "t").unwrap().id;
        let last = row(&s, &b);
        s.erase(&[&a, &b]).unwrap();
        assert_eq!(rows(&s), 1, "an empty row keeps the last one's place");
        s.assert_no_leftovers();
        let c = s.store.create("Note", &obj(json!({"n": 3})), "t").unwrap().id;
        assert!(row(&s, &c) > last);
        let d = s.store.create("Note", &obj(json!({"n": 4})), "t").unwrap().id;
        s.erase(&[&c]).unwrap();
        assert_eq!(rows(&s), 1, "only the last note: the empty row went");
        assert!(s.store.get(&d).is_ok());
    }

    #[test]
    fn restore_points_forget_them_too() {
        let mut s = setup("points");
        let (one, two, cover) = (s.blob("song one"), s.blob("song two"), s.blob("cover"));
        let gone = s.song(&one, &cover);
        let kept = s.song(&two, &cover);
        let first = s.take(NOW);
        s.store.update(&gone, &obj(json!({"rating": 5})), "t").unwrap();
        let second = s.take(NOW + 1);
        s.store.delete(&gone, "t").unwrap();

        let pieces = |s: &Setup| -> i64 {
            s.points.connection().query_row("SELECT count(*) FROM pieces", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(pieces(&s), 3);
        let done = s.erase(&[&gone]).unwrap();
        assert_eq!((done.docs, done.blobs), (1, 1));
        assert!(!s.on_disk(&one) && s.on_disk(&two) && s.on_disk(&cover));
        assert_eq!(pieces(&s), 1, "only what the other song needs");
        let list = s.points.list().unwrap();
        assert_eq!(list.iter().map(|p| (p.taken, p.docs)).collect::<Vec<_>>(), [(second, 1), (first, 1)]);
        let mut held = [two.clone(), cover.clone()];
        held.sort();
        for taken in [first, second] {
            let mut in_point = s.points.blobs(taken).unwrap();
            in_point.sort();
            assert_eq!(in_point, held);
            let docs = s.points.read(taken, None).unwrap();
            assert_eq!(docs.iter().map(|d| &d.id).collect::<Vec<_>>(), [&kept]);
        }
        // Going back doesn't bring it back.
        let docs = s.points.read(first, None).unwrap();
        assert_eq!(s.store.go_back(&docs, None, "t").unwrap().brought_back, 0);
        assert!(s.store.get(&gone).is_err());
    }

    #[test]
    fn a_file_another_document_in_a_restore_point_uses_stays() {
        let mut s = setup("shared-point");
        let (one, two) = (s.blob("song one"), s.blob("song two"));
        let (cover, new_cover) = (s.blob("cover"), s.blob("new cover"));
        let gone = s.song(&one, &cover);
        let kept = s.song(&two, &cover);
        let taken = s.take(NOW);
        // The other song has another cover now, and its history was trimmed: only the
        // restore point still has it with the first.
        s.store.update(&kept, &obj(json!({"artwork": {"$blob": new_cover}})), "t").unwrap();
        s.store.trim(&protocol::db::Query::all("Track"), &[], 0, 10, "t").unwrap();
        assert_eq!(s.erase(&[&gone]).unwrap().blobs, 1);
        assert!(!s.on_disk(&one) && s.on_disk(&cover), "going back needs the cover");
        let docs = s.points.read(taken, None).unwrap();
        assert_eq!(s.store.go_back(&docs, None, "t").unwrap().changed, 1);
        assert_eq!(s.store.get(&kept).unwrap().data["artwork"]["$blob"], json!(cover));

        // Once that song goes as well, nothing holds it.
        assert_eq!(s.erase(&[&kept]).unwrap().blobs, 3);
        assert!(!s.on_disk(&cover) && !s.on_disk(&two) && !s.on_disk(&new_cover));
        assert!(s.points.held_blobs().unwrap().is_empty());
    }

    #[test]
    fn what_is_still_to_go_outlasts_a_crash() {
        let mut s = setup("crash");
        let (one, two, cover) = (s.blob("song one"), s.blob("song two"), s.blob("cover"));
        let gone = s.song(&one, &cover);
        s.song(&two, &cover);
        let taken = s.take(NOW);
        erase(&mut s.store, std::slice::from_ref(&gone), Erase::default()).unwrap();
        assert!(s.on_disk(&one) && s.points.read(taken, None).unwrap().len() == 2);

        s.store = Store::open(&s.dir.join("moxon.db")).unwrap();
        assert!(s.store.leaving().unwrap().ids.contains_key(&gone), "not to be brought back");
        assert_eq!(s.finish(), (1, 8));
        assert!(!s.on_disk(&one) && s.points.read(taken, None).unwrap().len() == 1);
    }

    #[test]
    fn a_file_stored_again_before_it_went_stays() {
        let mut s = setup("again");
        let (audio, cover) = (s.blob("audio"), s.blob("cover"));
        let song = s.song(&audio, &cover);
        s.take(NOW);
        let mut reader = Reader::open(&s.dir.join("moxon.db")).unwrap();
        erase(&mut s.store, &[song], Erase::default()).unwrap();
        let leaving = s.store.leaving().unwrap();
        let forgotten = reader.read(|live| s.points.forget(live, &leaving)).unwrap();
        assert_eq!(forgotten.blobs.len(), 2);

        // The same song is added again: first its file, then, later, the document.
        s.blob("audio");
        assert_eq!(finish(&mut s.store, &s.blobs, &leaving, Some(&forgotten)).unwrap().0, 1);
        assert!(s.on_disk(&audio) && !s.on_disk(&cover));
        let cover = s.blob("cover");
        s.song(&audio, &cover);
    }

    /// On the Pi an erase asked the database about every document in every point.
    #[test]
    fn many_points_cost_an_erase_nothing_and_what_follows_little() {
        const DOCS: u32 = 200;
        const POINTS: u32 = 20;
        let mut s = setup("many");
        let (audio, cover) = (s.blob("audio"), s.blob("cover"));
        let song = s.song(&audio, &cover);
        for n in 0..DOCS {
            s.store.create("Note", &obj(json!({"n": n})), "t").unwrap();
        }
        let busy = s.store.create("Note", &obj(json!({"n": 0})), "t").unwrap().id;
        for n in 0..POINTS {
            s.store.update(&busy, &obj(json!({"n": n + 1})), "t").unwrap();
            s.take(NOW + i64::from(n));
        }
        crate::spent::take();
        erase(&mut s.store, &[song], Erase::default()).unwrap();
        let spent = crate::spent::take().statements;
        assert!(spent < 60, "{spent} statements to erase one");
        assert_eq!(s.finish().0, 2);
        let spent = crate::spent::take().statements;
        assert!(spent < 2 * DOCS, "{spent} statements after it, for {DOCS} documents in {POINTS} points");
        assert!(s.points.list().unwrap().iter().all(|p| p.docs == u64::from(DOCS) + 1));
    }

    #[test]
    fn what_was_cached_only_for_them_goes() {
        let mut s = setup("cached");
        let (own, shared) = (s.blob("own picture"), s.blob("shared picture"));
        let a = s.store.create("Note", &obj(json!({"n": 1})), "t").unwrap().id;
        let b = s.store.create("Note", &obj(json!({"n": 2})), "t").unwrap().id;
        s.store.cache_blob(&own, &a, i64::MAX).unwrap();
        s.store.cache_blob(&shared, &a, i64::MAX).unwrap();
        s.store.cache_blob(&shared, &b, i64::MAX).unwrap();
        assert_eq!(s.erase(&[&a]).unwrap().blobs, 1);
        assert!(!s.on_disk(&own) && s.on_disk(&shared));
        assert_eq!(s.store.cache_docs(&shared).unwrap(), [b]);
    }

    #[test]
    fn live_queries_hear_of_it() {
        let mut s = setup("live");
        let a = s.store.create("Note", &obj(json!({"n": 1})), "t").unwrap().id;
        let b = s.store.create("Note", &obj(json!({"n": 2})), "t").unwrap().id;
        let mut watches = crate::Watches::new(&s.store).unwrap();
        let mut parts = Vec::new();
        let mut emit = |key, part: Result<String>| parts.push((key, part.unwrap()));
        watches.add(&s.store, 1, protocol::db::Query::all("Note"), &mut emit).unwrap();
        watches.add(&s.store, 2, protocol::db::Query::all("Letter"), &mut emit).unwrap();
        s.erase(&[&b]).unwrap();
        watches.erased(&s.store, std::slice::from_ref(&b), &mut emit);
        watches.erased(&s.store, &[a], &mut emit); // nothing changed
        assert_eq!(parts.len(), 3, "two first parts and one change");
        let (1, change) = &parts[2] else { panic!("{parts:?}") };
        let protocol::db::WatchEvent::Diff { removed, .. } = serde_json::from_str(change).unwrap() else {
            panic!("{change}")
        };
        assert_eq!(removed, [b]);
    }
}
