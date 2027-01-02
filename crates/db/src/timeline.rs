//! What the History app shows and does: every change set, newest first, with the
//! documents it touched by title; what was deleted; and putting a document back.
//!
//! A mailbox syncing makes thousands of change sets between two a person made, so
//! one read looks through at most [`SCAN`] of them and says where to go on from.

use loro::Frontiers;
use protocol::db::{
    ChangeKind, DeletedDoc, DeletedParams, DeletedResult, TimelineDoc, TimelineEntry, TimelineParams,
    TimelineResult,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};

use crate::history::revert;
use crate::{
    Before, Error, Kind, Result, Store, bodies, change_set, find, invalid, load, log_change, log_state,
    loro_json, now_ms, restore_row, schemas, sync, write_tx,
};

/// The runs of edits undone as one: `change_set` undid what document `doc` went
/// through from change set `first` to `last`, of which `change_sets.undoes` has only
/// the last.
pub(crate) const RUNS: &str = "CREATE TABLE IF NOT EXISTS undone_runs (
        change_set INTEGER PRIMARY KEY REFERENCES change_sets (id) ON DELETE CASCADE,
        doc        INTEGER NOT NULL REFERENCES documents (doc) ON DELETE CASCADE,
        first      INTEGER NOT NULL,
        last       INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX IF NOT EXISTS undone_runs_doc ON undone_runs (doc);";

/// Change sets one [`Store::timeline`] looks at.
const SCAN: usize = 20_000;
/// Entries a page has unless asked otherwise, and at most.
const PAGE: u32 = 50;
const MAX_PAGE: u32 = 200;
/// Documents named in an entry; it counts the rest.
const NAMED: u32 = 5;
/// The longest title given, in characters.
const TITLE_CHARS: usize = 120;

/// Whether an app made it, by its origin: app ids have dots, and the names of
/// services and connections don't.
fn by_app(origin: &str) -> bool {
    origin.contains('.')
}

impl Store {
    /// Change sets, newest first (see [`TimelineParams`]).
    pub fn timeline(&self, p: &TimelineParams) -> Result<TimelineResult> {
        let limit = p.limit.unwrap_or(PAGE).clamp(1, MAX_PAGE) as usize;
        let mut sets = self.conn.prepare_cached(
            "SELECT id, at, origin, undoes FROM change_sets WHERE id < ?1 ORDER BY id DESC",
        )?;
        let mut rows = sets.query([p.before.unwrap_or(i64::MAX)])?;
        let mut entries = Vec::new();
        let mut last = 0;
        for _ in 0..SCAN {
            let Some(r) = rows.next()? else { return Ok(TimelineResult { entries, next: None }) };
            if entries.len() == limit {
                return Ok(TimelineResult { entries, next: Some(last) });
            }
            let (id, origin): (i64, String) = (r.get(0)?, r.get(2)?);
            last = id;
            let wanted = match &p.origin {
                Some(o) => *o == origin,
                None => p.system || by_app(&origin),
            };
            if !wanted {
                continue;
            }
            let count = self.touched(id, p.doc_type.as_deref())?;
            // Its documents are of other types, or were erased.
            if count == 0 {
                continue;
            }
            let docs = self.named(id, p.doc_type.as_deref())?;
            let undone = undone(&self.conn, id)?;
            entries.push(TimelineEntry { id, at: r.get(1)?, origin, undoes: r.get(3)?, undone, docs, count });
        }
        Ok(TimelineResult { entries, next: Some(last) })
    }

