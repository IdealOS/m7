//! Erasing deleted documents for good.
//!
//! A deleted document keeps its state and history, so the delete can be undone.
//! For what the user wrote that's right, and it stays that way. Mail is different:
//! Gmail holds it, maild deletes a lot of it by itself (as it ages out of what's
//! kept), and on the Pi the deleted emails came to a third of the database.
//!
//! [`Store::purge_deleted`] erases documents of the types it's given that were
//! deleted before a moment: state, updates, history and the row itself. Undoing
//! the delete no longer works, and the change sets and blobs only they used go
//! with the next history compaction (see `retention`). The file keeps its size;
//! SQLite reuses the pages, and [`Store::vacuum`] gives them back.
//!
//! These stay, whatever their age: documents a kept snapshot has as live, whose
//! blobs must be there if it's restored; documents with a pinned version; documents of
//! a type this device syncs, whose deletes must still reach other devices; and
//! documents deleted while the clock was unset, whose real age is unknown.

use rusqlite::params;

use crate::reclaim::doc_bytes;
use crate::retention::CLOCK_FLOOR;
use crate::{Result, Store, refs, sync, write_tx};

/// What one [`Store::purge_deleted`] call did.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Purged {
    /// Documents erased.
    pub docs: u64,
    /// What they took: their Loro state and logged updates, in bytes.
    pub bytes: u64,
    /// Where to go on from, if there may be more: pass it back as `after`.
    pub next: Option<i64>,
}

