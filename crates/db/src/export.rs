//! Reading the live database document by document, for offsite backup (backupd,
//! #144).
//!
//! An offsite backup is per document, not a copy of the file: each live document's
//! Loro state, as dbd stores it (its snapshot and the updates logged since,
//! [`DocParts`]), with the blobs its data refers to. Types can be left out (mail,
//! which Gmail still holds, but for emails still to be sent), which a copy of the file's pages couldn't do: every
//! table mixes every type. Importing the parts in order into a `LoroDoc` gives the
//! document back with its history.
//!
//! [`Reader`] opens the database read-only beside dbd (WAL lets a reader in while dbd
//! writes) and reads everything in one read transaction, so the documents and blobs
//! are one consistent state. Keep the transaction short: while it's open, dbd's WAL
//! can't be checkpointed past it.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use protocol::db::{MAX_QUERY_LIMIT, Query};

use crate::{Result, query};

/// One live document as dbd stores it.
#[derive(Debug, Clone, PartialEq)]
pub struct DocParts {
    pub id: String,
    pub doc_type: String,
    /// When it was made and last changed, in ms since the epoch.
    pub created: i64,
    pub updated: i64,
    /// Who made it (an app id or service name), if known.
    pub creator: Option<String>,
    /// Its Loro snapshot, history included.
    pub snapshot: Vec<u8>,
    /// Loro updates since the snapshot, oldest first.
    pub changes: Vec<Vec<u8>>,
}

/// What [`Read::for_each_doc`] left out: live documents of the types asked, and the
/// bytes of their stored state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut {
    pub docs: u64,
    pub bytes: u64,
}

/// A read-only connection to a database dbd has open.
pub struct Reader {
    conn: Connection,
}

impl Reader {
    /// Open the database file at `path` read-only.
    pub fn open(path: &Path) -> Result<Reader> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI,
        )?;
        conn.busy_timeout(Duration::from_secs(30))?;
        Ok(Reader { conn })
    }

    /// Run `f` inside one read transaction.
    pub fn read<T>(&mut self, f: impl FnOnce(&Read) -> Result<T>) -> Result<T> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
        let out = f(&Read { tx: &tx });
        // A read: nothing to commit, either way.
        drop(tx);
        out
    }
}

/// One consistent view of the database.
pub struct Read<'a> {
    tx: &'a rusqlite::Transaction<'a>,
}

