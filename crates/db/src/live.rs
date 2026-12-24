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
//! No live query keeps its documents: only a [`Seen`] of each, enough to tell what
//! changed. The parts it sends are made as the documents are read, a few at a time
//! ([`Parts`]). Kept parsed, one following 500 whole emails held about 280 MB.
//!
//! Re-running costs as much as the whole result, though, and most changes leave
//! every document where it was: an email read, one of Mail's 10,000 threads
//! archived. Those are patched into the last result instead ([`Watch::patch`]),
//! reading only the documents that changed.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use protocol::db::{DEFAULT_QUERY_LIMIT, Query};

use crate::text::TextDoc;
use crate::{Result, Store};

/// The documents of one type that changed: their row numbers and ids.
pub type Changed = (Vec<i64>, HashSet<String>);

/// About how many bytes of documents one part of a live query holds, well inside the
/// bus's [`MAX_FRAME_BYTES`](protocol::bus::MAX_FRAME_BYTES) with the message around
/// them; one bigger than that goes alone. A mailbox's 10,000 threads are about 6 MB.
pub const PART_BYTES: usize = protocol::bus::MAX_FRAME_BYTES as usize / 4;

/// Takes what live queries have to say as it's made: the key of one, and the JSON of
/// a [`WatchEvent`](protocol::db::WatchEvent), or the error that ended it.
pub type Emit<'a> = &'a mut dyn FnMut(u64, Result<String>);

/// What a live query remembers of a document in its result.
struct Seen {
    id: String,
    /// Where it stands in the order ([`TextDoc::place`]).
    place: Option<u64>,
    /// Tells one version of it from another.
    print: u64,
}

impl Seen {
    /// `json` is `doc`'s.
    fn of(q: &Query, doc: &TextDoc, json: &str) -> Seen {
        let mut h = DefaultHasher::new();
        json.hash(&mut h);
        Seen { id: doc.id.to_owned(), place: doc.place(q), print: h.finish() }
    }
}

/// One live query and the result it last reported.
struct Watch {
    query: Query,
    last: Vec<Seen>,
}

/// The most changed documents a result is patched for; more, and it re-runs.
const MAX_PATCHED: usize = 200;

/// Sends one result or change as events of about `most` bytes of documents each,
/// every one but the last marked `more`. An initial result is an `Initial` of the
/// first documents and `Diff`s adding the rest. Only a change's last `Diff` has its
/// `removed` and `order`, which are known once all of it has been read. Ids aren't
/// counted: a full `order` of 10,000 is about 400 KB.
struct Parts<'a, 'b> {
    key: u64,
    as_of: Option<i64>,
    /// The next part is an `Initial`.
    initial: bool,
    most: usize,
    /// Documents waiting to be sent, as the insides of JSON lists.
    added: String,
    changed: String,
    emit: &'a mut (dyn FnMut(u64, Result<String>) + 'b),
}

impl Parts<'_, '_> {
    fn add(&mut self, json: &str) {
        self.make_room(json);
        push(&mut self.added, json);
    }

    fn change(&mut self, json: &str) {
        self.make_room(json);
        push(&mut self.changed, json);
    }

    fn make_room(&mut self, json: &str) {
        let used = self.added.len() + self.changed.len();
        if used > 0 && used + json.len() > self.most {
            self.send("[]", None, true);
        }
    }

    /// Send what's left. Of a change that changed nothing, there's nothing to send.
    fn finish(mut self, removed: &[String], order: Option<&[&str]>) {
        if self.initial
            || !(self.added.is_empty() && self.changed.is_empty() && removed.is_empty() && order.is_none())
        {
            let removed = serde_json::to_string(removed).expect("strings serialize");
            let order = order.map(|o| serde_json::to_string(o).expect("strings serialize"));
            self.send(&removed, order, false);
        }
    }