    fn touched(&self, set: i64, doc_type: Option<&str>) -> Result<u32> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT count(*) FROM doc_versions v JOIN documents d ON d.doc = v.doc
                 WHERE v.change_set = ?1 AND (?2 IS NULL OR d.type = ?2)",
            )?
            .query_row(params![set, doc_type], |r| r.get(0))?)
    }

    /// The first few documents change set `set` touched.
    fn named(&self, set: i64, doc_type: Option<&str>) -> Result<Vec<TimelineDoc>> {
        let rows: Vec<(String, String, bool, String)> = self
            .conn
            .prepare_cached(
                "SELECT d.id, d.type, d.deleted IS NOT NULL, v.kind
                 FROM doc_versions v JOIN documents d ON d.doc = v.doc
                 WHERE v.change_set = ?1 AND (?2 IS NULL OR d.type = ?2) ORDER BY d.doc LIMIT ?3",
            )?
            .query_map(params![set, doc_type, NAMED], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter()
            .map(|(id, doc_type, deleted, kind)| {
                let title = self.label(&id, deleted)?;
                let kind = match Kind::parse(&kind)? {
                    Kind::Create => ChangeKind::Create,
                    Kind::Update => ChangeKind::Update,
                    Kind::Delete => ChangeKind::Delete,
                    Kind::Restore => ChangeKind::Restore,
                };
                Ok(TimelineDoc { id, doc_type, title, kind, deleted })
            })
            .collect()
    }

    /// Deleted documents, the latest deleted first (see [`DeletedParams`]).
    pub fn deleted(&self, p: &DeletedParams) -> Result<DeletedResult> {
        let limit = p.limit.unwrap_or(PAGE).clamp(1, MAX_PAGE);
        let mut rows: Vec<(String, String, i64, String, i64)> = self
            .conn
            .prepare_cached(
                "SELECT d.id, d.type, d.deleted, c.origin, c.id FROM documents d
                 JOIN change_sets c ON c.id = (
                     SELECT max(change_set) FROM doc_versions WHERE doc = d.doc AND kind = 'delete')
                 WHERE d.deleted IS NOT NULL AND (?1 IS NULL OR d.type = ?1)
                     AND (?2 OR instr(c.origin, '.') > 0)
                 ORDER BY d.deleted DESC, d.doc DESC LIMIT ?3 OFFSET ?4",
            )?
            .query_map(params![p.doc_type, p.system, limit + 1, p.skip], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let docs = rows
            .into_iter()
            .filter_map(|(id, doc_type, at, origin, change_set)| {
                let doc = match self.loro(&id) {
                    Ok(doc) => doc,
                    Err(e) => return Some(Err(e)),
                };
                // One erased from every device can't be brought back.
                (!sync::is_erased(&doc)).then(|| {
                    let title = label_of(&loro_json::read(&doc));
                    Ok(DeletedDoc { id, doc_type, title, at, origin, change_set })
                })
            })
            .collect::<Result<_>>()?;
        Ok(DeletedResult { docs, more })
    }

    /// What to call document `id`: a deleted one has only its Loro state.
    fn label(&self, id: &str, deleted: bool) -> Result<Option<String>> {
        if deleted {
            return Ok(label_of(&loro_json::read(&self.loro(id)?)));
        }
        let json: Option<String> = self
            .conn
            .prepare_cached(
                "SELECT j.json FROM doc_json j JOIN documents d ON d.doc = j.doc WHERE d.id = ?1",
            )?
            .query_row([id], |r| r.get(0))
            .optional()?;
        let Some(json) = json else { return Ok(None) };
        Ok(label_of(&bodies::whole(&json, None)?))
    }

    /// Put document `id` back as it was just after change set `target`, bringing it
    /// back first if it's deleted. A new change set, which is returned.
    pub fn put_back(&mut self, id: &str, target: i64, origin: &str) -> Result<i64> {
        let peer = self.peer;
        let tx = write_tx(&mut self.conn)?;
        let (row, doc_type, deleted) = find_row(&tx, id)?;
        let (_, _, after) = version(&tx, row, id, target)?;
        let doc = load(&tx, row, peer)?;
        let start = Before::of(&doc);
        let was = loro_json::read(&doc);
        revert(&doc, &after, &doc.oplog_frontiers())?;
        loro_json::make_text(&doc, schemas::text_fields(&doc_type))?;
        doc.commit();
        let changed = loro_json::read(&doc) != was;
        if !changed && !deleted {
            return invalid(format!("document {id} is already as it was then"));
        }
        let now = now_ms();
        let set = change_set(&tx, now, origin, None)?;
        if deleted {
            log_state(&tx, row, &doc, &start.vv, set)?;
            sync::mark_deleted(&tx, row, &doc_type, &doc, false, set)?;
            restore_row(&tx, row, &doc_type, &doc, set, now)?;
        } else {
            crate::body_refs::follow(&tx, id, &doc_type, &doc)?;
            log_change(&tx, row, &doc_type, &doc, &start, set, now)?;
            // The version may be one from while it was deleted.
            sync::mark_deleted(&tx, row, &doc_type, &doc, false, set)?;
        }
        crate::check_guard(&tx, row, &doc_type, self.guard.as_ref())?;
        tx.commit()?;
        Ok(set)
    }

    /// Undo what document `id` went through from change set `from` to change set
    /// `to`, as one change set; later changes stay, as with [`Store::undo`]. All of
    /// it must be updates made by one app or service.
    pub fn undo_edits(&mut self, id: &str, from: i64, to: i64, origin: &str) -> Result<i64> {
        let peer = self.peer;
        let tx = write_tx(&mut self.conn)?;
        let (row, doc_type, deleted) = find_row(&tx, id)?;
        if deleted {
            return invalid(format!("document {id} is deleted; bring it back first"));
        }
        let (_, before, _) = version(&tx, row, id, from)?;
        let (_, _, after) = version(&tx, row, id, to)?;
        let others: i64 = tx.query_row(
            "SELECT count(*) FROM doc_versions
             WHERE doc = ?1 AND change_set BETWEEN ?2 AND ?3 AND kind != 'update'",
            params![row, from, to],
            |r| r.get(0),
        )?;
        if from > to || others > 0 {
            return invalid(format!("change sets {from} to {to} aren't a run of edits to document {id}"));
        }
        let makers: i64 = tx.query_row(
            "SELECT count(DISTINCT c.origin) FROM doc_versions v JOIN change_sets c ON c.id = v.change_set
             WHERE v.doc = ?1 AND v.change_set BETWEEN ?2 AND ?3",
            params![row, from, to],
            |r| r.get(0),
        )?;
        if makers > 1 {
            return invalid("something else changed it in between; undo the edits one at a time");
        }
        let doc = load(&tx, row, peer)?;
        let start = Before::of(&doc);
        let was = loro_json::read(&doc);
        revert(&doc, &before, &after)?;
        loro_json::make_text(&doc, schemas::text_fields(&doc_type))?;
        doc.commit();
        if loro_json::read(&doc) == was {
            return invalid("those edits' effects are already gone");
        }
        let now = now_ms();
        let set = change_set(&tx, now, origin, Some(to))?;
        tx.execute(
            "INSERT INTO undone_runs (change_set, doc, first, last) VALUES (?1, ?2, ?3, ?4)",
            params![set, row, from, to],
        )?;
        crate::body_refs::follow(&tx, id, &doc_type, &doc)?;
        log_change(&tx, row, &doc_type, &doc, &start, set, now)?;
        tx.commit()?;
        Ok(set)
    }
}

/// Document `id`'s row, type and whether it's deleted.
fn find_row(conn: &Connection, id: &str) -> Result<(i64, String, bool)> {
    conn.query_row("SELECT doc, type, deleted IS NOT NULL FROM documents WHERE id = ?1", [id], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })
    .optional()?
    .ok_or_else(|| Error::NotFound(id.into()))
}

