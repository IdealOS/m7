//! History and undo, built on change sets and the Loro versions recorded for each.
//!
//! Every write is a change set; `doc_versions` keeps, for each document it touched,
//! the Loro version before and after. Loro keeps every operation (compaction folds
//! updates into the snapshot without dropping any), so any recorded version can be
//! read back (see `data_at`).
//!
//! Undoing a change set writes a new change set (marked `undoes`), so the undo is in
//! history too and can itself be undone. For an update it applies the Loro diff
//! from the version after back to the version before onto the current state: what
//! that change did is reverted and later changes to other fields, and to the rest of
//! the same text or list of plain values, stay. Undoing a
//! create deletes the document, and undoing a delete restores it.

use loro::event::{Diff, DiffBatch, ListDiffItem};
use loro::{Container, Frontiers, LoroDoc, LoroValue, TextDelta, ValueOrContainer};
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value};

use crate::{
    Before, Error, Kind, Result, Store, change_set, delete_row, invalid, load, log_change, loro_json, now_ms,
    restore_row, schemas, write_tx,
};

/// One change set's effect on one document.
#[derive(Debug, Clone, PartialEq)]
pub struct Version {
    pub change_set: i64,
    /// When, in milliseconds since the epoch.
    pub at: i64,
    /// Who: the service name or app id that made it.
    pub origin: String,
    pub kind: Kind,
    /// The change set this one undid, if it was an undo.
    pub undoes: Option<i64>,
    /// Whether it's undone now.
    pub undone: bool,
    /// Whether it's pinned, so history compaction keeps it.
    pub pinned: bool,
}

/// A change set: one write, possibly to several documents.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeSet {
    pub id: i64,
    pub at: i64,
    pub origin: String,
    pub undoes: Option<i64>,
    /// Ids of the documents it touched.
    pub docs: Vec<String>,
}

/// A document a change set touched, as `undo` reads it.
struct Touched {
    row: i64,
    id: String,
    doc_type: String,
    deleted: bool,
    kind: String,
    before: Vec<u8>,
    after: Vec<u8>,
}

