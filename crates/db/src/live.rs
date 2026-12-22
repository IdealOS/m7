//! Live queries: queries whose results are kept up to date as documents change.
//!
//! [`Watches`] holds each live query with the result it last reported. After
//! writes, [`Watches::refresh`] asks the store which documents have new versions
//! since it last looked, re-runs the queries those changes could affect, and
//! reports a [`WatchEvent::Diff`] for each whose result changed. Versions are
//! followed by `doc_versions.seq`, the order they were written in, not by change
//! set: an import's documents join its first change set, which may not be the
//! newest by then. Calling `refresh` once after
//! a batch of writes, rather than after each, folds them into one diff per query.
//!
//! A change can only affect a query's result if the changed document was in the
//! last result or matches the filter now: otherwise it was outside the result
//! before and still is. "Matches now" is the query's own SQL restricted to the
//! changed rows ([`crate::query::compile_probe`]), a few primary-key lookups
//! instead of a scan, with exactly the query's semantics. A query with an offset
//! always re-runs, since removing a document before its window shifts it.
//!
//! Re-running costs as much as the whole result, though, and most changes leave
//! every document where it was: an email read, one of Mail's 10,000 threads
//! archived. Those are patched into the last result instead ([`Watch::patch`]),
//! reading only the documents that changed.

use std::collections::{BTreeSet, HashMap, HashSet};

use protocol::db::{DEFAULT_QUERY_LIMIT, Doc, Query, WatchEvent};
use serde_json::{Map, Value};

use crate::{Result, Store};

/// The documents of one type that changed: their row numbers and ids.
pub type Changed = (Vec<i64>, HashSet<String>);

/// One live query and the result it last reported.
struct Watch {
    query: Query,
    last: Vec<Doc>,
}

/// The most changed documents a result is patched for; more, and it re-runs.
const MAX_PATCHED: usize = 200;

impl Watch {
    /// Bring the result in line with the changed documents without re-running the
    /// query: the diff to report (`Some(None)`: nothing to). `None` if it has to
    /// re-run, as a document may have joined the result or moved within it, or one
    /// past the limit may have moved up into it.
    fn patch(
        &mut self,
        store: &Store,
        (rows, ids): &Changed,
        as_of: Option<i64>,
    ) -> Option<Option<WatchEvent>> {
        let q = &self.query;
        if q.offset.unwrap_or(0) > 0 || rows.len() > MAX_PATCHED || !order_shows(q) {
            return None;
        }
        // If this fails, re-running reports the error.
        let mut matching: HashMap<String, Doc> =
            store.matching(q, rows).ok()?.into_iter().map(|d| (d.id.clone(), d)).collect();
        // Each changed document in the result, and what it is now (none: it left).
        let mut now = Vec::new();
        for (at, was) in self.last.iter().enumerate().filter(|(_, d)| ids.contains(&d.id)) {
            let doc = matching.remove(&was.id);
            if doc.as_ref().is_some_and(|d| !same_place(q, was, d)) {
                return None;
            }
            now.push((at, doc));
        }
        let full = self.last.len() >= q.limit.unwrap_or(DEFAULT_QUERY_LIMIT) as usize;
        if !matching.is_empty() || (full && now.iter().any(|(_, d)| d.is_none())) {
            return None;
        }
        let (mut changed, mut gone) = (Vec::new(), HashSet::new());
        for (at, doc) in now {
            match doc {
                Some(d) if d != self.last[at] => {
                    changed.push(d.clone());
                    self.last[at] = d;
                }
                Some(_) => {}
                None => {
                    gone.insert(at);
                }
            }
        }
        let mut removed = Vec::new();
        if !gone.is_empty() {
            let mut at = 0;
            self.last.retain(|d| {
                let goes = gone.contains(&at);
                at += 1;
                if goes {
                    removed.push(d.id.clone());
                }
                !goes
            });
        }
        if changed.is_empty() && removed.is_empty() {
            return Some(None);
        }
        Some(Some(WatchEvent::Diff { as_of, added: Vec::new(), changed, removed, order: None, more: false }))
    }
}

/// Whether what `q` orders by can be read from its documents: `$updated` changes
/// with every write, and a field it doesn't ask for isn't there.
fn order_shows(q: &Query) -> bool {
    q.order_by.iter().all(|key| match key.0.as_str() {
        "$created" => true,
        "$updated" => false,
        field => q.fields.is_empty() || q.fields.iter().any(|f| Some(f.as_str()) == field.split('.').next()),
    })
}

/// Whether `q` orders two versions of a document alike (ties go by row number,
/// which stays). Lists and objects, which it orders as text, count as different.
fn same_place(q: &Query, a: &Doc, b: &Doc) -> bool {
    q.order_by.iter().filter(|key| !key.0.starts_with('$')).all(|key| {
        let (a, b) = (field(&a.data, &key.0), field(&b.data, &key.0));
        a == b && !matches!(a, Some(Value::Array(_) | Value::Object(_)))
    })
}