/// What change set `set` did to a document, and its Loro versions before and after.
fn version(conn: &Connection, row: i64, id: &str, set: i64) -> Result<(Kind, Frontiers, Frontiers)> {
    let (kind, before, after): (String, Vec<u8>, Vec<u8>) = conn
        .query_row(
            "SELECT kind, before, after FROM doc_versions WHERE doc = ?1 AND change_set = ?2",
            params![row, set],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| Error::Invalid(format!("change set {set} didn't touch document {id}")))?;
    Ok((Kind::parse(&kind)?, Frontiers::decode(&before)?, Frontiers::decode(&after)?))
}

/// Whether change set `id` is undone now: the last undo of it, alone or in a run of
/// edits, hasn't itself been.
pub(crate) fn undone(conn: &Connection, id: i64) -> Result<bool> {
    let mut undoing = conn.prepare_cached(
        "SELECT max(by) FROM (
             SELECT max(id) AS by FROM change_sets WHERE undoes = ?1
             UNION ALL
             SELECT max(r.change_set) FROM doc_versions v JOIN undone_runs r ON r.doc = v.doc
             WHERE v.change_set = ?1 AND ?1 BETWEEN r.first AND r.last)",
    )?;
    let (mut at, mut undone) = (id, false);
    while let Some(by) = undoing.query_row([at], |r| r.get::<_, Option<i64>>(0))? {
        (at, undone) = (by, !undone);
    }
    Ok(undone)
}