impl Store {
    /// Every recorded change to document `id`, oldest first (deleted documents too).
    pub fn history(&self, id: &str) -> Result<Vec<Version>> {
        let row = self.row_of(id)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT v.change_set, c.at, c.origin, v.kind, c.undoes, v.pinned
             FROM doc_versions v JOIN change_sets c ON c.id = v.change_set
             WHERE v.doc = ?1 ORDER BY v.change_set",
        )?;
        let rows = stmt.query_map([row], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, String>(3)?, r.get(4)?, r.get(5)?))
        })?;
        rows.map(|r| {
            let (change_set, at, origin, kind, undoes, pinned) = r?;
            let undone = crate::timeline::undone(&self.conn, change_set)?;
            Ok(Version { change_set, at, origin, kind: Kind::parse(&kind)?, undoes, undone, pinned })
        })
        .collect()
    }

    /// Document `id`'s data just after change set `change_set`.
    pub fn at(&self, id: &str, change_set: i64) -> Result<Map<String, Value>> {
        let row = self.row_of(id)?;
        let after: Vec<u8> = self
            .conn
            .query_row(
                "SELECT after FROM doc_versions WHERE doc = ?1 AND change_set = ?2",
                params![row, change_set],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::Invalid(format!("change set {change_set} didn't touch document {id}")))?;
        let doc = self.loro(id)?;
        crate::data_at(&doc, &Frontiers::decode(&after)?)
    }

    /// The most recent change sets, newest first.
    pub fn change_sets(&self, limit: u32) -> Result<Vec<ChangeSet>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, at, origin, undoes FROM change_sets ORDER BY id DESC LIMIT ?1")?;
        let sets: Vec<(i64, i64, String, Option<i64>)> = stmt
            .query_map([limit.min(protocol::db::MAX_QUERY_LIMIT)], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut docs = self.conn.prepare_cached(
            "SELECT d.id FROM doc_versions v JOIN documents d ON d.doc = v.doc WHERE v.change_set = ?1 ORDER BY d.doc",
        )?;
        sets.into_iter()
            .map(|(id, at, origin, undoes)| {
                let ids = docs.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                Ok(ChangeSet { id, at, origin, undoes, docs: ids })
            })
            .collect()
    }

    /// Change set `id`.
    pub fn change_set(&self, id: i64) -> Result<ChangeSet> {
        let (at, origin, undoes) = self
            .conn
            .query_row("SELECT at, origin, undoes FROM change_sets WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("change set {id}")))?;
        let docs = self
            .conn
            .prepare_cached(
                "SELECT d.id FROM doc_versions v JOIN documents d ON d.doc = v.doc WHERE v.change_set = ?1 ORDER BY d.doc",
            )?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ChangeSet { id, at, origin, undoes, docs })
    }

    /// Undo change set `target`, as a new change set made by `origin`. Returns the
    /// new change set's id.
    pub fn undo(&mut self, target: i64, origin: &str) -> Result<i64> {
        let peer = self.peer;
        let tx = write_tx(&mut self.conn)?;
        let versions: Vec<Touched> = tx
            .prepare(
                "SELECT d.doc, d.id, d.type, d.deleted, v.kind, v.before, v.after
                 FROM doc_versions v JOIN documents d ON d.doc = v.doc
                 WHERE v.change_set = ?1 ORDER BY d.doc",
            )?
            .query_map([target], |r| {
                Ok(Touched {
                    row: r.get(0)?,
                    id: r.get(1)?,
                    doc_type: r.get(2)?,
                    deleted: r.get::<_, Option<i64>>(3)?.is_some(),
                    kind: r.get(4)?,
                    before: r.get(5)?,
                    after: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if versions.is_empty() {
            return invalid(format!("change set {target} has no recorded changes to undo"));
        }
        let now = now_ms();
        let set = change_set(&tx, now, origin, Some(target))?;
        for Touched { row, id, doc_type, deleted, kind, before, after } in versions {
            let doc: LoroDoc = load(&tx, row, peer)?;
            match (Kind::parse(&kind)?, deleted) {
                // Undoing a create or a restore deletes, if it's still there.
                (Kind::Create | Kind::Restore, false) => {
                    crate::sync::mark_deleted(&tx, row, &doc_type, &doc, true, set)?;
                    delete_row(&tx, row, set, now, &doc.oplog_frontiers())?
                }
                // Erased since, on this device or another: it can't come back.
                (Kind::Delete, true) if crate::sync::is_erased(&doc) => {}
                // Undoing a delete restores, if it's still gone.
                (Kind::Delete, true) => {
                    crate::sync::mark_deleted(&tx, row, &doc_type, &doc, false, set)?;
                    restore_row(&tx, row, &doc_type, &doc, set, now)?
                }
                (Kind::Create | Kind::Restore, true) | (Kind::Delete, false) => {}
                (Kind::Update, true) => {
                    return invalid(format!(
                        "document {id} was deleted after change set {target}; undo the delete first"
                    ));
                }
                (Kind::Update, false) => {
                    let start = Before::of(&doc);
                    let was = loro_json::read(&doc);
                    revert(&doc, &Frontiers::decode(&before)?, &Frontiers::decode(&after)?)?;
                    // Back to before the field was text: the string becomes text again.
                    loro_json::make_text(&doc, schemas::text_fields(&doc_type))?;
                    doc.commit();
                    // Reverting can write ops that set keys to the values they already
                    // have (a later change got there first); those aren't a change.
                    if loro_json::read(&doc) != was {
                        crate::body_refs::follow(&tx, &id, &doc_type, &doc)?;
                        log_change(&tx, row, &doc_type, &doc, &start, set, now)?;
                    }
                }
            }
        }
        let recorded: i64 =
            tx.query_row("SELECT count(*) FROM doc_versions WHERE change_set = ?1", [set], |r| r.get(0))?;
        if recorded == 0 {
            // Dropping the transaction forgets the empty change set.
            return invalid(format!("change set {target}'s effects are already gone"));
        }
        tx.commit()?;
        Ok(set)
    }

    fn row_of(&self, id: &str) -> Result<i64> {
        self.conn
            .query_row("SELECT doc FROM documents WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error::NotFound(id.into()))
    }
}

/// Undo what took `doc` from version `before` to `after`, whatever came later. A key
/// goes back to what it held; text and lists keep later edits, wherever they were.
pub(crate) fn revert(doc: &LoroDoc, before: &Frontiers, after: &Frontiers) -> Result<()> {
    let mut back = doc.inner().diff(after, before)?;
    let now = doc.oplog_frontiers();
    if *after != now {
        // `back` counts characters in each text, and items in each list, as they were
        // at `after`: move them to where they are now.
        let mut later = DiffBatch::default();
        for (id, diff) in doc.diff(&now, after)?.iter() {
            let edits = match (diff, doc.get_container(id.clone())) {
                (Diff::Text(delta), Some(Container::Text(text))) => {
                    let now: Vec<char> = text.to_string().chars().collect();
                    let edits = edits_since(delta.iter().map(text_step), &now);
                    Diff::Text(edits.into_iter().map(text_delta).collect())
                }
                (Diff::List(delta), Some(Container::List(list))) => {
                    // Only a list of plain values is ever edited; others are replaced.
                    let Some(steps) = delta.iter().map(list_step).collect::<Option<Vec<_>>>() else {
                        continue;
                    };
                    let edits = edits_since(steps, &list.to_vec());
                    Diff::List(edits.into_iter().map(list_delta).collect())
                }
                _ => continue,
            };
            let _ = later.push(id.clone(), edits);
        }
        back.transform(&later.into(), true);
    }
    Ok(doc.apply_diff(back.into())?)
}

/// A step along a sequence, from one version of it to another: the characters of a
/// text or the items of a list.
enum Step<T> {
    Retain(usize),
    Insert(Vec<T>),
    Delete(usize),
}

fn text_step(d: &TextDelta) -> Step<char> {
    match d {
        TextDelta::Insert { insert, .. } => Step::Insert(insert.chars().collect()),
        TextDelta::Delete { delete } => Step::Delete(*delete),
        TextDelta::Retain { retain, .. } => Step::Retain(*retain),
    }
}

fn text_delta(s: Step<char>) -> TextDelta {
    match s {
        Step::Insert(chars) => TextDelta::Insert { insert: chars.into_iter().collect(), attributes: None },
        Step::Delete(delete) => TextDelta::Delete { delete },
        Step::Retain(retain) => TextDelta::Retain { retain, attributes: None },
    }
}

/// `None` if it puts in an object or an array.
fn list_step(d: &ListDiffItem) -> Option<Step<LoroValue>> {
    Some(match d {
        ListDiffItem::Insert { insert, .. } => {
            let items = insert.iter().map(|v| match v {
                ValueOrContainer::Value(v) => Some(v.clone()),
                ValueOrContainer::Container(_) => None,
            });
            Step::Insert(items.collect::<Option<_>>()?)
        }
        ListDiffItem::Delete { delete } => Step::Delete(*delete),
        ListDiffItem::Retain { retain } => Step::Retain(*retain),
    })
}

fn list_delta(s: Step<LoroValue>) -> ListDiffItem {
    match s {
        Step::Insert(items) => ListDiffItem::Insert {
            insert: items.into_iter().map(ValueOrContainer::Value).collect(),
            is_move: false,
        },
        Step::Delete(delete) => ListDiffItem::Delete { delete },
        Step::Retain(retain) => ListDiffItem::Retain { retain },
    }
}

/// The edits that made a sequence what it is `now`, from `delta`, which takes them
/// back. Items taken out and put back as they were (undone and redone) aren't edits:
/// what was beside them still is.
fn edits_since<T: Clone + PartialEq>(delta: impl IntoIterator<Item = Step<T>>, now: &[T]) -> Vec<Step<T>> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut steps = delta.into_iter().peekable();
    // Each stretch that was `old` and is now the `new` items at `at`.
    while steps.peek().is_some() {
        let (mut old, mut new, mut kept) = (Vec::new(), 0, 0);
        for step in steps.by_ref() {
            match step {
                Step::Insert(items) => old.extend(items),
                Step::Delete(n) => new += n,
                Step::Retain(n) => {
                    kept = n;
                    break;
                }
            }
        }
        // One that isn't shown any more needn't match: nothing to move.
        let Some(put) = now.get(at..at + new) else { return Vec::new() };
        let start = old.iter().zip(put).take_while(|(a, b)| a == b).count();
        let end =
            old[start..].iter().rev().zip(put[start..].iter().rev()).take_while(|(a, b)| a == b).count();
        let insert = put[start..new - end].to_vec();
        let delete = old.len() - start - end;
        if start > 0 {
            out.push(Step::Retain(start));
        }
        if !insert.is_empty() {
            out.push(Step::Insert(insert));
        }
        if delete > 0 {
            out.push(Step::Delete(delete));
        }
        if end + kept > 0 {
            out.push(Step::Retain(end + kept));
        }
        at += new + kept;
    }
    out
}

/// One field that differs between two versions of a document. Objects are compared
/// field by field; arrays and scalars as whole values.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldChange {
    pub path: String,
    /// `None` when the field didn't exist in the first version.
    pub before: Option<Value>,
    /// `None` when it doesn't exist in the second.
    pub after: Option<Value>,
}

impl Store {
    /// What changed in document `id` from just after change set `from` to just after
    /// change set `to` (0 for `from` means before it was created).
    pub fn diff(&self, id: &str, from: i64, to: i64) -> Result<Vec<FieldChange>> {
        let before = if from == 0 { Map::new() } else { self.at(id, from)? };
        let after = self.at(id, to)?;
        let mut out = Vec::new();
        diff_maps(&before, &after, "", &mut out);
        Ok(out)
    }
}

fn diff_maps(a: &Map<String, Value>, b: &Map<String, Value>, at: &str, out: &mut Vec<FieldChange>) {
    let path = |k: &str| if at.is_empty() { k.to_owned() } else { format!("{at}.{k}") };
    let mut keys: Vec<&String> = a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))).collect();
    keys.sort();
    for k in keys {
        match (a.get(k), b.get(k)) {
            (Some(Value::Object(x)), Some(Value::Object(y))) => diff_maps(x, y, &path(k), out),
            (x, y) if x != y => {
                out.push(FieldChange { path: path(k), before: x.cloned(), after: y.cloned() })
            }
            _ => {}
        }
    }
}