/// The value at field path `path` (`from.name`, `items.0`).
fn field<'a>(data: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let first = data.get(parts.next()?)?;
    parts.try_fold(first, |v, part| match v {
        Value::Array(items) => items.get(part.parse::<usize>().ok()?),
        v => v.get(part),
    })
}

/// Live queries, keyed by whatever the caller uses to tell them apart (dbd uses
/// the bus id of the `watch` request).
pub struct Watches {
    watches: HashMap<u64, Watch>,
    /// The newest version (`doc_versions.seq`) `refresh` has looked at.
    seen: i64,
    /// Live queries refresh has considered, and how many of those it re-ran.
    checked: u64,
    reran: u64,
}

impl Watches {
    /// No live queries yet; changes already in `store` are taken as seen.
    pub fn new(store: &Store) -> Result<Watches> {
        Ok(Watches { watches: HashMap::new(), seen: store.newest_version()?, checked: 0, reran: 0 })
    }

    pub fn len(&self) -> usize {
        self.watches.len()
    }

    pub fn is_empty(&self) -> bool {
        self.watches.is_empty()
    }

    /// Start live query `key`, returning its first part: the whole result. A bad
    /// query is refused (and not added).
    pub fn add(&mut self, store: &Store, key: u64, query: Query) -> Result<WatchEvent> {
        let docs = store.query(&query)?;
        let as_of = Some(store.newest_change_set()?);
        self.watches.insert(key, Watch { query, last: docs.clone() });
        Ok(WatchEvent::Initial { docs, as_of, more: false })
    }

    /// How many times a refresh considered a live query on a changed type, and how
    /// many of those it re-ran (the rest were patched or unaffected).
    pub fn stats(&self) -> (u64, u64) {
        (self.checked, self.reran)
    }

    pub fn contains(&self, key: u64) -> bool {
        self.watches.contains_key(&key)
    }

    /// Give running live queries new queries (an app's access changed), and
    /// return a diff for each whose result changed as a result.
    pub fn requery(&mut self, store: &Store, queries: Vec<(u64, Query)>) -> Vec<(u64, Result<WatchEvent>)> {
        let mut keys = Vec::new();
        for (key, query) in queries {
            if let Some(w) = self.watches.get_mut(&key) {
                w.query = query;
                keys.push(key);
            }
        }
        self.rerun(store, keys)
    }

    /// Stop live query `key`. Returns whether it was running.
    pub fn remove(&mut self, key: u64) -> bool {
        self.watches.remove(&key).is_some()
    }

    /// Bring the live queries that changes since the last refresh could affect up
    /// to date, and return a diff for each whose result changed. A query that fails is
    /// stopped and returned with its error.
    pub fn refresh(&mut self, store: &Store) -> Result<Vec<(u64, Result<WatchEvent>)>> {
        let newest = store.newest_version()?;
        if newest == self.seen || self.watches.is_empty() {
            self.seen = newest;
            return Ok(Vec::new());
        }
        let changed = store.docs_changed_between(self.seen, newest)?;
        self.seen = newest;
        let as_of = store.newest_change_set().ok();
        let (mut keys, mut out) = (Vec::new(), Vec::new());
        for (&key, w) in &mut self.watches {
            let Some(these) = changed.get(&w.query.doc_type) else { continue };
            self.checked += 1;
            if let Some(event) = w.patch(store, these, as_of) {
                out.extend(event.map(|e| (key, Ok(e))));
                continue;
            }
            let (rows, ids) = these;
            let affected = w.query.offset.unwrap_or(0) > 0
                || w.last.iter().any(|d| ids.contains(&d.id))
                // If the probe fails, re-run: that reports the error.
                || store.any_match(&w.query, rows).unwrap_or(true);
            if affected {
                keys.push(key);
            }
        }
        self.reran += keys.len() as u64;
        out.extend(self.rerun(store, keys));
        out.sort_unstable_by_key(|(key, _)| *key); // deterministic order for tests
        Ok(out)
    }

    /// Re-run every live query, as after a restore replaced the database under
    /// them, and take everything now in the store as seen.
    pub fn reset(&mut self, store: &Store) -> Result<Vec<(u64, Result<WatchEvent>)>> {
        self.seen = store.newest_version()?;
        let keys = self.watches.keys().copied().collect();
        Ok(self.rerun(store, keys))
    }