impl Store {
    /// Erase up to `limit` documents of `types` deleted before `before` (ms since
    /// the epoch), in creation order from just after cursor `after` (0 to start),
    /// except those that were live at any of the times `snapshots` were taken.
    pub fn purge_deleted(
        &mut self,
        types: &[&str],
        before: i64,
        snapshots: &[i64],
        after: i64,
        limit: u32,
    ) -> Result<Purged> {
        let tx = write_tx(&mut self.conn)?;
        let synced = sync::read_types(&tx)?;
        let types: Vec<&&str> = types.iter().filter(|t| !synced.iter().any(|s| s == **t)).collect();
        let types = serde_json::to_string(&types).map_err(|e| crate::Error::Invalid(e.to_string()))?;
        let snapshots = serde_json::to_string(snapshots).map_err(|e| crate::Error::Invalid(e.to_string()))?;
        // The newest row stays: SQLite gives the next document the row after the
        // last, and a new document must not take over an erased one's.
        let rows: Vec<i64> = tx
            .prepare_cached(
                "SELECT doc FROM documents d
                 WHERE doc > ?1 AND doc < (SELECT max(doc) FROM documents)
                   AND deleted < ?2 AND deleted >= ?3
                   AND type IN (SELECT value FROM json_each(?4))
                   AND NOT EXISTS (SELECT 1 FROM doc_versions v WHERE v.doc = d.doc AND v.pinned)
                   AND NOT EXISTS (SELECT 1 FROM json_each(?6) s
                                   WHERE d.created <= s.value AND d.deleted >= s.value)
                 ORDER BY doc LIMIT ?5",
            )?
            .query_map(params![after, before, CLOCK_FLOOR, types, limit, snapshots], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Purged {
            docs: rows.len() as u64,
            next: if rows.len() == limit as usize { rows.last().copied() } else { None },
            ..Purged::default()
        };
        for row in rows {
            out.bytes += doc_bytes(&tx, row)?;
            // Its JSON copy, search rows and links went when it was deleted; its
            // versions take their blob records with them.
            refs::clear(&tx, row)?;
            for table in ["doc_versions", "changes", "doc_state", "sync_sent", "documents"] {
                tx.prepare_cached(&format!("DELETE FROM {table} WHERE doc = ?1"))?.execute([row])?;
            }
        }
        tx.commit()?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retention::DAY_MS;
    use crate::{Error, Retention};
    use serde_json::json;

    const NOW: i64 = 1_797_000_000_000;
    const WEEK_AGO: i64 = NOW - 7 * DAY_MS;

    fn make(s: &mut Store, doc_type: &str, text: &str) -> String {
        let data = json!({"text": text});
        s.create(doc_type, data.as_object().unwrap(), "t").unwrap().id
    }

    fn delete_at(s: &mut Store, id: &str, at: i64) -> i64 {
        let set = s.delete(id, "t").unwrap();
        s.conn.execute("UPDATE documents SET deleted = ?2 WHERE id = ?1", params![id, at]).unwrap();
        s.conn.execute("UPDATE change_sets SET at = ?2 WHERE id = ?1", params![set, at]).unwrap();
        set
    }

    fn there(s: &Store, id: &str) -> bool {
        s.conn.prepare("SELECT 1 FROM documents WHERE id = ?1").unwrap().exists([id]).unwrap()
    }

    #[test]
    fn only_the_given_types_deleted_long_enough_ago_go() {
        let mut s = Store::open_in_memory().unwrap();
        let old = make(&mut s, "Memo", "old");
        let fresh = make(&mut s, "Memo", "fresh");
        let live = make(&mut s, "Memo", "live");
        let other = make(&mut s, "Draft", "another type");
        let unset = make(&mut s, "Memo", "deleted in 1970");
        let pinned = make(&mut s, "Memo", "pinned");
        let first = s.history(&pinned).unwrap()[0].change_set;
        s.pin(&pinned, first, true).unwrap();
        make(&mut s, "Memo", "the newest row");
        let gone = delete_at(&mut s, &old, WEEK_AGO - 1);
        let kept = delete_at(&mut s, &fresh, WEEK_AGO);
        delete_at(&mut s, &other, WEEK_AGO - 1);
        delete_at(&mut s, &unset, 1_000);
        delete_at(&mut s, &pinned, WEEK_AGO - 1);

        let done = s.purge_deleted(&["Memo"], WEEK_AGO, &[], 0, 100).unwrap();
        assert_eq!((done.docs, done.next), (1, None));
        assert!(done.bytes > 0);
        assert!(!there(&s, &old));
        for id in [&fresh, &live, &other, &unset, &pinned] {
            assert!(there(&s, id));
        }
        assert!(s.undo(gone, "t").is_err(), "an erased document can't come back");
        s.undo(kept, "t").unwrap();
        assert!(s.get(&fresh).is_ok());
        // Nothing of it is left behind.
        for table in ["doc_state", "changes", "doc_versions", "doc_json", "links", "blob_refs"] {
            let key = if table == "links" { "src" } else { "doc" };
            let sql = format!("SELECT 1 FROM {table} WHERE {key} NOT IN (SELECT doc FROM documents)");
            assert!(!s.conn.prepare(&sql).unwrap().exists([]).unwrap(), "{table}");
        }
        // Compaction then drops the change set that deleted it.
        s.thin_history(NOW, &Retention::default()).unwrap();
        assert!(matches!(s.change_set(gone), Err(Error::NotFound(_))));
    }

    #[test]
    fn it_goes_a_batch_at_a_time_and_never_reuses_a_row() {
        let mut s = Store::open_in_memory().unwrap();
        let ids: Vec<String> = (0..5).map(|n| make(&mut s, "Memo", &n.to_string())).collect();
        for id in &ids {
            delete_at(&mut s, id, WEEK_AGO - 1);
        }
        let last: i64 = s.conn.query_row("SELECT max(doc) FROM documents", [], |r| r.get(0)).unwrap();
        let (mut after, mut docs, mut calls) = (Some(0), 0, 0);
        while let Some(a) = after {
            let done = s.purge_deleted(&["Memo"], WEEK_AGO, &[], a, 2).unwrap();
            (after, docs, calls) = (done.next, docs + done.docs, calls + 1);
        }
        assert_eq!((docs, calls), (4, 3), "all but the newest row, two at a time");
        let id = make(&mut s, "Memo", "new");
        let row: i64 =
            s.conn.query_row("SELECT doc FROM documents WHERE id = ?1", [&id], |r| r.get(0)).unwrap();
        assert!(row > last);
        // With a newer row there, it goes too.
        assert_eq!(s.purge_deleted(&["Memo"], WEEK_AGO, &[], 0, 100).unwrap().docs, 1);
    }

    #[test]
    fn types_that_sync_keep_their_deleted_documents() {
        let mut s = Store::open_in_memory().unwrap();
        s.set_sync_types(&["Memo"]).unwrap();
        let id = make(&mut s, "Memo", "other devices must hear of the delete");
        make(&mut s, "Memo", "the newest row");
        delete_at(&mut s, &id, WEEK_AGO - 1);
        assert_eq!(s.purge_deleted(&["Memo"], WEEK_AGO, &[], 0, 100).unwrap().docs, 0);
        assert!(there(&s, &id));
    }

    #[test]
    fn documents_a_kept_snapshot_has_as_live_stay() {
        let mut s = Store::open_in_memory().unwrap();
        let taken = WEEK_AGO - 10_000;
        let mut add = |created: i64, deleted: i64| {
            let id = make(&mut s, "Memo", "x");
            delete_at(&mut s, &id, deleted);
            s.conn.execute("UPDATE documents SET created = ?2 WHERE id = ?1", params![id, created]).unwrap();
            id
        };
        let before = add(taken - 2, taken - 1);
        let during = add(taken - 1, taken + 1);
        let after = add(taken + 1, taken + 2);
        make(&mut s, "Memo", "the newest row");
        assert_eq!(s.purge_deleted(&["Memo"], WEEK_AGO, &[taken], 0, 100).unwrap().docs, 2);
        assert_eq!([&before, &during, &after].map(|id| there(&s, id)), [false, true, false]);
    }
}