impl Read<'_> {
    /// The database's peer id: which device it is.
    pub fn peer(&self) -> Result<u64> {
        Ok(self.tx.query_row("SELECT value FROM meta WHERE key = 'peer'", [], |r| r.get::<_, i64>(0))? as u64)
    }

    /// The newest change set and when it was made, if there are any.
    pub fn newest_change_set(&self) -> Result<Option<(i64, i64)>> {
        Ok(self
            .tx
            .query_row("SELECT id, at FROM change_sets ORDER BY id DESC LIMIT 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    /// Whether document `id` was changed here after `at` (ms). Its `updated` may be
    /// earlier: a change that synced in keeps the time it was made on its own device.
    pub fn changed_after(&self, id: &str, at: i64) -> Result<bool> {
        Ok(self
            .tx
            .prepare_cached(
                "SELECT 1 FROM documents d JOIN doc_versions v ON v.doc = d.doc
                 JOIN change_sets cs ON cs.id = v.change_set
                 WHERE d.id = ?1 AND (d.updated > ?2 OR cs.at > ?2)",
            )?
            .exists(rusqlite::params![id, at])?)
    }

    /// Call `f` with each live document not of a type in `left_out`, in the order
    /// they were made. Returns what was left out, counted without reading it: the Pi's
    /// 1.3 GB of email would otherwise be read on every backup.
    pub fn for_each_doc(
        &self,
        left_out: &[String],
        f: impl FnMut(DocParts) -> Result<()>,
    ) -> Result<LeftOut> {
        let types = serde_json::to_string(left_out).expect("strings serialize");
        let unsent = serde_json::to_string(&self.unsent()?).expect("strings serialize");
        // length() of a blob is in its record header: SQLite doesn't read the blob.
        let skipped = self.tx.query_row(
            "SELECT count(*), IFNULL(sum(length(s.snapshot)), 0)
                 + IFNULL(sum((SELECT IFNULL(sum(length(c.bytes)), 0) FROM changes c WHERE c.doc = d.doc)), 0)
             FROM documents d JOIN doc_state s ON s.doc = d.doc
             WHERE d.deleted IS NULL AND d.type IN (SELECT value FROM json_each(?1))
               AND d.id NOT IN (SELECT value FROM json_each(?2))",
            [&types, &unsent],
            |r| Ok(LeftOut { docs: r.get::<_, i64>(0)? as u64, bytes: r.get::<_, i64>(1)? as u64 }),
        )?;
        self.each_doc(left_out, f)?;
        Ok(skipped)
    }

    /// [`Read::for_each_doc`] without counting what's left out, which looks up every
    /// mail document's size.
    pub fn each_doc(&self, left_out: &[String], mut f: impl FnMut(DocParts) -> Result<()>) -> Result<()> {
        let types = serde_json::to_string(left_out).expect("strings serialize");
        let unsent = serde_json::to_string(&self.unsent()?).expect("strings serialize");
        let mut docs = self.tx.prepare(
            "SELECT d.doc, d.id, d.type, d.created, d.updated, d.creator, s.snapshot
             FROM documents d JOIN doc_state s ON s.doc = d.doc
             WHERE d.deleted IS NULL AND (d.type NOT IN (SELECT value FROM json_each(?1))
                                          OR d.id IN (SELECT value FROM json_each(?2)))
             ORDER BY d.doc",
        )?;
        let mut changes = self.tx.prepare("SELECT bytes FROM changes WHERE doc = ?1 ORDER BY seq")?;
        let mut rows = docs.query([&types, &unsent])?;
        while let Some(r) = rows.next()? {
            let row: i64 = r.get(0)?;
            f(DocParts {
                id: r.get(1)?,
                doc_type: r.get(2)?,
                created: r.get(3)?,
                updated: r.get(4)?,
                creator: r.get(5)?,
                snapshot: r.get(6)?,
                changes: changes.query_map([row], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?,
            })?;
        }
        Ok(())
    }

    /// Emails still to be sent, by id: never left out, as only this device has them.
    fn unsent(&self) -> Result<Vec<String>> {
        let filter = serde_json::json!({"outbox": true}).as_object().cloned().expect("an object");
        let q = Query { filter, limit: Some(MAX_QUERY_LIMIT), ..Query::all("Email") };
        let compiled = query::compile(&q)?;
        let mut stmt = self.tx.prepare_cached(&compiled.sql)?;
        let ids = stmt.query_map(rusqlite::params_from_iter(&compiled.params), |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// The blobs live documents not of a type in `left_out` refer to, as (SHA-256
    /// hex, size), in hash order.
    pub fn blobs(&self, left_out: &[String]) -> Result<Vec<(String, u64)>> {
        let mut stmt = self.tx.prepare(
            "SELECT DISTINCT b.hash, b.size FROM blob_refs r
             JOIN documents d ON d.doc = r.doc JOIN blobs b ON b.hash = r.hash
             WHERE d.deleted IS NULL ORDER BY b.hash",
        )?;
        let mut types = self.tx.prepare(
            "SELECT DISTINCT d.type, d.id FROM blob_refs r JOIN documents d ON d.doc = r.doc
             WHERE r.hash = ?1 AND d.deleted IS NULL",
        )?;
        let unsent = self.unsent()?;
        let mut out = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let hash: String = r.get(0)?;
            // Kept if any kept document refers to it: a photo attached to an email and
            // saved to Photos too goes up.
            let kept = types
                .query_map([&hash], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .iter()
                .any(|(t, id)| !left_out.contains(t) || unsent.contains(id));
            if kept {
                out.push((hash, r.get::<_, i64>(1)? as u64));
            }
        }
        Ok(out)
    }
    /// What erased documents have still to leave ([`crate::erase()`]).
    pub fn leaving(&self) -> Result<crate::Leaving> {
        crate::Leaving::read(self.tx)
    }

    pub(crate) fn connection(&self) -> &Connection {
        self.tx
    }

    /// The files of documents erased from every device, as (SHA-256 hex, when in ms,
    /// whether it's still unwanted): one may have been added again since.
    pub fn erased_blobs(&self) -> Result<Vec<(String, i64, bool)>> {
        let mut stmt = self.tx.prepare(
            "SELECT e.hash, e.at, NOT EXISTS (SELECT 1 FROM blobs WHERE hash = e.hash)
                 AND NOT EXISTS (SELECT 1 FROM absent_refs WHERE hash = e.hash)
             FROM erased_blobs e ORDER BY e.at, e.hash",
        )?;
        let blobs = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(blobs.collect::<rusqlite::Result<_>>()?)
    }

    /// The blobs that live documents of the synced types refer to, as (SHA-256 hex,
    /// size), smallest first.
    pub fn synced_blobs(&self) -> Result<Vec<(String, u64)>> {
        let types = serde_json::to_string(&crate::sync::read_types(self.tx)?).expect("strings serialize");
        let mut stmt = self.tx.prepare(
            "SELECT DISTINCT b.hash, b.size FROM documents d
             JOIN blob_refs r ON r.doc = d.doc JOIN blobs b ON b.hash = r.hash
             WHERE d.deleted IS NULL AND d.type IN (SELECT value FROM json_each(?1))
             ORDER BY b.size, b.hash",
        )?;
        let blobs = stmt.query_map([types], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(blobs.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blobs, Store};
    use loro::LoroDoc;
    use serde_json::json;

    struct Tmp(std::path::PathBuf);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("db-export-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }

    fn obj(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn documents_come_back_from_their_parts_and_left_out_types_are_counted() {
        let dir = tmp("parts");
        let mut store = Store::open(&dir.0.join("moxon.db")).unwrap();
        let note = store.create("Note", &obj(json!({"title": "one"})), "notes").unwrap();
        store.update(&note.id, &obj(json!({"title": "two"})), "notes").unwrap();
        store.create("Letter", &obj(json!({"subject": "hi", "body": (0..2000).map(|i| (i * 7919).to_string()).collect::<String>()})), "mail").unwrap();
        let gone = store.create("Note", &obj(json!({"title": "deleted"})), "notes").unwrap();
        store.delete(&gone.id, "notes").unwrap();

        let mut reader = Reader::open(&dir.0.join("moxon.db")).unwrap();
        let (peer, docs, left) = reader
            .read(|r| {
                let mut docs = Vec::new();
                let left = r.for_each_doc(&["Letter".into()], |d| {
                    docs.push(d);
                    Ok(())
                })?;
                Ok((r.peer()?, docs, left))
            })
            .unwrap();
        assert_eq!(peer, store.peer());
        assert_eq!(docs.len(), 1, "the letter is left out and the deleted note isn't live");
        assert_eq!(left.docs, 1);
        assert!(left.bytes > 1000, "{left:?}");

        let d = &docs[0];
        assert_eq!(
            (d.id.as_str(), d.doc_type.as_str(), d.creator.as_deref()),
            (note.id.as_str(), "Note", Some("notes"))
        );
        let mut parts = vec![d.snapshot.clone()];
        parts.extend(d.changes.iter().cloned());
        let loro = LoroDoc::new();
        loro.import_batch(&parts).unwrap();
        assert_eq!(crate::loro_json::read(&loro), store.get(&note.id).unwrap().data);
    }

    #[test]
    fn blobs_are_those_of_kept_live_documents() {
        let dir = tmp("blobs");
        let mut store = Store::open(&dir.0.join("moxon.db")).unwrap();
        let blobs = Blobs::new(dir.0.join("blobs")).unwrap();
        let add = |store: &mut Store, t: &str, bytes: &[u8]| {
            let (h, n) = blobs.write(&mut &bytes[..], crate::blobs::MAX_BLOB_BYTES).unwrap();
            store.add_blob(&h, n).unwrap();
            let doc = store.create(t, &obj(json!({"file": {"$blob": h}})), "t").unwrap();
            (h, doc.id)
        };
        let (photo, _) = add(&mut store, "Photo", b"a photo");
        let (attachment, _) = add(&mut store, "Letter", b"an attachment");
        let (shared, _) = add(&mut store, "Letter", b"saved from mail");
        store.create("Photo", &obj(json!({"file": {"$blob": shared}})), "t").unwrap();
        let (deleted, id) = add(&mut store, "Photo", b"deleted");
        store.delete(&id, "t").unwrap();

        let mut reader = Reader::open(&dir.0.join("moxon.db")).unwrap();
        let kept = reader.read(|r| r.blobs(&["Letter".into()])).unwrap();
        let hashes: Vec<&str> = kept.iter().map(|(h, _)| h.as_str()).collect();
        assert!(hashes.contains(&photo.as_str()) && hashes.contains(&shared.as_str()));
        assert!(!hashes.contains(&attachment.as_str()) && !hashes.contains(&deleted.as_str()));
        assert_eq!(kept.iter().find(|(h, _)| *h == photo).unwrap().1, 7);
        assert_eq!(reader.read(|r| r.blobs(&[])).unwrap().len(), 3);
    }
}