    /// Re-run the live queries that showed any of `ids`, which were erased (see
    /// [`crate::erase()`]), and return a diff for each. [`Watches::refresh`] doesn't
    /// hear of those: it follows versions, and theirs are gone.
    pub fn erased(&mut self, store: &Store, ids: &[String]) -> Vec<(u64, Result<WatchEvent>)> {
        let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let shows = |w: &Watch| {
            // With an offset, one before its window would shift it.
            w.query.offset.unwrap_or(0) > 0 || w.last.iter().any(|d| ids.contains(d.id.as_str()))
        };
        let keys = self.watches.iter().filter(|(_, w)| shows(w)).map(|(&key, _)| key).collect();
        self.rerun(store, keys)
    }

    fn rerun(&mut self, store: &Store, mut keys: Vec<u64>) -> Vec<(u64, Result<WatchEvent>)> {
        keys.sort_unstable(); // deterministic order for tests
        // Every result below is as of now: writes wait their turn behind this.
        let as_of = store.newest_change_set().ok();
        let mut out = Vec::new();
        for key in keys {
            let watch = self.watches.get_mut(&key).expect("listed above");
            match store.query(&watch.query) {
                Ok(docs) => {
                    if let Some(event) = diff(&watch.last, &docs, as_of) {
                        watch.last = docs;
                        out.push((key, Ok(event)));
                    }
                }
                Err(e) => {
                    self.watches.remove(&key);
                    out.push((key, Err(e)));
                }
            }
        }
        out
    }
}

/// What changed from result `old` to result `new` (which reflects change sets up
/// to `as_of`), or `None` if nothing did.
pub fn diff(old: &[Doc], new: &[Doc], as_of: Option<i64>) -> Option<WatchEvent> {
    let before: HashMap<&str, &Doc> = old.iter().map(|d| (d.id.as_str(), d)).collect();
    let now: HashSet<&str> = new.iter().map(|d| d.id.as_str()).collect();
    let removed: Vec<String> =
        old.iter().filter(|d| !now.contains(d.id.as_str())).map(|d| d.id.clone()).collect();
    let mut added = Vec::new();
    let mut changed = Vec::new();
    for doc in new {
        match before.get(doc.id.as_str()) {
            None => added.push(doc.clone()),
            Some(was) if *was != doc => changed.push(doc.clone()),
            Some(_) => {}
        }
    }
    let kept = old.iter().map(|d| d.id.as_str()).filter(|id| now.contains(id));
    let order =
        (!kept.eq(new.iter().map(|d| d.id.as_str()))).then(|| new.iter().map(|d| d.id.clone()).collect());
    if added.is_empty() && changed.is_empty() && removed.is_empty() && order.is_none() {
        return None;
    }
    Some(WatchEvent::Diff { as_of, added, changed, removed, order, more: false })
}

impl Store {
    /// The id of the newest change set, or 0 if there are none.
    pub fn newest_change_set(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT IFNULL(MAX(id), 0) FROM change_sets", [], |r| r.get(0))?)
    }

    /// The newest version written (`doc_versions.seq`), or 0 if there are none.
    pub fn newest_version(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = 'version_seq'", [], |r| r.get(0))?)
    }

    /// The documents with versions written after version `after`, up to and
    /// including `upto` (see [`Store::newest_version`]), by type: their row
    /// numbers and ids.
    pub fn docs_changed_between(&self, after: i64, upto: i64) -> Result<HashMap<String, Changed>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT d.type, d.doc, d.id FROM doc_versions v JOIN documents d ON d.doc = v.doc
             WHERE v.seq > ?1 AND v.seq <= ?2",
        )?;
        let mut out: HashMap<String, Changed> = HashMap::new();
        let rows = stmt.query_map([after, upto], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)))?;
        for row in rows {
            let (doc_type, doc, id) = row?;
            let entry = out.entry(doc_type).or_default();
            entry.0.push(doc);
            entry.1.insert(id);
        }
        Ok(out)
    }

    /// Whether any of documents `rows` matches `q`'s type and filter now.
    pub fn any_match(&self, q: &Query, rows: &[i64]) -> Result<bool> {
        let probe = crate::query::compile_probe(q, rows)?;
        let mut stmt = self.conn.prepare_cached(&probe.sql)?;
        Ok(stmt.exists(rusqlite::params_from_iter(&probe.params))?)
    }

    /// Which of documents `rows` match `q`'s type and filter now, as `q` gives them,
    /// in no order.
    fn matching(&self, q: &Query, rows: &[i64]) -> Result<Vec<Doc>> {
        self.read_docs(&crate::query::compile_matching(q, rows)?, &q.fields)
    }

    /// The types of documents with versions written after version `after`, up to
    /// and including `upto`.
    pub fn types_changed_between(&self, after: i64, upto: i64) -> Result<BTreeSet<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT d.type FROM doc_versions v JOIN documents d ON d.doc = v.doc
             WHERE v.seq > ?1 AND v.seq <= ?2",
        )?;
        let types = stmt.query_map([after, upto], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(types)
    }
}