    fn send(&mut self, removed: &str, order: Option<String>, more: bool) {
        let (added, changed) = (std::mem::take(&mut self.added), std::mem::take(&mut self.changed));
        let mut json = if std::mem::take(&mut self.initial) {
            format!(r#"{{"kind":"initial","docs":[{added}]"#)
        } else {
            format!(r#"{{"kind":"diff","added":[{added}],"changed":[{changed}],"removed":{removed}"#)
        };
        if let Some(order) = order {
            json.push_str(&format!(r#","order":{order}"#));
        }
        if let Some(as_of) = self.as_of {
            json.push_str(&format!(r#","as_of":{as_of}"#));
        }
        json.push_str(if more { r#","more":true}"# } else { "}" });
        (self.emit)(self.key, Ok(json));
    }
}

fn push(list: &mut String, json: &str) {
    if !list.is_empty() {
        list.push(',');
    }
    list.push_str(json);
}

impl Watch {
    /// Bring the result in line with the changed documents without re-running the
    /// query, sending the difference if there is one. False, with nothing sent, if it
    /// has to re-run: a document may have joined the result or moved within it, or one
    /// past the limit may have moved up into it, or they're too big to hold at once.
    fn patch(&mut self, store: &Store, (rows, ids): &Changed, mut parts: Parts) -> bool {
        let q = &self.query;
        if q.offset.unwrap_or(0) > 0 || rows.len() > MAX_PATCHED || !order_shows(q) {
            return false;
        }
        let mut matching: HashMap<String, (Seen, String)> = HashMap::new();
        let mut bytes = 0;
        let read = store.matching(q, rows).and_then(|rows| {
            store.each_text_of(&rows, &q.fields, |doc| {
                let json = doc.json();
                bytes += json.len();
                if bytes > parts.most {
                    return Err(crate::Error::TooBig { most: parts.most });
                }
                let seen = Seen::of(q, &doc, &json);
                matching.insert(seen.id.clone(), (seen, json));
                Ok(())
            })
        });
        // If it failed, re-running reports the error.
        if read.is_err() {
            return false;
        }
        // Each changed document in the result, and what it is now (none: it left).
        let mut now = Vec::new();
        for (at, was) in self.last.iter().enumerate().filter(|(_, d)| ids.contains(&d.id)) {
            let doc = matching.remove(&was.id);
            if doc.as_ref().is_some_and(|(d, _)| d.place.is_none() || d.place != was.place) {
                return false;
            }
            now.push((at, doc));
        }
        let full = self.last.len() >= q.limit.unwrap_or(DEFAULT_QUERY_LIMIT) as usize;
        if !matching.is_empty() || (full && now.iter().any(|(_, d)| d.is_none())) {
            return false;
        }
        let mut gone = HashSet::new();
        for (at, doc) in now {
            match doc {
                Some((d, json)) if d.print != self.last[at].print => {
                    parts.change(&json);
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
        parts.finish(&removed, None);
        true
    }

    /// Run the query, and send how its result differs from the last one (or all of it,
    /// if `parts` start with an `Initial`).
    fn run(&mut self, store: &Store, mut parts: Parts) -> Result<()> {
        let before: HashMap<&str, u64> = self.last.iter().map(|d| (d.id.as_str(), d.print)).collect();
        let starts = parts.initial;
        let mut now = Vec::new();
        store.each_text(&self.query, |doc| {
            let json = doc.json();
            let seen = Seen::of(&self.query, &doc, &json);
            match before.get(doc.id) {
                None => parts.add(&json),
                Some(print) if *print != seen.print => parts.change(&json),
                Some(_) => {}
            }
            now.push(seen);
            Ok(())
        })?;
        let ids: HashSet<&str> = now.iter().map(|d| d.id.as_str()).collect();
        let removed: Vec<String> =
            self.last.iter().filter(|d| !ids.contains(d.id.as_str())).map(|d| d.id.clone()).collect();
        let kept = self.last.iter().map(|d| d.id.as_str()).filter(|id| ids.contains(id));
        let order: Vec<&str> = now.iter().map(|d| d.id.as_str()).collect();
        // An `Initial` is in order already.
        let moved = !starts && !kept.eq(order.iter().copied());
        parts.finish(&removed, moved.then_some(&order[..]));
        self.last = now;
        Ok(())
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

/// Live queries, keyed by whatever the caller uses to tell them apart (dbd uses
/// the bus id of the `watch` request).
pub struct Watches {
    watches: HashMap<u64, Watch>,
    /// The newest version (`doc_versions.seq`) `refresh` has looked at.
    seen: i64,
    /// Live queries refresh has considered, and how many of those it re-ran.
    checked: u64,
    reran: u64,
    part_bytes: usize,
}

impl Watches {
    /// No live queries yet; changes already in `store` are taken as seen.
    pub fn new(store: &Store) -> Result<Watches> {
        Watches::with_part_bytes(store, PART_BYTES)
    }

    /// [`Watches::new`] with parts of about `part_bytes`, not [`PART_BYTES`].
    pub fn with_part_bytes(store: &Store, part_bytes: usize) -> Result<Watches> {
        let seen = store.newest_version()?;
        Ok(Watches { watches: HashMap::new(), seen, checked: 0, reran: 0, part_bytes })
    }

    pub fn len(&self) -> usize {
        self.watches.len()
    }

    pub fn is_empty(&self) -> bool {
        self.watches.is_empty()
    }

    /// Start live query `key`, sending the whole result. A query that fails is
    /// refused (and not added); if that's while reading, some of its parts may have
    /// been sent.
    pub fn add(&mut self, store: &Store, key: u64, query: Query, emit: Emit) -> Result<()> {
        let as_of = Some(store.newest_change_set()?);
        let mut watch = Watch { query, last: Vec::new() };
        let mut parts = parts(key, as_of, self.part_bytes, emit);
        parts.initial = true;
        watch.run(store, parts)?;
        self.watches.insert(key, watch);
        Ok(())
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
    /// send a diff for each whose result changed as a result.
    pub fn requery(&mut self, store: &Store, queries: Vec<(u64, Query)>, emit: Emit) {
        let mut keys = Vec::new();
        for (key, query) in queries {
            if let Some(w) = self.watches.get_mut(&key) {
                w.query = query;
                keys.push(key);
            }
        }
        self.rerun(store, keys, emit);
    }

    /// Stop live query `key`. Returns whether it was running.
    pub fn remove(&mut self, key: u64) -> bool {
        self.watches.remove(&key).is_some()
    }

    /// Bring the live queries that changes since the last refresh could affect up
    /// to date, and send a diff for each whose result changed. A query that fails is
    /// stopped and its error sent.
    pub fn refresh(&mut self, store: &Store, emit: Emit) -> Result<()> {
        let newest = store.newest_version()?;
        if newest == self.seen || self.watches.is_empty() {
            self.seen = newest;
            return Ok(());
        }
        let changed = store.docs_changed_between(self.seen, newest)?;
        self.seen = newest;
        let as_of = store.newest_change_set().ok();
        let mut keys = Vec::new();
        for key in sorted(self.watches.keys().copied()) {
            let w = self.watches.get_mut(&key).expect("listed above");
            let Some(these) = changed.get(&w.query.doc_type) else { continue };
            self.checked += 1;
            if w.patch(store, these, parts(key, as_of, self.part_bytes, emit)) {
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
        self.rerun(store, keys, emit);
        Ok(())
    }

    /// Re-run every live query, as after a restore replaced the database under
    /// them, and take everything now in the store as seen.
    pub fn reset(&mut self, store: &Store, emit: Emit) -> Result<()> {
        self.seen = store.newest_version()?;
        let keys = self.watches.keys().copied().collect();
        self.rerun(store, keys, emit);
        Ok(())
    }

    /// Re-run the live queries that showed any of `ids`, which were erased (see
    /// [`crate::erase()`]), and send a diff for each. [`Watches::refresh`] doesn't
    /// hear of those: it follows versions, and theirs are gone.
    pub fn erased(&mut self, store: &Store, ids: &[String], emit: Emit) {
        let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let shows = |w: &Watch| {
            // With an offset, one before its window would shift it.
            w.query.offset.unwrap_or(0) > 0 || w.last.iter().any(|d| ids.contains(d.id.as_str()))
        };
        let keys = self.watches.iter().filter(|(_, w)| shows(w)).map(|(&key, _)| key).collect();
        self.rerun(store, keys, emit);
    }

    fn rerun(&mut self, store: &Store, keys: Vec<u64>, emit: Emit) {
        // Every result below is as of now: writes wait their turn behind this.
        let as_of = store.newest_change_set().ok();
        for key in sorted(keys) {
            let watch = self.watches.get_mut(&key).expect("listed above");
            if let Err(e) = watch.run(store, parts(key, as_of, self.part_bytes, emit)) {
                self.watches.remove(&key);
                emit(key, Err(e));
            }
        }
    }
}

fn parts<'a, 'b>(
    key: u64,
    as_of: Option<i64>,
    most: usize,
    emit: &'a mut (dyn FnMut(u64, Result<String>) + 'b),
) -> Parts<'a, 'b> {
    Parts { key, as_of, initial: false, most, added: String::new(), changed: String::new(), emit }
}

/// In the same order each time, for tests.
fn sorted(keys: impl IntoIterator<Item = u64>) -> Vec<u64> {
    let mut keys: Vec<u64> = keys.into_iter().collect();
    keys.sort_unstable();
    keys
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

    /// Which of documents `rows` match `q`'s type and filter now, in no order.
    fn matching(&self, q: &Query, rows: &[i64]) -> Result<Vec<i64>> {
        let c = crate::query::compile_matching(q, rows)?;
        let mut stmt = self.conn.prepare_cached(&c.sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(&c.params), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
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
