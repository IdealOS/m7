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
//!   The files go at once, without the day unused blobs are otherwise given.
//!
//! It can't be undone. Backups already on a drive or a server keep what they hold,
//! and SQLite reuses the pages freed in the database rather than shrinking the file
//! (see [`Store::vacuum`]).
//!
//! **Types this device syncs are refused.** Other devices hear of a delete from the
//! document's own state (see `sync`), which erasing would destroy: the document would
//! stay on them, and could come back from them. Delete those instead.
//!
//! The newest row of `documents` can't go, since SQLite would give its number to the
//! next document made. When it's one of those erased, an empty row takes its place,
//! under an id of its own that nothing refers to; the next erase clears it away.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::reclaim::doc_bytes;
use crate::{Blobs, Error, Points, Result, Store, find, invalid, now_ms, refs, sync, write_tx};

/// The creator of the empty row left where the newest document was: not a name an
/// app or service can have.
const EMPTY_ROW: &str = "$erased";

/// What [`erase`] removed, or would.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Erased {
    /// Documents erased.
    pub docs: u64,
    /// What they took in the database and in restore points, in bytes: free for
    /// other documents.
    pub bytes: u64,
    /// Blob files deleted, and their bytes: free on the disk.
    pub blobs: u64,
    pub blob_bytes: u64,
}

/// Erase the documents `ids` for good from `store`, `points` and `blobs`: all of
/// them, or none if one can't be. With `dry_run` nothing changes, and the result is
/// what erasing them now would free.
///
/// No restore point may be taken meanwhile: one of the database as it was before
/// would bring them back into the points.
pub fn erase(
    store: &mut Store,
    points: Option<&mut Points>,
    blobs: &Blobs,
    ids: &[String],
    dry_run: bool,
) -> Result<Erased> {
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
        if synced.contains(&doc_type) {
            return invalid(format!(
                "{doc_type} documents sync with other devices, so they can only be deleted, which keeps their files"
            ));
        }
        rows.push((row, live));
    }
    let mut out = Erased { docs: rows.len() as u64, ..Erased::default() };
    let mut used = uncache(&tx, &ids)?;
    let newest: Option<i64> = tx.query_row("SELECT max(doc) FROM documents", [], |r| r.get(0))?;
    for (row, live) in rows {
        used.extend(
            tx.prepare_cached(
                "SELECT hash FROM version_blobs WHERE doc = ?1 UNION SELECT hash FROM blob_refs WHERE doc = ?1",
            )?
            .query_map([row], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        out.bytes += doc_bytes(&tx, row)?;
        if live {
            tx.prepare_cached("DELETE FROM fts WHERE rowid = ?1")?.execute([row])?;
            find::delete(&tx, row)?;
        }
        erase_row(&tx, row)?;
        if Some(row) == newest {
            tx.execute(
                "INSERT INTO documents (doc, id, type, created, updated, deleted, creator)
                 VALUES (?1, ?2, 'Erased', ?3, ?3, ?3, ?4)",
                params![row, uuid::Uuid::now_v7().to_string(), now_ms(), EMPTY_ROW],
            )?;
        }
    }
    tx.execute(
        "DELETE FROM documents WHERE creator = ?1 AND doc < (SELECT max(doc) FROM documents)",
        [EMPTY_ROW],
    )?;

    let forgotten = points.map(|p| p.forget(&tx, &ids, &mut used)).transpose()?;
    let held = forgotten.as_ref().map(|f| &f.held);
    let mut gone = Vec::new();
    for hash in used.iter().filter(|h| !held.is_some_and(|held| held.contains(*h))) {
        if needed(&tx, hash)? {
            continue;
        }
        let size: Option<i64> = tx
            .prepare_cached("DELETE FROM blobs WHERE hash = ?1 RETURNING size")?
            .query_row([hash], |r| r.get(0))
            .optional()?;
        if let Some(size) = size {
            gone.push((hash, size as u64));
        }
    }
    out.bytes += forgotten.as_ref().map_or(0, |f| f.bytes);
    if dry_run {
        out.blobs = gone.len() as u64;
        out.blob_bytes = gone.iter().map(|(_, size)| size).sum();
        return Ok(out); // both transactions are rolled back
    }
    // The database first: a crash in between leaves the documents in restore points,
    // which is what they're for, rather than losing them from there alone.
    tx.commit()?;
    if let Some(f) = forgotten {
        f.commit()?;
    }
    for (hash, size) in gone {
        // A file that won't go is one the database no longer knows, which the daily
        // compaction tries again.
        if blobs.remove(hash).is_ok() {
            out.blobs += 1;
            out.blob_bytes += size;
        }
    }
    Ok(out)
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
            erase(&mut self.store, Some(&mut self.points), &self.blobs, &ids, false)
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
        let would = erase(&mut s.store, Some(&mut s.points), &s.blobs, &ids, true).unwrap();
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
