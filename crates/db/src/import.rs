//! Putting documents read by [`crate::export`] into a database: restoring an offsite
//! backup (backupd, #146), and checking a restored database against the live one.
//!
//! A restore fills a new database, document by document: each keeps its id, type,
//! times, creator and Loro history, and everything derived from it (the JSON copy,
//! search, links, blob references) is made afresh. The database keeps the Loro peer id
//! it was made with rather than taking the backed-up device's. Loro numbers each
//! peer's edits, and the device may have made, and synced, edits after the backup: new
//! ones under the same peer would reuse their numbers, and other devices would take
//! them for edits they already have.

use std::collections::HashSet;

use loro::{ExportMode, Frontiers, LoroDoc};
use protocol::db::valid_type;
use rusqlite::{Transaction, params};
use serde_json::Value;

use crate::export::{DocParts, Read};
use crate::{
    Kind, Result, Store, change_set, checked_json, invalid, joinable, loro_json, now_ms, record_version,
    refs, retention, write_tx, write_views,
};

/// A document's parts put together.
pub(crate) fn assemble(parts: &DocParts) -> Result<LoroDoc> {
    let doc = LoroDoc::new();
    let pieces: Vec<Vec<u8>> = std::iter::once(&parts.snapshot).chain(&parts.changes).cloned().collect();
    if doc.import_batch(&pieces)?.pending.is_some() {
        return invalid(format!("document {} is missing some of its changes", parts.id));
    }
    Ok(doc)
}

impl Store {
    /// Put a backed-up document in, as part of change set `join` (from an earlier
    /// call with the same `origin`) or a new one. Returns the change set. Its blobs
    /// should be there already ([`Store::add_blob`]). One that isn't was missing from the
    /// device backed up too, which had the document from another: it's waited for here as
    /// it was there. The document must not be here.
    pub fn restore_doc(&mut self, parts: &DocParts, origin: &str, join: Option<i64>) -> Result<i64> {
        if !valid_type(&parts.doc_type) {
            return invalid(format!("not a document type: {:?}", parts.doc_type));
        }
        if uuid::Uuid::parse_str(&parts.id).is_err() {
            return invalid(format!("not a document id: {:?}", parts.id));
        }
        let tx = write_tx(&mut self.conn)?;
        if tx.prepare_cached("SELECT 1 FROM documents WHERE id = ?1")?.exists([&parts.id])? {
            return invalid(format!("document {} is here already", parts.id));
        }
        let set = match join {
            Some(set) => joinable(&tx, set, origin)?,
            None => change_set(&tx, now_ms(), origin, None)?,
        };
        refs::expect(&tx, &Value::Object(loro_json::read(&assemble(parts)?)))?;
        insert_doc(&tx, parts, set)?;
        tx.commit()?;
        Ok(set)
    }
}

/// An unsent email's `parts` as they go into a database in use: held back, with the
/// reason where a failed send's is, until the user asks for it to be sent (see
/// [`protocol::mail::RESTORED`]). It may have been sent since they were saved.
pub(crate) fn hold_unsent(parts: &DocParts, peer: u64) -> Result<DocParts> {
    let doc = assemble(parts)?;
    doc.set_peer_id(peer)?;
    let data = loro_json::data(&doc);
    data.insert("sendError", protocol::mail::RESTORED)?;
    data.insert("sendStarted", true)?;
    doc.commit();
    Ok(DocParts { snapshot: doc.export(ExportMode::Snapshot)?, changes: Vec::new(), ..parts.clone() })
}

/// Put a document that isn't here in from its parts, as part of change set `set`.
pub(crate) fn insert_doc(tx: &Transaction, parts: &DocParts, set: i64) -> Result<()> {
    let doc = assemble(parts)?;
    let json = checked_json(&doc)?;
    tx.execute(
        "INSERT INTO documents (id, type, created, updated, creator) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![parts.id, parts.doc_type, parts.created, parts.updated, parts.creator],
    )?;
    let row = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO doc_state (doc, snapshot) VALUES (?1, ?2)",
        params![row, doc.export(ExportMode::Snapshot)?],
    )?;
    record_version(tx, row, set, Kind::Create, &Frontiers::default(), &doc.oplog_frontiers())?;
    write_views(tx, row, &parts.doc_type, &json, false)?;
    retention::record_blobs(tx, row, set)
}

/// How a restored database compares with the live one it was backed up from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compared {
    /// Documents identical in both: data, history and times.
    pub same: u64,
    /// Live documents edited, made or deleted since the backup.
    pub changed_since: u64,
    pub added_since: u64,
    pub deleted_since: u64,
    /// Ids of documents that should be identical and aren't, and of those that
    /// should have come back and didn't.
    pub different: Vec<String>,
    pub missing: Vec<String>,
}