/// A document's title, or for one without, the first line of its words.
fn label_of(data: &Map<String, Value>) -> Option<String> {
    let words = |k: &str| {
        let text = data.get(k)?.as_str()?;
        text.lines().map(str::trim).find(|l| !l.is_empty())
    };
    let label = find::title_of(data).or_else(|| ["text", "body", "caption"].into_iter().find_map(words))?;
    Some(label.chars().take(TITLE_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const APP: &str = "org.example.notes";

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn page(s: &Store, p: TimelineParams) -> Vec<TimelineEntry> {
        s.timeline(&p).unwrap().entries
    }

    #[test]
    fn the_timeline_names_documents_and_leaves_services_out_unless_asked() {
        let mut s = Store::open_in_memory().unwrap();
        let note = s.create("Note", &obj(json!({"title": "Trip"})), APP).unwrap();
        s.create("Letter", &obj(json!({"subject": "Hi"})), "maild").unwrap();
        s.create("Memo", &obj(json!({"text": "\n first line\nsecond"})), APP).unwrap();
        s.delete(&note.id, APP).unwrap();

        let all = page(&s, TimelineParams::default());
        let seen: Vec<_> = all.iter().map(|e| (e.docs[0].title.as_deref(), e.docs[0].kind)).collect();
        assert_eq!(
            seen,
            [
                (Some("Trip"), ChangeKind::Delete),
                (Some("first line"), ChangeKind::Create),
                (Some("Trip"), ChangeKind::Create)
            ]
        );
        assert!(all[0].docs[0].deleted && all[2].docs[0].deleted);
        assert_eq!(page(&s, TimelineParams { system: true, ..Default::default() }).len(), 4);
        let mail = page(&s, TimelineParams { origin: Some("maild".into()), ..Default::default() });
        assert_eq!(mail[0].docs[0].title.as_deref(), Some("Hi"));
        let notes = page(&s, TimelineParams { doc_type: Some("Note".into()), ..Default::default() });
        assert_eq!(notes.len(), 2);
    }

    #[test]
    fn the_timeline_comes_in_pages_and_counts_what_it_does_not_name() {
        let mut s = Store::open_in_memory().unwrap();
        let photos: Vec<_> = (0..8).map(|n| obj(json!({"title": format!("p{n}")}))).collect();
        s.create_all("Photo", &photos, APP).unwrap();
        for n in 0..4 {
            s.create("Note", &obj(json!({"title": format!("{n}")})), APP).unwrap();
        }
        let (mut before, mut pages) = (None, Vec::new());
        loop {
            let r = s.timeline(&TimelineParams { before, limit: Some(2), ..Default::default() }).unwrap();
            pages.push(r.entries.len());
            before = r.next;
            if before.is_none() {
                assert_eq!((r.entries[0].count, r.entries[0].docs.len()), (8, 5));
                break;
            }
        }
        assert_eq!(pages, [2, 2, 1]);
    }

    #[test]
    fn an_undone_change_says_so_until_the_undo_is_undone() {
        let mut s = Store::open_in_memory().unwrap();
        let note = s.create("Note", &obj(json!({"title": "a"})), APP).unwrap();
        s.update(&note.id, &obj(json!({"title": "b"})), APP).unwrap();
        let edit = s.history(&note.id).unwrap()[1].change_set;
        let is_undone =
            |s: &Store| page(s, TimelineParams::default()).iter().find(|e| e.id == edit).unwrap().undone;
        assert!(!is_undone(&s));
        let undo = s.undo(edit, APP).unwrap();
        assert!(is_undone(&s));
        s.undo(undo, APP).unwrap();
        assert!(!is_undone(&s));
    }

    #[test]
    fn deleted_documents_are_listed_and_put_back() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.create("Note", &obj(json!({"title": "a"})), APP).unwrap();
        let b = s.create("Note", &obj(json!({"title": "b"})), APP).unwrap();
        let mail = s.create("Letter", &obj(json!({"subject": "m"})), "maild").unwrap();
        s.delete(&a.id, APP).unwrap();
        let gone = s.delete(&b.id, APP).unwrap();
        s.delete(&mail.id, "maild").unwrap();
        let list = s.deleted(&DeletedParams { limit: Some(1), ..Default::default() }).unwrap();
        assert_eq!((list.docs[0].title.as_deref(), list.docs[0].change_set), (Some("b"), gone));
        assert!(list.more);
        let rest = s.deleted(&DeletedParams { skip: 1, ..Default::default() }).unwrap();
        assert_eq!((rest.docs.len(), rest.docs[0].id.as_str(), rest.more), (1, a.id.as_str(), false));

        s.put_back(&b.id, gone, APP).unwrap();
        assert_eq!(s.get(&b.id).unwrap().data["title"], "b");
        assert_eq!(s.deleted(&DeletedParams::default()).unwrap().docs.len(), 1);
    }

    #[test]
    fn putting_back_makes_a_document_what_it_was_even_from_deleted() {
        let mut s = Store::open_in_memory().unwrap();
        let note = s.create("Note", &obj(json!({"title": "a", "tags": ["x"]})), APP).unwrap();
        s.splice(&note.id, "body", 0, 0, "Hello", APP).unwrap();
        let then = s.splice(&note.id, "body", 5, 0, " there", APP).unwrap();
        let was = s.get(&note.id).unwrap().data;
        s.splice(&note.id, "body", 0, 5, "Bye", APP).unwrap();
        s.update(&note.id, &obj(json!({"title": "b", "tags": null, "n": 1})), APP).unwrap();

        let back = s.put_back(&note.id, then, "org.example.history").unwrap();
        assert_eq!(s.get(&note.id).unwrap().data, was);
        assert!(s.put_back(&note.id, then, APP).is_err(), "nothing to change");
        assert!(s.verify(&note.id).unwrap());
        // It's a change like any other.
        s.undo(back, APP).unwrap();
        assert_eq!(s.get(&note.id).unwrap().data["title"], "b");

        s.delete(&note.id, APP).unwrap();
        s.put_back(&note.id, then, APP).unwrap();
        assert_eq!(s.get(&note.id).unwrap().data, was);
        assert!(s.verify(&note.id).unwrap());
        assert!(s.put_back(&note.id, 999, APP).is_err());
    }

    #[test]
    fn a_run_of_edits_undoes_as_one_and_later_ones_stay() {
        let mut s = Store::open_in_memory().unwrap();
        let note = s.create("Note", &obj(json!({"title": "a", "body": ""})), APP).unwrap();
        let first = s.splice(&note.id, "body", 0, 0, "one ", APP).unwrap();
        let last = s.splice(&note.id, "body", 4, 0, "two ", APP).unwrap();
        s.splice(&note.id, "body", 8, 0, "three", APP).unwrap();
        s.update(&note.id, &obj(json!({"title": "b"})), APP).unwrap();

        let undo = s.undo_edits(&note.id, first, last, APP).unwrap();
        let undone = |s: &Store| -> Vec<i64> {
            let all = s.history(&note.id).unwrap();
            let from_history: Vec<i64> = all.iter().filter(|v| v.undone).map(|v| v.change_set).collect();
            let mut listed: Vec<i64> =
                page(s, TimelineParams::default()).iter().filter(|e| e.undone).map(|e| e.id).collect();
            listed.reverse();
            assert_eq!(listed, from_history);
            listed
        };
        assert_eq!(undone(&s), [first, last], "all of the run, and nothing else");
        let redo = s.undo(undo, APP).unwrap();
        assert_eq!(undone(&s), [undo]);
        s.undo(redo, APP).unwrap();
        assert_eq!(undone(&s), [first, last, redo]);
        let now = s.get(&note.id).unwrap().data;
        assert_eq!((now["body"].as_str(), now["title"].as_str()), (Some("three"), Some("b")));
        assert!(s.undo_edits(&note.id, first, last, APP).is_err(), "already gone");
        let create = s.history(&note.id).unwrap()[0].change_set;
        assert!(s.undo_edits(&note.id, create, last, APP).is_err(), "a create isn't an edit");

        let mine = s.splice(&note.id, "body", 0, 0, "x", APP).unwrap();
        s.update(&note.id, &obj(json!({"n": 1})), "syncd").unwrap();
        let mine_too = s.splice(&note.id, "body", 0, 0, "y", APP).unwrap();
        assert!(s.undo_edits(&note.id, mine, mine_too, APP).is_err(), "not only one app's");
    }
}