/// Compare `restored` with the live database a backup was taken of at `taken` (ms
/// since the epoch), leaving out the types the backup did.
pub fn compare(live: &Read, restored: &Store, left_out: &[String], taken: i64) -> Result<Compared> {
    let mut out = Compared::default();
    let mut unseen: HashSet<String> = restored
        .conn
        .prepare("SELECT id FROM documents WHERE deleted IS NULL")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    live.for_each_doc(left_out, |l| {
        if !unseen.remove(&l.id) {
            // Made since, or deleted then and brought back since.
            if l.created > taken || live.changed_after(&l.id, taken)? {
                out.added_since += 1;
            } else {
                out.missing.push(l.id);
            }
            return Ok(());
        }
        let r = restored.get(&l.id)?;
        let (ours, theirs) = (assemble(&l)?, restored.loro(&l.id)?);
        // What queries on the restored database answer is its document's data too.
        let sound = loro_json::read(&theirs) == r.data
            && (r.doc_type == l.doc_type && r.created == l.created && restored.creator(&l.id)? == l.creator);
        if sound
            && r.updated == l.updated
            && ours.oplog_vv() == theirs.oplog_vv()
            && loro_json::read(&ours) == r.data
        {
            out.same += 1;
        } else if sound
            && ours.oplog_vv().includes_vv(&theirs.oplog_vv())
            && live.changed_after(&l.id, taken)?
        {
            out.changed_since += 1;
        } else {
            out.different.push(l.id);
        }
        Ok(())
    })?;
    out.deleted_since = unseen.len() as u64;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Reader;
    use crate::now_ms;
    use serde_json::{Map, json};

    struct Tmp(std::path::PathBuf);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("db-import-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn all(reader: &mut Reader, left_out: &[String]) -> Vec<DocParts> {
        let mut docs = Vec::new();
        reader
            .read(|r| {
                r.for_each_doc(left_out, |d| {
                    docs.push(d);
                    Ok(())
                })
            })
            .unwrap();
        docs
    }

    /// Past the millisecond just used, so "since the backup" is certain.
    fn tick() -> i64 {
        let now = now_ms();
        while now_ms() == now {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        now
    }

    #[test]
    fn a_restored_database_matches_until_the_live_one_changes() {
        let dir = tmp("restore");
        let mail = vec!["Letter".to_owned()];
        let mut live = Store::open(&dir.0.join("live.db")).unwrap();
        let hash = "ab".repeat(32);
        live.add_blob(&hash, 3).unwrap();
        let scan =
            live.create("Note", &obj(json!({"title": "Scan", "file": {"$blob": hash}})), "scans").unwrap();
        let list = live.create("Note", &obj(json!({"title": "Shopping"})), "notes").unwrap();
        live.update(&list.id, &obj(json!({"title": "Shopping: milk"})), "notes").unwrap();
        let gone = live.create("Note", &obj(json!({"title": "Old"})), "notes").unwrap();
        live.create("Letter", &obj(json!({"subject": "Hello"})), "mail").unwrap();
        let taken = tick();

        let mut reader = Reader::open(&dir.0.join("live.db")).unwrap();
        let mut back = Store::open(&dir.0.join("back.db")).unwrap();
        back.add_blob(&hash, 3).unwrap();
        let mut set = None;
        let docs = all(&mut reader, &mail);
        for d in &docs {
            set = Some(back.restore_doc(d, "backup", set).unwrap());
        }
        assert!(back.restore_doc(&docs[0], "backup", set).is_err(), "it's there already");

        let compared = reader.read(|r| compare(r, &back, &mail, taken)).unwrap();
        assert_eq!(compared, Compared { same: 3, ..Compared::default() });
        assert_eq!(back.get(&list.id).unwrap(), live.get(&list.id).unwrap());
        assert_eq!(back.creator(&scan.id).unwrap().as_deref(), Some("scans"));
        assert_eq!(back.search("milk", None, 10, &[]).unwrap().len(), 1, "search is rebuilt");
        assert_eq!(back.blob_docs(&hash).unwrap(), std::slice::from_ref(&scan.id));
        assert_ne!(back.peer(), live.peer(), "new edits can't reuse the old device's numbers");

        // The live database moves on: none of it is a fault in the backup.
        live.update(&list.id, &obj(json!({"title": "Shopping: eggs"})), "notes").unwrap();
        live.create("Note", &obj(json!({"title": "New"})), "notes").unwrap();
        live.delete(&gone.id, "notes").unwrap();
        let compared = reader.read(|r| compare(r, &back, &mail, taken)).unwrap();
        let since =
            Compared { same: 1, changed_since: 1, added_since: 1, deleted_since: 1, ..Compared::default() };
        assert_eq!(compared, since);
    }

    #[test]
    fn a_lost_or_altered_document_is_found() {
        let dir = tmp("faults");
        let mut live = Store::open(&dir.0.join("live.db")).unwrap();
        let lost = live.create("Note", &obj(json!({"title": "Lost"})), "notes").unwrap();
        let altered = live.create("Note", &obj(json!({"title": "Right"})), "notes").unwrap();
        let taken = tick();
        let mut reader = Reader::open(&dir.0.join("live.db")).unwrap();
        let mut back = Store::open(&dir.0.join("back.db")).unwrap();
        for d in all(&mut reader, &[]).iter().filter(|d| d.id != lost.id) {
            back.restore_doc(d, "backup", None).unwrap();
        }
        back.update(&altered.id, &obj(json!({"title": "Wrong"})), "bug").unwrap();
        let compared = reader.read(|r| compare(r, &back, &[], taken)).unwrap();
        assert_eq!((compared.missing, compared.different), (vec![lost.id], vec![altered.id]));
    }

    #[test]
    fn what_syncs_in_after_a_backup_is_a_change_since() {
        let dir = tmp("synced");
        let mut other = Store::open(&dir.0.join("other.db")).unwrap();
        let mut live = Store::open(&dir.0.join("live.db")).unwrap();
        other.set_sync_types(&["Note"]).unwrap();
        live.set_sync_types(&["Note"]).unwrap();
        let mut sync = |other: &mut Store| {
            let out = other.sync_outgoing(10).unwrap();
            for r in &out.records {
                live.sync_import(r, "sync").unwrap();
            }
            other.sync_sent(&out).unwrap();
        };
        let note = other.create("Note", &obj(json!({"title": "one"})), "notes").unwrap();
        sync(&mut other);
        // Both made on the other device before the backup, and here after it.
        other.update(&note.id, &obj(json!({"title": "two"})), "notes").unwrap();
        other.create("Note", &obj(json!({"title": "new"})), "notes").unwrap();
        let taken = tick();
        let mut reader = Reader::open(&dir.0.join("live.db")).unwrap();
        let mut back = Store::open(&dir.0.join("back.db")).unwrap();
        for d in &all(&mut reader, &[]) {
            back.restore_doc(d, "backup", None).unwrap();
        }
        sync(&mut other);
        let compared = reader.read(|r| compare(r, &back, &[], taken)).unwrap();
        assert_eq!(compared, Compared { changed_since: 1, added_since: 1, ..Compared::default() });
    }

    #[test]
    fn a_document_whose_picture_never_came_is_restored_without_it() {
        let dir = tmp("absent");
        let mut other = Store::open(&dir.0.join("other.db")).unwrap();
        let mut live = Store::open(&dir.0.join("live.db")).unwrap();
        for s in [&mut other, &mut live] {
            s.set_sync_types(&["Note"]).unwrap();
        }
        let hash = "ab".repeat(32);
        other.add_blob(&hash, 3).unwrap();
        let note = other.create("Note", &obj(json!({"scan": {"$blob": hash}})), "notes").unwrap();
        for r in &other.sync_outgoing(10).unwrap().records {
            live.sync_import(r, "sync").unwrap();
        }
        let taken = tick();
        let mut reader = Reader::open(&dir.0.join("live.db")).unwrap();
        assert!(reader.read(|r| r.blobs(&[])).unwrap().is_empty(), "there's no file to back up");
        let mut back = Store::open(&dir.0.join("back.db")).unwrap();
        for d in &all(&mut reader, &[]) {
            back.restore_doc(d, "backup", None).unwrap();
        }
        let compared = reader.read(|r| compare(r, &back, &[], taken)).unwrap();
        assert_eq!(compared, Compared { same: 1, ..Compared::default() });
        // The picture comes later, as it would have on the old device.
        back.add_blob(&hash, 3).unwrap();
        assert_eq!(back.blob_docs(&hash).unwrap(), [note.id]);
    }

    #[test]
    fn a_trimmed_document_comes_back() {
        let dir = tmp("trimmed");
        let mut live = Store::open(&dir.0.join("live.db")).unwrap();
        let d = live.create("Note", &obj(json!({"title": "one"})), "notes").unwrap();
        live.update(&d.id, &obj(json!({"title": "two"})), "notes").unwrap();
        live.trim(&protocol::db::Query::all("Note"), &[], 0, 10, "tidy").unwrap();
        live.update(&d.id, &obj(json!({"title": "three"})), "notes").unwrap();
        let taken = tick();
        let mut reader = Reader::open(&dir.0.join("live.db")).unwrap();
        let mut back = Store::open(&dir.0.join("back.db")).unwrap();
        for d in &all(&mut reader, &[]) {
            back.restore_doc(d, "backup", None).unwrap();
        }
        let compared = reader.read(|r| compare(r, &back, &[], taken)).unwrap();
        assert_eq!(compared, Compared { same: 1, ..Compared::default() });
    }
}
