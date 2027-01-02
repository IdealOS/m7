//! Keeping the documents in step with Gmail, both ways.
//!
//! From Gmail: a full sync stores every label, then the inbox, then the newest
//! of the rest, showing each batch as it goes and fetching at a steady pace
//! ([`FETCH_GAP`]); after it, Gmail's history says what changed since, message
//! by message. Each email
//! is one `Email` (found again by its `gmailId`), each conversation one
//! `Thread` summed up from its emails, and the account one `MailAccount`
//! holding the history id the documents are up to date with, and what maild is
//! doing (`syncing`, `progress`, `error`, `signedOut`). Nothing is written that
//! wouldn't change, so a quiet mailbox adds nothing to the database's history.
//!
//! To Gmail ([`Engine::push`]): apps change mail by changing documents. An
//! email whose `labels` an app changed is marked `pending`; maild tells Gmail
//! the difference from `gmailLabels` (what Gmail last said) and clears the mark.
//! Gmail's own changes meanwhile are merged: the app's pending changes are made
//! again on top of them. An `Email` an app makes with `outbox` set is sent, and
//! becomes Gmail's copy of what was sent; one Gmail refuses gets `sendError`.
//! So the apps need only the database, and changes made with no network reach
//! Gmail once it's back.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use protocol::db::{Direction, Doc, OrderBy, Query};
use protocol::mail::{BACKFILL_BATCH, DEFAULT_KEEP_DAYS, FULL_SYNC_MESSAGES, PRUNE_BATCH, Progress};
use serde_json::{Map, Value, json};

use crate::docs::{Docs, replacing};
use crate::gmail::{self, Brief, Change, Gmail};
use crate::message::{self, Answering, Outgoing};

pub const EMAIL: &str = "Email";
pub const THREAD: &str = "Thread";
pub const LABEL: &str = "Label";
pub const ACCOUNT: &str = "MailAccount";
/// An email's field naming the document each attachment was opened as, by
/// its index: `{"0": "<Document id>"}`. maild's own, kept across syncs.
pub const ATTACHMENT_DOCS: &str = "attachmentDocs";

/// An email's fields for knowing what's stored and merging labels: what bulk
/// queries ask for, since whole emails (up to 512 KB of text and HTML each) would
/// overflow a bus message (4 MiB).
const LABEL_FIELDS: &[&str] = &["gmailId", "threadId", "date", "subject", "labels", "gmailLabels", "pending"];
/// An email's fields a `Thread` is summed up from.
const THREAD_FIELDS: &[&str] = &["threadId", "subject", "snippet", "from", "date", "labels", "attachments"];

/// The least time between two messages fetched from Gmail: two a second, so
/// a full sync of [`FULL_SYNC_MESSAGES`] takes about 17 minutes and a backfill
/// batch about 50 seconds.
pub const FETCH_GAP: Duration = Duration::from_millis(500);

/// The least time between two counts of the mail stored ([`Engine::note_stored`]),
/// in milliseconds. Counting reads every email's rows: about 600 MB, 3 s with the
/// Pi's 114,000 emails in the page cache, far longer from the SD card, and dbd
/// answers nothing else meanwhile. Syncs come every minute; the count needn't.
pub const STORED_EVERY_MS: i64 = 15 * 60 * 1000;

/// How many messages a full sync fetches between showing them: summing up
/// their threads and noting its progress.
const SHOW_EVERY: usize = 20;

/// The most emails [`Engine::read_old_invites`] looks at.
const OLD_INVITES: u32 = 500;

/// The most bytes of one inline picture kept, and of all of a message's.
const INLINE_BYTES: usize = 4 << 20;
const INLINE_TOTAL: usize = 16 << 20;

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Gmail(gmail::Error),
    Docs(String),
    NotFound(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Gmail(e) => e.fmt(f),
            Error::Docs(e) => f.write_str(e),
            Error::NotFound(id) => write!(f, "no email or thread {id}"),
        }
    }
}

impl From<String> for Error {
    fn from(e: String) -> Error {
        Error::Docs(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Now, in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn query(doc_type: &str, filter: Value) -> Query {
    Query { filter: filter.as_object().cloned().unwrap_or_default(), ..Query::all(doc_type) }
}

fn text<'a>(doc: &'a Doc, key: &str) -> Option<&'a str> {
    doc.data.get(key).and_then(Value::as_str)
}

fn strings(doc: &Doc, key: &str) -> Vec<String> {
    doc.data
        .get(key)
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

fn labels_of(doc: &Doc) -> Vec<String> {
    strings(doc, "labels")
}

/// What Gmail last said an email's labels are (its labels, for one stored
/// before maild kept them apart).
fn gmail_labels_of(doc: &Doc) -> Vec<String> {
    if doc.data.contains_key("gmailLabels") { strings(doc, "gmailLabels") } else { labels_of(doc) }
}

fn is_true(doc: &Doc, key: &str) -> bool {
    doc.data.get(key) == Some(&Value::Bool(true))
}

/// The labels in `a` that aren't in `b`, sorted.
fn minus(a: &[String], b: &[String]) -> Vec<String> {
    let mut out: Vec<String> = a.iter().filter(|x| !b.contains(x)).cloned().collect();
    out.sort();
    out.dedup();
    out
}

/// What an email's labels become when Gmail says they're `gmail`: Gmail's,
/// with the app's changes not yet told to Gmail (from its `gmailLabels` to its
/// `labels`, while `pending`) made again on top; and whether some still are.
pub fn merged(doc: Option<&Doc>, gmail: &[String]) -> (Vec<String>, bool) {
    let Some(doc) = doc.filter(|d| is_true(d, "pending")) else { return (gmail.to_vec(), false) };
    let (base, want) = (gmail_labels_of(doc), labels_of(doc));
    let (add, remove) = (minus(&want, &base), minus(&base, &want));
    let mut labels: Vec<String> = gmail.iter().filter(|l| !remove.contains(l)).cloned().collect();
    for l in add {
        if !labels.contains(&l) {
            labels.push(l);
        }
    }
    let pending = !minus(&labels, gmail).is_empty() || !minus(gmail, &labels).is_empty();
    (labels, pending)
}

/// The fields of an email that follow from its labels and Gmail's.
fn label_fields(labels: &[String], gmail: &[String], pending: bool) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("labels".into(), labels.into());
    m.insert("gmailLabels".into(), gmail.into());
    m.insert("read".into(), (!labels.iter().any(|l| l == "UNREAD")).into());
    m.insert("pending".into(), if pending { true.into() } else { Value::Null });
    m
}

/// Of `fields`, the ones `doc` doesn't already have (null for one it lacks
/// counts as had): a patch, empty if nothing would change.
fn changes(doc: &Doc, fields: Map<String, Value>) -> Map<String, Value> {
    fields.into_iter().filter(|(k, v)| doc.data.get(k).unwrap_or(&Value::Null) != v).collect()
}

/// A `Thread`'s data from its emails (any order).
pub fn thread_data(thread_id: &str, emails: &[Doc]) -> Map<String, Value> {
    let mut emails: Vec<&Doc> = emails.iter().collect();
    emails.sort_by_key(|e| e.data.get("date").and_then(Value::as_i64).unwrap_or(0));
    let mut from: Vec<Value> = Vec::new();
    let mut labels = BTreeSet::new();
    let mut unread = 0;
    let mut attachments = false;
    for e in &emails {
        if let Some(a) = e.data.get("from")
            && from.len() < 10
            && !from.iter().any(|f| f.get("address") == a.get("address"))
        {
            from.push(a.clone());
        }
        let l = labels_of(e);
        unread += usize::from(l.iter().any(|x| x == "UNREAD"));
        labels.extend(l);
        attachments |= e.data.get("attachments").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    }
    let first = emails.first();
    let last = emails.last();
    let mut data = Map::new();
    data.insert("threadId".into(), thread_id.into());
    if let Some(s) = first.and_then(|e| text(e, "subject")) {
        data.insert("subject".into(), s.into());
    }
    if let Some(s) = last.and_then(|e| text(e, "snippet")) {
        data.insert("snippet".into(), s.into());
    }
    data.insert("from".into(), from.into());
    data.insert("date".into(), last.and_then(|e| e.data.get("date").cloned()).unwrap_or(0.into()));
    data.insert("count".into(), emails.len().into());
    data.insert("unread".into(), unread.into());
    data.insert("labels".into(), labels.into_iter().collect::<Vec<_>>().into());
    data.insert("attachments".into(), attachments.into());
    data
}

/// How long a `synced` time may stay as it is while nothing else changes. A sync
/// every minute that found nothing new used to write the time anyway: seven
/// documents a minute, each a change set kept in the history, and a live query
/// fired in every app showing one (#1624). Apps say "synced 5 minutes ago" from
/// it, so it may be this far behind.
pub const SYNCED_EVERY_MS: i64 = 15 * 60 * 1000;

/// Leave `new`'s `synced` time as `old` has it when nothing else in `new` differs
/// from `old` and old's is under [`SYNCED_EVERY_MS`] before it: then writing `new`
/// changes nothing.
pub fn settle_synced(old: &Map<String, Value>, new: &mut Map<String, Value>) {
    let (Some(was), Some(now)) =
        (old.get("synced").and_then(Value::as_i64), new.get("synced").and_then(Value::as_i64))
    else {
        return;
    };
    let same = new.iter().all(|(k, v)| k == "synced" || old.get(k).unwrap_or(&Value::Null) == v);
    if same && (0..SYNCED_EVERY_MS).contains(&(now - was)) {
        new.insert("synced".into(), was.into());
    }
}

/// Set `fields` on the account's document in `docs`, if it has one, writing
/// only what changes (null removes a field). A field with a `synced` time is
/// written for that alone only every [`SYNCED_EVERY_MS`].
pub async fn note(docs: &impl Docs, fields: Value) -> Result<()> {
    let q = Query { limit: Some(1), ..Query::all(ACCOUNT) };
    let Some(account) = docs.query(q).await?.into_iter().next() else { return Ok(()) };
    let mut fields = fields.as_object().cloned().unwrap_or_default();
    for (k, v) in &mut fields {
        if let (Some(old), Some(new)) = (account.data.get(k).and_then(Value::as_object), v.as_object_mut()) {
            settle_synced(old, new);
        }
    }
    let patch = changes(&account, fields);
    if !patch.is_empty() {
        docs.update(&account.id, patch).await?;
    }
    Ok(())
}

/// What's left to do for one message after reading the history.
enum Fate {
    Fetch,
    Labels(Vec<String>),
    Delete,
}

/// The documents for one Gmail account.
pub struct Engine<D> {
    pub docs: D,
    gmail: Arc<dyn Gmail>,
    /// The time, in milliseconds since the Unix epoch: the real one, or a
    /// pretend account's.
    clock: Box<dyn Fn() -> i64>,
    /// The least time between two messages fetched ([`FETCH_GAP`]).
    pace: Duration,
    /// When the last message was fetched.
    last_fetch: Cell<Option<tokio::time::Instant>>,
    /// When the mail stored was last counted (by `clock`).
    last_stored: Cell<Option<i64>>,
}

/// The Content-IDs HTML names in `cid:` URLs, in lower case.
fn cids(html: &str) -> HashSet<String> {
    let lower = html.to_ascii_lowercase();
    let mut out = HashSet::new();
    for (at, _) in lower.match_indices("cid:") {
        let rest = &html[at + 4..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c == ')' || c == '>' || c.is_whitespace())
            .unwrap_or(rest.len());
        if end > 0 && end <= 255 && out.len() < 64 {
            out.insert(rest[..end].to_ascii_lowercase());
        }
    }
    out
}

impl<D: Docs> Engine<D> {
    pub fn new(docs: D, gmail: Arc<dyn Gmail>) -> Engine<D> {
        Engine {
            docs,
            gmail,
            clock: Box::new(now_ms),
            pace: FETCH_GAP,
            last_fetch: Cell::new(None),
            last_stored: Cell::new(None),
        }
    }

    /// Fetch messages no closer together than `pace` (a pretend account's
    /// needn't wait).
    pub fn with_pace(self, pace: Duration) -> Engine<D> {
        Engine { pace, ..self }
    }

    /// Take the time from `clock` (a pretend account's, which may stand still).
    pub fn with_clock(self, clock: impl Fn() -> i64 + 'static) -> Engine<D> {
        Engine { clock: Box::new(clock), ..self }
    }

    /// Call Gmail off this thread (the real one blocks on the network).
    async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Gmail) -> gmail::Result<T> + Send + 'static,
    ) -> Result<T> {
        let g = self.gmail.clone();
        tokio::task::spawn_blocking(move || f(&*g))
            .await
            .map_err(|e| Error::Gmail(gmail::Error::Unreachable(e.to_string())))?
            .map_err(Error::Gmail)
    }

    /// Every document of `doc_type` matching `filter`, page by page.
    async fn all(&self, doc_type: &str, filter: Value) -> Result<Vec<Doc>> {
        self.all_of(doc_type, filter, &[]).await
    }

    /// Every document of `doc_type` matching `filter`, with only `fields` of
    /// its data (all, if none), page by page: small pages of whole emails, so
    /// one stays within a bus message.
    async fn all_of(&self, doc_type: &str, filter: Value, fields: &[&str]) -> Result<Vec<Doc>> {
        let page_size: u32 = if fields.is_empty() && doc_type == EMAIL { 4 } else { 1000 };
        let mut out = Vec::new();
        loop {
            let q = Query {
                limit: Some(page_size),
                offset: Some(out.len() as u32),
                fields: fields.iter().map(|f| f.to_string()).collect(),
                ..query(doc_type, filter.clone())
            };
            let page = self.docs.query(q).await?;
            let done = page.len() < page_size as usize;
            out.extend(page);
            if done {
                return Ok(out);
            }
        }
    }

    async fn one(&self, doc_type: &str, filter: Value) -> Result<Option<Doc>> {
        let q = Query { limit: Some(1), ..query(doc_type, filter) };
        Ok(self.docs.query(q).await?.into_iter().next())
    }

    /// The account's document, if one has synced.
    pub async fn account(&self) -> Result<Option<Doc>> {
        self.one(ACCOUNT, json!({})).await
    }

    /// Bring the documents up to date: from the account's history, or in full
    /// for a new account or when Gmail's history doesn't go back far enough.
    /// Returns the account's address.
    pub async fn sync(&self, progress: &impl Fn(Progress)) -> Result<String> {
        let account = self.account().await?;
        let start = account.as_ref().and_then(|a| text(a, "historyId")).map(str::to_owned);
        if let (Some(account), Some(start)) = (&account, start) {
            match self.incremental(account, &start).await {
                Err(Error::Gmail(gmail::Error::HistoryExpired)) => {
                    log::info!("maild: Gmail's history has expired; syncing in full");
                }
                Ok(()) => return Ok(text(account, "address").unwrap_or_default().to_owned()),
                Err(e) => return Err(e),
            }
        }
        self.full_sync(progress).await
    }

    /// Sync the newest messages and the labels, as for a new account.
    pub async fn full_sync(&self, progress: &impl Fn(Progress)) -> Result<String> {
        let profile = self.call(|g| g.profile()).await?;
        let account = self.account().await?;
        if account.as_ref().is_some_and(|a| text(a, "address") != Some(&profile.email)) {
            log::info!("maild: a different account; forgetting the old one's mail");
            for t in [EMAIL, THREAD, LABEL, ACCOUNT] {
                for d in self.all_of(t, json!({}), &["threadId"]).await? {
                    self.docs.delete(&d.id).await?;
                }
            }
        }
        self.begin_account(&profile.email).await?;
        // Where this full sync began, kept until it's done: run again after
        // being cut short (Gmail's quota, no network), it skips what it stored
        // since then, and the history is replayed from where it first began, so
        // changes to what it skips aren't missed.
        let account = self.account().await?;
        let begun = account.as_ref().and_then(|a| {
            let f = a.data.get("fullSync")?;
            Some((f.get("from")?.as_str()?.to_owned(), f.get("since")?.as_i64()?))
        });
        let (from, since) = match begun {
            Some(b) => b,
            None => {
                let b = (profile.history_id.clone(), now_ms());
                self.note(json!({"fullSync": {"from": b.0, "since": b.1}})).await?;
                b
            }
        };
        self.sync_labels().await?;

        let (ids, newest) = self.full_sync_ids().await?;
        let have: HashMap<String, Doc> = self
            .all_of(EMAIL, json!({"gmailId": {"$exists": true}}), LABEL_FIELDS)
            .await?
            .into_iter()
            .filter_map(|d| Some((text(&d, "gmailId")?.to_owned(), d)))
            .collect();
        let total = ids.len() as u32;
        progress(Progress::items(0, Some(total.into())));
        // How far it has got goes to `watch` (the progress callback), not the document.
        self.note(json!({"syncing": true, "progress": null})).await?;
        // Threads stored since they were last summed up: each batch shows in the
        // apps as soon as it's fetched, not when the whole sync is done.
        let mut threads = BTreeSet::new();
        // How far back the newest messages go: where the backfill picks up.
        let mut oldest = i64::MAX;
        for (i, id) in ids.iter().enumerate() {
            let got = match self.full_sync_one(id, have.get(id), since).await {
                Ok(got) => got,
                Err(e) => {
                    // Cut short: what it did store still shows.
                    let _ = self.refresh_threads(threads).await;
                    return Err(e);
                }
            };
            if let Some((thread, date)) = got {
                if newest.contains(id) {
                    oldest = oldest.min(date);
                }
                threads.insert(thread);
            }
            if (i + 1) % SHOW_EVERY == 0 {
                self.refresh_threads(std::mem::take(&mut threads)).await?;
                progress(Progress::items(i as u64 + 1, Some(total.into())));
            }
        }
        self.refresh_threads(threads).await?;
        progress(Progress::items(total.into(), Some(total.into())));
        self.save_account(&profile.email, &from).await?;
        self.note(json!({"syncing": null, "progress": null, "fullSync": null})).await?;
        // With none of the newest stored (an inbox as big as a full sync), the
        // backfill starts from now, past the inbox's messages it already has.
        let oldest = if newest.is_empty() { (self.clock)() } else { oldest };
        if oldest != i64::MAX {
            // The backfill goes on from here (or from where it had got to already).
            let before = self
                .backfill_state()
                .await?
                .get("before")
                .and_then(Value::as_i64)
                .map_or(oldest, |b| b.min(oldest));
            self.set_backfill(json!({"before": before})).await?;
        }
        Ok(profile.email)
    }

    /// The messages a full sync fetches, in order: the inbox first, then the
    /// newest of the rest of the mail, [`FULL_SYNC_MESSAGES`] in all. And the
    /// newest messages, which all get stored (inbox or not): everything newer
    /// than the oldest of them, so the backfill picks up from there. Inbox
    /// messages older than that don't count, or the backfill would skip
    /// what's between.
    async fn full_sync_ids(&self) -> Result<(Vec<String>, HashSet<String>)> {
        let mut ids = self.list_ids(Some("in:inbox"), FULL_SYNC_MESSAGES).await?;
        let mut chosen: HashSet<String> = ids.iter().cloned().collect();
        let mut newest = HashSet::new();
        let mut page: Option<String> = None;
        'listing: loop {
            let p = self.call(move |g| g.list(page.as_deref(), 500, None)).await?;
            for id in p.ids {
                // One already chosen (from the inbox) costs nothing more.
                if !chosen.contains(&id) {
                    if ids.len() as u32 >= FULL_SYNC_MESSAGES {
                        break 'listing;
                    }
                    chosen.insert(id.clone());
                    ids.push(id.clone());
                }
                newest.insert(id);
            }
            page = p.next;
            if page.is_none() {
                break;
            }
        }
        Ok((ids, newest))
    }

    /// The ids of up to `most` messages, newest first, matching Gmail search
    /// `search` (all mail, if none).
    async fn list_ids(&self, search: Option<&str>, most: u32) -> Result<Vec<String>> {
        let mut ids: Vec<String> = Vec::new();
        let mut page: Option<String> = None;
        while (ids.len() as u32) < most {
            let max = (most - ids.len() as u32).min(500);
            let q = search.map(str::to_owned);
            let p = self.call(move |g| g.list(page.as_deref(), max, q.as_deref())).await?;
            ids.extend(p.ids);
            page = p.next;
            if page.is_none() {
                break;
            }
        }
        Ok(ids)
    }

    /// Bring message `id` up to date for a full sync begun at `since`, given
    /// the stored email `have` for it, if any: its thread id and date, or None
    /// if it's gone from Gmail.
    async fn full_sync_one(&self, id: &str, have: Option<&Doc>, since: i64) -> Result<Option<(String, i64)>> {
        let date_of = |d: &Doc| d.data.get("date").and_then(Value::as_i64).unwrap_or(i64::MAX);
        match have {
            // Stored by this full sync before it was cut short.
            Some(doc) if doc.created >= since => {
                Ok(text(doc, "threadId").map(|t| (t.to_owned(), date_of(doc))))
            }
            // Stored before: only its labels may have changed.
            Some(doc) => {
                let m = match self.fetch(id, false).await {
                    Ok(m) => m,
                    Err(Error::Gmail(gmail::Error::NotFound)) => return Ok(None),
                    Err(e) => return Err(e),
                };
                let date = m.get("internalDate").and_then(|d| d.as_str()?.parse::<i64>().ok());
                let Some(brief) = gmail::brief_from(&m) else { return Ok(None) };
                self.set_labels(doc, brief.labels).await?;
                Ok(Some((brief.thread_id, date.unwrap_or(i64::MAX))))
            }
            None => self.store_dated(id).await,
        }
    }

    /// Fetch message `id` (in full, or only its labels), no sooner than the
    /// pace allows after the last: what full syncs and the backfill fetch
    /// thousands of, so they go steadily rather than as fast as Gmail answers,
    /// leaving room in the account's quota and the device for everything else.
    async fn fetch(&self, id: &str, full: bool) -> Result<Value> {
        if let Some(last) = self.last_fetch.get() {
            tokio::time::sleep_until(last + self.pace).await;
        }
        self.last_fetch.set(Some(tokio::time::Instant::now()));
        let id = id.to_owned();
        self.call(move |g| g.message(&id, full)).await
    }

    /// Apply Gmail's history since `start`.
    async fn incremental(&self, account: &Doc, start: &str) -> Result<()> {
        let mut order: Vec<String> = Vec::new();
        let mut fates: HashMap<String, Fate> = HashMap::new();
        let mut page: Option<String> = None;
        let history_id = loop {
            let start = start.to_owned();
            let p = self.call(move |g| g.history(&start, page.as_deref())).await?;
            for change in p.changes {
                let (id, fate) = match change {
                    Change::Added(b) => (b.id, Fate::Fetch),
                    Change::Labels(Brief { id, labels, .. }) => {
                        let fetching = matches!(fates.get(&id), Some(Fate::Fetch));
                        (id, if fetching { Fate::Fetch } else { Fate::Labels(labels) })
                    }
                    Change::Deleted(id) => (id, Fate::Delete),
                };
                if !fates.contains_key(&id) {
                    order.push(id.clone());
                }
                fates.insert(id, fate);
            }
            page = p.next;
            if page.is_none() {
                break p.history_id;
            }
        };
        let mut threads = BTreeSet::new();
        for id in order {
            let doc = self.one(EMAIL, json!({"gmailId": id})).await?;
            threads.extend(doc.as_ref().and_then(|d| text(d, "threadId")).map(str::to_owned));
            match fates.remove(&id).expect("listed") {
                Fate::Delete => {
                    if let Some(d) = doc {
                        self.docs.delete(&d.id).await?;
                    }
                }
                Fate::Fetch => threads.extend(self.store(&id).await?),
                Fate::Labels(labels) => match doc {
                    Some(d) => self.set_labels(&d, labels).await?,
                    // A message older than the ones kept: fetch it if it comes into the inbox.
                    None if labels.iter().any(|l| l == "INBOX") => threads.extend(self.store(&id).await?),
                    None => {}
                },
            }
        }
        self.refresh_threads(threads).await?;
        if text(account, "historyId") != Some(&history_id) {
            self.save_account(text(account, "address").unwrap_or_default(), &history_id).await?;
        }
        Ok(())
    }

    /// Make sure the account has its document, saying a full sync has begun
    /// (with no history id for a new one, so an interrupted first sync starts over).
    async fn begin_account(&self, address: &str) -> Result<()> {
        match self.account().await? {
            Some(_) => self.note(json!({"address": address, "syncing": true, "signedOut": null})).await,
            None => {
                let data =
                    json!({"address": address, "syncing": true}).as_object().cloned().expect("an object");
                self.docs.create(ACCOUNT, data).await.map(|_| ())?;
                Ok(())
            }
        }
    }

    /// Set `fields` on the account's document, if it has one (see [`note`]).
    pub async fn note(&self, fields: Value) -> Result<()> {
        note(&self.docs, fields).await
    }

    async fn save_account(&self, address: &str, history_id: &str) -> Result<()> {
        let data = json!({"address": address, "historyId": history_id, "lastSync": (self.clock)()});
        let data = data.as_object().cloned().expect("an object");
        match self.account().await? {
            Some(a) => self.docs.update(&a.id, data).await.map(|_| ())?,
            None => self.docs.create(ACCOUNT, data).await.map(|_| ())?,
        }
        Ok(())
    }

    /// Make the `Label` documents match Gmail's labels.
    async fn sync_labels(&self) -> Result<()> {
        let labels = self.call(|g| g.labels()).await?;
        let mut have: HashMap<String, Doc> = self
            .all(LABEL, json!({}))
            .await?
            .into_iter()
            .filter_map(|d| Some((text(&d, "gmailId")?.to_owned(), d)))
            .collect();
        for l in labels {
            let mut data = json!({"gmailId": l.id, "name": l.name, "kind": if l.kind == "system" { "system" } else { "user" }});
            if let Some(c) = l.color {
                data["color"] = c.into();
            }
            let data = data.as_object().cloned().expect("an object");
            match have.remove(&l.id) {
                Some(d) => {
                    let patch = replacing(&d.data, &data);
                    if !patch.is_empty() {
                        self.docs.update(&d.id, patch).await?;
                    }
                }
                None => {
                    self.docs.create(LABEL, data).await?;
                }
            }
        }
        for gone in have.into_values() {
            self.docs.delete(&gone.id).await?;
        }
        Ok(())
    }

    /// Fetch message `id` in full and store it; its thread id, or None if it's gone.
    async fn store(&self, id: &str) -> Result<Option<String>> {
        Ok(self.store_dated(id).await?.map(|(thread, _)| thread))
    }

    /// Fetch message `id` in full and store it; its thread id and date, or None
    /// if it's gone.
    async fn store_dated(&self, id: &str) -> Result<Option<(String, i64)>> {
        let msg = match self.fetch(id, true).await {
            Ok(m) => m,
            Err(Error::Gmail(gmail::Error::NotFound)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let Some(mut data) = message::email_from(&msg) else {
            log::warn!("maild: message {id} couldn't be read");
            return Ok(None);
        };
        if !data.contains_key("invite")
            && let Some(invite) = self.fetched_invite(id, &msg).await?
        {
            data.insert("invite".into(), invite);
        }
        // Its HTML as a tree, made by the sandboxed worker, off this thread.
        let mut features = None;
        if let Some(html) = message::html_body(&msg) {
            let wanted = cids(&html);
            if let Ok(Some(tree)) = tokio::task::spawn_blocking(move || crate::html::to_doc(&html)).await {
                features = Some(crate::tally::features(&tree.dropped));
                data.insert("htmlTree".into(), tree.doc);
                let images = self.inline_images(id, &msg, &wanted, tree.pictures).await?;
                if !images.is_empty() {
                    data.insert("htmlImages".into(), images.into());
                }
            }
        }
        let thread = data.get("threadId").and_then(Value::as_str).unwrap_or_default().to_owned();
        let date = data.get("date").and_then(Value::as_i64).unwrap_or(0);
        let existing = self.one(EMAIL, json!({"gmailId": id})).await?;
        self.write_email(existing.as_ref(), data).await?;
        // Counted once, when it's first stored (not when it's fetched
        // again); a tally that can't be kept doesn't stop the mail.
        if let (None, Some(features)) = (&existing, &features)
            && let Err(e) = crate::tally::count(&self.docs, features).await
        {
            log::warn!("maild: the CSS tally: {e}");
        }
        Ok(Some((thread, date)))
    }

    /// The invite in message `id`'s calendar part, when Gmail left its bytes out
    /// of `msg`. One Gmail won't give is left out; no answer from Gmail is an
    /// error, so the message is fetched again later.
    async fn fetched_invite(&self, id: &str, msg: &Value) -> Result<Option<Value>> {
        let Some((part, kind)) = message::calendar_part(msg) else { return Ok(None) };
        let mid = id.to_owned();
        match self.call(move |g| g.attachment(&mid, &part)).await {
            Ok(bytes) => Ok(message::invite_from(&bytes, &kind)),
            Err(e @ Error::Gmail(gmail::Error::Unreachable(_))) => Err(e),
            Err(e) => {
                log::warn!("maild: the invite in message {id}: {e}");
                Ok(None)
            }
        }
    }

    /// Once for an account: fetch again the emails with an invite stored before
    /// maild fetched those (as `invite.ics`, with no `invite`), as far back as
    /// events are kept, so Mail can show and answer them.
    pub async fn read_old_invites(&self) -> Result<()> {
        let Some(account) = self.account().await? else { return Ok(()) };
        if account.data.get("invitesRead") == Some(&Value::Bool(true)) {
            return Ok(());
        }
        // Gmail finds them: here it would mean reading every email kept.
        let since = (self.clock)() / 1000 - crate::calendar::PAST_DAYS * 86_400;
        let found = self.list_ids(Some(&format!("filename:ics after:{since}")), OLD_INVITES).await?;
        for id in found {
            let stored = self.all_of(EMAIL, json!({"gmailId": id}), &["invite"]).await?;
            if stored.first().is_some_and(|d| !d.data.contains_key("invite")) {
                self.store(&id).await?;
            }
        }
        let patch = json!({"invitesRead": true}).as_object().cloned().expect("an object");
        self.docs.update(&account.id, patch).await?;
        Ok(())
    }

    /// The pictures message `id`'s HTML shows by `cid:` (those in `wanted`), and
    /// those that were in its `data:` URLs (`pictures`), as blobs by
    /// Content-ID: `{cid: {"$blob": hash}}`. One Gmail won't give, or too big,
    /// is left out (the page shows its box); no answer from Gmail is an error,
    /// so the message is fetched again later.
    async fn inline_images(
        &self,
        id: &str,
        msg: &Value,
        wanted: &HashSet<String>,
        pictures: Vec<(String, Vec<u8>)>,
    ) -> Result<Map<String, Value>> {
        let mut out = Map::new();
        let mut total = 0;
        for (cid, bytes) in pictures {
            if bytes.len() > INLINE_BYTES || total + bytes.len() > INLINE_TOTAL {
                continue;
            }
            total += bytes.len();
            let hash = self.docs.put_blob(bytes).await?;
            out.insert(cid, json!({"$blob": hash}));
        }
        for i in message::inline_images(msg) {
            if !wanted.contains(&i.cid.to_ascii_lowercase()) || out.contains_key(&i.cid) {
                continue;
            }
            let bytes = match (i.data, i.part) {
                (Some(b), _) => b,
                (None, Some(part)) => {
                    let mid = id.to_owned();
                    match self.call(move |g| g.attachment(&mid, &part)).await {
                        Ok(b) => b,
                        Err(e @ Error::Gmail(gmail::Error::Unreachable(_))) => return Err(e),
                        Err(e) => {
                            log::warn!("maild: a picture in message {id}: {e}");
                            continue;
                        }
                    }
                }
                (None, None) => continue,
            };
            if bytes.len() > INLINE_BYTES || total + bytes.len() > INLINE_TOTAL {
                continue;
            }
            total += bytes.len();
            let hash = self.docs.put_blob(bytes).await?;
            out.insert(i.cid, json!({"$blob": hash}));
        }
        Ok(out)
    }

    /// Store an email's data as Gmail has it (from [`message::email_from`]): into
    /// `existing`, keeping the app's changes Gmail hasn't heard of, or as new.
    async fn write_email(&self, existing: Option<&Doc>, mut data: Map<String, Value>) -> Result<()> {
        let gmail: Vec<String> = data
            .get("labels")
            .and_then(Value::as_array)
            .map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let (labels, pending) = merged(existing, &gmail);
        for (k, v) in label_fields(&labels, &gmail, pending) {
            if !v.is_null() {
                data.insert(k, v);
            }
        }
        match existing {
            Some(d) => {
                // The user's choice to see its pictures from the web, those
                // fetched, and the documents its attachments were opened as,
                // are the app's and maild's own, not Gmail's.
                for k in ["showWebImages", "webImages", ATTACHMENT_DOCS] {
                    if let Some(v) = d.data.get(k) {
                        data.entry(k).or_insert_with(|| v.clone());
                    }
                }
                let patch = replacing(&d.data, &data);
                if !patch.is_empty() {
                    self.docs.update(&d.id, patch).await?;
                }
            }
            None => {
                self.docs.create(EMAIL, data).await?;
            }
        }
        Ok(())
    }

    /// Gmail says email `doc`'s labels are `gmail`.
    async fn set_labels(&self, doc: &Doc, gmail: Vec<String>) -> Result<()> {
        let (labels, pending) = merged(Some(doc), &gmail);
        let patch = changes(doc, label_fields(&labels, &gmail, pending));
        if !patch.is_empty() {
            self.docs.update(&doc.id, patch).await?;
        }
        Ok(())
    }

    /// Bring each thread's `Thread` in line with its emails (removing it if it
    /// has none).
    pub async fn refresh_threads(&self, threads: impl IntoIterator<Item = String>) -> Result<()> {
        for t in threads {
            let emails = self.all_of(EMAIL, json!({"threadId": t}), THREAD_FIELDS).await?;
            let doc = self.one(THREAD, json!({"threadId": t})).await?;
            match (doc, emails.is_empty()) {
                (Some(d), true) => self.docs.delete(&d.id).await?,
                (None, true) => {}
                (Some(d), false) => {
                    let patch = replacing(&d.data, &thread_data(&t, &emails));
                    if !patch.is_empty() {
                        self.docs.update(&d.id, patch).await?;
                    }
                }
                (None, false) => {
                    self.docs.create(THREAD, thread_data(&t, &emails)).await?;
                }
            }
        }
        Ok(())
    }

    /// The account's `backfill` object (empty if none).
    async fn backfill_state(&self) -> Result<Map<String, Value>> {
        let account = self.account().await?;
        Ok(account
            .and_then(|a| a.data.get("backfill").and_then(Value::as_object).cloned())
            .unwrap_or_default())
    }

    /// The oldest mail the account keeps (ms since the epoch), from its `backfill`
    /// object: `since`, else the last `keepDays` days, else none with `all`, else
    /// the last [`DEFAULT_KEEP_DAYS`].
    fn keep_since(&self, b: &Map<String, Value>) -> Option<i64> {
        if let Some(since) = b.get("since").and_then(Value::as_i64) {
            return Some(since);
        }
        if b.get("all") == Some(&Value::Bool(true)) {
            return None;
        }
        let days =
            b.get("keepDays").and_then(Value::as_i64).filter(|d| *d > 0).unwrap_or(DEFAULT_KEEP_DAYS.into());
        Some((self.clock)() - days * 86_400_000)
    }

    /// Change the account's `backfill` object: `fields` merged in (null removes
    /// one). Sent as a merge patch, which is how db removes a field inside an
    /// object; written only if something changes.
    pub async fn set_backfill(&self, fields: Value) -> Result<()> {
        let Some(account) = self.account().await? else { return Ok(()) };
        let before = self.backfill_state().await?;
        let mut after = before.clone();
        for (k, v) in fields.as_object().cloned().unwrap_or_default() {
            if v.is_null() {
                after.remove(&k);
            } else {
                after.insert(k, v);
            }
        }
        if after != before || !account.data.contains_key("backfill") {
            let patch = json!({"backfill": fields}).as_object().cloned().expect("an object");
            self.docs.update(&account.id, patch).await?;
        }
        Ok(())
    }

    /// Fetch up to [`BACKFILL_BATCH`] messages older than the account's mail
    /// reaches back to (`backfill.before`), newest first, once its first sync is
    /// done; mark the backfill `done` when Gmail has nothing older (back to
    /// `backfill.since`, if set). Returns whether there's more to fetch.
    pub async fn backfill(&self) -> Result<bool> {
        let Some(account) = self.account().await? else { return Ok(false) };
        if text(&account, "historyId").is_none() || account.data.contains_key("fullSync") {
            return Ok(false);
        }
        let b = self.backfill_state().await?;
        if b.get("done") == Some(&Value::Bool(true)) || b.get("off") == Some(&Value::Bool(true)) {
            return Ok(false);
        }
        let before = match b.get("before").and_then(Value::as_i64) {
            Some(t) => t,
            // An account synced before maild kept this: from its oldest email.
            None => {
                let q = Query {
                    order_by: vec![OrderBy("date".into(), Direction::Asc)],
                    limit: Some(1),
                    fields: vec!["date".into()],
                    ..query(EMAIL, json!({"gmailId": {"$exists": true}}))
                };
                match self.docs.query(q).await?.first().and_then(|d| d.data.get("date")?.as_i64()) {
                    Some(t) => t,
                    None => return Ok(false),
                }
            }
        };
        let since = self.keep_since(&b);
        if since.is_some_and(|s| before <= s) {
            self.set_backfill(json!({"before": before, "done": true})).await?;
            return Ok(false);
        }
        // Gmail searches by the second: one second more, and skip what's stored.
        let mut search = format!("before:{}", before.div_euclid(1000) + 1);
        if let Some(s) = since {
            search.push_str(&format!(" after:{}", s.div_euclid(1000)));
        }
        let (mut fresh, mut page, mut pages) = (Vec::new(), None::<String>, 0);
        // How far back the ones it already has (inbox mail a full sync took
        // first) go: where to look next time if it found nothing new.
        let mut skipped = before;
        loop {
            let (q, p) = (search.clone(), page.clone());
            let found = self.call(move |g| g.list(p.as_deref(), BACKFILL_BATCH as u32, Some(&q))).await?;
            let mut have: HashSet<String> = HashSet::new();
            for d in self.all_of(EMAIL, json!({"gmailId": {"$in": found.ids}}), &["gmailId", "date"]).await? {
                skipped = skipped.min(d.data.get("date").and_then(Value::as_i64).unwrap_or(skipped));
                have.extend(text(&d, "gmailId").map(str::to_owned));
            }
            fresh.extend(found.ids.into_iter().filter(|id| !have.contains(id)));
            page = found.next;
            pages += 1;
            if fresh.len() >= BACKFILL_BATCH || page.is_none() || pages >= 10 {
                break;
            }
        }
        if fresh.is_empty() && page.is_none() {
            log::info!("maild: all older mail is stored");
            self.set_backfill(json!({"before": before, "done": true})).await?;
            return Ok(false);
        }
        if fresh.is_empty() {
            // Only ones it has, and more beyond: past them, next time.
            self.set_backfill(json!({"before": skipped})).await?;
            return Ok(true);
        }
        let (mut oldest, mut threads) = (before, BTreeSet::new());
        for id in fresh.iter().take(BACKFILL_BATCH) {
            if let Some((thread, date)) = self.store_dated(id).await? {
                threads.insert(thread);
                oldest = oldest.min(date);
            }
        }
        self.refresh_threads(threads).await?;
        log::info!(
            "maild: fetched {} older emails, back to {}",
            fresh.len().min(BACKFILL_BATCH),
            message::rfc5322_date(oldest)
        );
        self.set_backfill(json!({"before": oldest})).await?;
        Ok(true)
    }

    /// Remove from this device up to [`PRUNE_BATCH`] emails older than the day
    /// set with `backfill` (`backfill.since`), and their threads' summaries with
    /// them. Gmail keeps them: a local delete is never told to Gmail. Emails with
    /// changes not yet told to Gmail (`pending`, `outbox`) stay until they are.
    /// Returns how many it removed.
    pub async fn prune(&self) -> Result<usize> {
        let b = self.backfill_state().await?;
        let Some(since) = self.keep_since(&b) else { return Ok(0) };
        // Oldest first: ordered by `date`, its index finds the batch at once. In
        // the default (creation) order SQLite walks the newer mail first, reading
        // every email it passes: 1.4 GB, 13 s for each batch on the Pi.
        let q = Query {
            limit: Some(PRUNE_BATCH as u32),
            fields: vec!["threadId".into(), "pending".into(), "outbox".into()],
            order_by: vec![OrderBy("date".into(), Direction::Asc)],
            ..query(EMAIL, json!({"date": {"$lt": since}}))
        };
        let (mut gone, mut threads) = (0, BTreeSet::new());
        for d in self.docs.query(q).await? {
            if d.data.get("pending") == Some(&Value::Bool(true))
                || d.data.get("outbox") == Some(&Value::Bool(true))
            {
                continue;
            }
            threads.extend(text(&d, "threadId").map(str::to_owned));
            self.docs.delete(&d.id).await?;
            gone += 1;
        }
        if gone > 0 {
            self.refresh_threads(threads).await?;
            log::info!(
                "maild: removed {gone} emails from before {} (Gmail keeps them)",
                message::rfc5322_date(since)
            );
        }
        Ok(gone)
    }

    /// Note how many emails are stored, and the bytes they take, in the account's
    /// document (written only when it changes).
    pub async fn note_stored(&self) -> Result<()> {
        // At most every STORED_EVERY_MS: the count is costly, and it can wait.
        let now = (self.clock)();
        if self.last_stored.get().is_some_and(|at| (0..STORED_EVERY_MS).contains(&(now - at))) {
            return Ok(());
        }
        // Set first, so a count that fails waits as long as one that works: on the
        // Pi (2026-12-10) a count that failed after 40 s was tried again after
        // every sync, and dbd answered nothing else for most of each minute.
        self.last_stored.set(Some(now));
        let u = self.docs.usage(EMAIL).await?;
        self.note(json!({"stored": {"emails": u.count, "bytes": u.bytes + u.blob_bytes}})).await
    }

    /// Tell Gmail what apps changed: each `pending` email's labels, and the
    /// outbox. Threads show the changes at once, whether Gmail can be reached or
    /// not; what can't be told Gmail now stays pending, for the next time.
    pub async fn push(&self) -> Result<()> {
        let pending = self.all_of(EMAIL, json!({"pending": true}), LABEL_FIELDS).await?;
        let outbox = self.all(EMAIL, json!({"outbox": true, "sendError": {"$exists": false}})).await?;
        self.show_held().await?;
        if pending.is_empty() && outbox.is_empty() {
            return Ok(());
        }
        let threads: BTreeSet<String> =
            pending.iter().chain(&outbox).filter_map(|e| text(e, "threadId").map(str::to_owned)).collect();
        self.refresh_threads(threads.clone()).await?;

        // Emails with the same change go to Gmail together.
        let mut groups: BTreeMap<(Vec<String>, Vec<String>), Vec<Doc>> = BTreeMap::new();
        for e in pending {
            let (base, want) = (gmail_labels_of(&e), labels_of(&e));
            let (add, remove) = (minus(&want, &base), minus(&base, &want));
            if text(&e, "gmailId").is_none() || (add.is_empty() && remove.is_empty()) {
                self.settle(&e, &want).await?;
                continue;
            }
            groups.entry((add, remove)).or_default().push(e);
        }
        for ((add, remove), emails) in groups {
            let ids: Vec<String> =
                emails.iter().filter_map(|e| text(e, "gmailId").map(str::to_owned)).collect();
            match self.tell(&ids, &add, &remove).await {
                Ok(()) => {
                    log::info!(
                        "maild: told Gmail: {} emails, adding {add:?}, removing {remove:?}",
                        ids.len()
                    );
                    for e in &emails {
                        self.settle(e, &labels_of(e)).await?;
                    }
                }
                Err(Error::Gmail(gmail::Error::Unreachable(why))) => {
                    return Err(Error::Gmail(gmail::Error::Unreachable(why)));
                }
                // Gone from Gmail: its history will say so.
                Err(Error::Gmail(gmail::Error::NotFound)) => {
                    for e in &emails {
                        self.settle(e, &gmail_labels_of(e)).await?;
                    }
                }
                Err(e) => {
                    log::warn!("maild: Gmail refused a change ({e}); putting the labels back");
                    // Mail shows it: the thread comes back to its list.
                    let subject = text(&emails[0], "subject").unwrap_or_default();
                    let why = json!({"at": (self.clock)(), "subject": subject, "why": e.to_string()});
                    self.note(json!({"refused": why})).await?;
                    for e in &emails {
                        let base = gmail_labels_of(e);
                        let patch = changes(e, label_fields(&base, &base, false));
                        self.docs.update(&e.id, patch).await?;
                    }
                }
            }
        }
        for e in &outbox {
            self.send_outbox(e).await?;
        }
        self.refresh_threads(threads).await
    }

    /// Emails that won't go until asked are shown in their threads, which one brought
    /// back from a backup doesn't have yet: backups leave threads out.
    async fn show_held(&self) -> Result<()> {
        let held = json!({"outbox": true, "sendError": {"$exists": true}});
        let mut missing = BTreeSet::new();
        for e in self.all_of(EMAIL, held, &["threadId"]).await? {
            if let Some(t) = text(&e, "threadId")
                && self.one(THREAD, json!({"threadId": t})).await?.is_none()
            {
                missing.insert(t.to_owned());
            }
        }
        self.refresh_threads(missing).await
    }

    /// Add and remove labels on messages `ids` in Gmail. Trash has methods of its own.
    async fn tell(&self, ids: &[String], add: &[String], remove: &[String]) -> Result<()> {
        let trash = "TRASH".to_string();
        for id in ids {
            let id = id.clone();
            if add.contains(&trash) {
                self.call(move |g| g.trash(&id)).await?;
            } else if remove.contains(&trash) {
                self.call(move |g| g.untrash(&id)).await?;
            }
        }
        let add: Vec<String> = add.iter().filter(|l| **l != trash).cloned().collect();
        let remove: Vec<String> = remove.iter().filter(|l| **l != trash).cloned().collect();
        if add.is_empty() && remove.is_empty() {
            return Ok(());
        }
        for chunk in ids.chunks(1000) {
            let (chunk, add, remove) = (chunk.to_vec(), add.clone(), remove.clone());
            self.call(move |g| g.modify(&chunk, &add, &remove)).await?;
        }
        Ok(())
    }

    /// Email `e`'s change is done: Gmail's labels are `labels` now.
    async fn settle(&self, e: &Doc, labels: &[String]) -> Result<()> {
        let patch = changes(e, label_fields(labels, labels, false));
        if !patch.is_empty() {
            self.docs.update(&e.id, patch).await?;
        }
        Ok(())
    }

    /// Send outbox email `doc`, which then becomes Gmail's copy of it. A send
    /// cut short (maild stopped after Gmail took it) is found again by its
    /// Message-ID rather than sent twice.
    async fn send_outbox(&self, doc: &Doc) -> Result<()> {
        let Some(account) = self.account().await? else { return Ok(()) };
        let from = text(&account, "address").unwrap_or_default().to_owned();
        let fail = async |why: String| -> Result<()> {
            let patch =
                json!({"sendError": why, "sendStarted": null}).as_object().cloned().expect("an object");
            self.docs.update(&doc.id, patch).await.map(|_| ()).map_err(Error::Docs)
        };
        let mut outgoing = match Outgoing::from_email(&doc.data) {
            Ok(o) => o,
            Err(why) => return fail(why).await,
        };
        // Its files, read from db: all of them, or it isn't sent.
        let mut left = message::MAX_OUT_BYTES;
        for a in &mut outgoing.attachments {
            match self.docs.get_blob(&a.blob, left).await {
                Ok(bytes) => {
                    left -= bytes.len();
                    a.bytes = bytes;
                }
                Err(e) if e == crate::docs::TOO_BIG => {
                    let mb = message::MAX_OUT_BYTES / 1_000_000;
                    return fail(format!("Its files are over {mb} MB, more than Gmail sends")).await;
                }
                Err(e) if e.contains("not_found") => {
                    return fail(format!("{} isn't there any more", a.name)).await;
                }
                Err(e) => return Err(Error::Docs(e)),
            }
        }
        let replying = doc.data.get("replyTo").and_then(|r| r.get("$link")).and_then(Value::as_str);
        let original = match replying {
            Some(id) => self.one(EMAIL, json!({"$id": id, "gmailId": {"$exists": true}})).await?,
            None => None,
        };
        let answering = original.as_ref().map(|e| Answering {
            message_id: text(e, "messageId").unwrap_or_default().to_owned(),
            references: text(e, "inReplyTo").unwrap_or_default().to_owned(),
            subject: text(e, "subject").unwrap_or_default().to_owned(),
        });
        let thread = original.as_ref().and_then(|e| text(e, "threadId")).map(str::to_owned);
        let message_id = format!("<{}@moxon>", doc.id);

        let mut sent = None;
        if is_true(doc, "sendStarted") {
            // It may have gone before the rename to Moxon, under the name of then (#1598).
            for id in [message_id.clone(), format!("<{}@idealos>", doc.id)] {
                let q = format!("rfc822msgid:{id}");
                sent = self.call(move |g| g.list(None, 1, Some(&q))).await?.ids.into_iter().next();
                if sent.is_some() {
                    break;
                }
            }
        }
        let gmail_id = match sent {
            Some(id) => id,
            None => {
                let started = json!({"sendStarted": true}).as_object().cloned().expect("an object");
                self.docs.update(&doc.id, started).await?;
                let raw = message::compose(
                    &from,
                    &outgoing,
                    answering.as_ref(),
                    &message::rfc5322_date((self.clock)()),
                    &message_id,
                );
                match self.call(move |g| g.send(&raw, thread.as_deref())).await {
                    Ok(brief) => brief.id,
                    Err(Error::Gmail(gmail::Error::Unreachable(why))) => {
                        return Err(Error::Gmail(gmail::Error::Unreachable(why)));
                    }
                    Err(e) => return fail(e.to_string()).await,
                }
            }
        };
        // The document becomes Gmail's copy of what was sent.
        let gid = gmail_id.clone();
        let msg = self.call(move |g| g.message(&gid, true)).await?;
        let Some(mut data) = message::email_from(&msg) else {
            return fail("Gmail's copy couldn't be read".into()).await;
        };
        let gmail: Vec<String> = data
            .get("labels")
            .and_then(Value::as_array)
            .map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        data.extend(label_fields(&gmail, &gmail, false).into_iter().filter(|(_, v)| !v.is_null()));
        let new_thread = data.get("threadId").and_then(Value::as_str).map(str::to_owned);
        let patch = replacing(&doc.data, &data);
        self.docs.update(&doc.id, patch).await?;
        let old_thread = text(doc, "threadId").map(str::to_owned);
        self.refresh_threads(old_thread.into_iter().chain(new_thread)).await
    }

    /// The document attachment `index` of email `id` was opened as before, if
    /// it was (see [`Engine::note_opened`]).
    pub async fn opened_as(&self, id: &str, index: usize) -> Result<Option<String>> {
        let email = self.email(id).await?;
        Ok(email
            .data
            .get(ATTACHMENT_DOCS)
            .and_then(|d| d.get(index.to_string()))
            .and_then(Value::as_str)
            .map(str::to_owned))
    }

    /// Attachment `index` of email `id`: its name, type and bytes, fetched from
    /// Gmail (the message again, since an attachment's id there may change).
    pub async fn attachment(&self, id: &str, index: usize) -> Result<(String, String, Vec<u8>)> {
        let email = self.email(id).await?;
        let gid = text(&email, "gmailId").ok_or_else(|| Error::NotFound(id.to_owned()))?.to_owned();
        let msg = {
            let gid = gid.clone();
            self.call(move |g| g.message(&gid, true)).await?
        };
        let found = message::attachments(&msg)
            .into_iter()
            .nth(index)
            .ok_or_else(|| Error::NotFound(format!("{id}'s attachment {index}")))?;
        let field = |k: &str| found.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let (name, mime, part) = (field("name"), field("type"), field("part"));
        if part.is_empty() {
            return Err(Error::NotFound(format!("{id}'s attachment {index}")));
        }
        let bytes = self.call(move |g| g.attachment(&gid, &part)).await?;
        Ok((name, mime, bytes))
    }

    /// Attachment `index` of email `id` is document `doc` now: opening it again
    /// opens that, and fetches nothing.
    pub async fn note_opened(&self, id: &str, index: usize, doc: &str) -> Result<()> {
        let mut docs = Map::new();
        docs.insert(index.to_string(), doc.into());
        let mut patch = Map::new();
        patch.insert(ATTACHMENT_DOCS.into(), Value::Object(docs));
        self.docs.update(id, patch).await?;
        Ok(())
    }

    /// Email `id`.
    async fn email(&self, id: &str) -> Result<Doc> {
        self.one(EMAIL, json!({"$id": id})).await?.ok_or_else(|| Error::NotFound(id.to_owned()))
    }

    /// Threads newest first (for tests and tools).
    pub async fn threads(&self, filter: Value) -> Result<Vec<Doc>> {
        let q = Query {
            order_by: vec![OrderBy("date".into(), Direction::Desc)],
            limit: Some(1000),
            ..query(THREAD, filter)
        };
        Ok(self.docs.query(q).await?)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::fake::Fake;

    use crate::docs::StoreDocs;

    fn engine(fake: &Arc<Fake>) -> Engine<StoreDocs> {
        Engine::new(StoreDocs::new(), fake.clone())
            .with_pace(Duration::ZERO)
            .with_clock(|| crate::fake::NEWEST)
    }

    fn has(doc: &Doc, label: &str) -> bool {
        labels_of(doc).iter().any(|l| l == label)
    }

    async fn count(e: &Engine<StoreDocs>, t: &str) -> usize {
        e.all(t, json!({})).await.unwrap().len()
    }

    /// Every document's id and when it last changed: unchanged means nothing was written.
    async fn versions(e: &Engine<StoreDocs>) -> Vec<(String, i64)> {
        let mut all = Vec::new();
        for t in [EMAIL, THREAD, LABEL, ACCOUNT] {
            all.extend(e.all(t, json!({})).await.unwrap().into_iter().map(|d| (d.id, d.updated)));
        }
        all
    }

    fn quiet(_: Progress) {}

    #[tokio::test]
    async fn a_full_sync_stores_every_message_thread_and_label() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        let seen = RefCell::new(Vec::new());
        let address = e.sync(&|p| seen.borrow_mut().push(p)).await.unwrap();
        assert_eq!(address, "you@example.com");
        assert_eq!(seen.borrow().last(), Some(&Progress::items(12, Some(12))));
        assert_eq!((count(&e, EMAIL).await, count(&e, THREAD).await, count(&e, LABEL).await), (12, 10, 10));

        let inbox = e.threads(json!({"labels": {"$contains": "INBOX"}})).await.unwrap();
        assert_eq!(inbox.len(), 8);
        let lunch = &inbox[0];
        assert_eq!(lunch.data["subject"], "Lunch on Friday?");
        assert_eq!((lunch.data["count"].as_u64(), lunch.data["unread"].as_u64()), (Some(3), Some(1)));
        let who: Vec<&str> =
            lunch.data["from"].as_array().unwrap().iter().map(|f| f["address"].as_str().unwrap()).collect();
        assert_eq!(who, ["rosa@example.com", "you@example.com"]);
        assert_eq!(lunch.data["labels"], json!(["INBOX", "SENT", "UNREAD"]));
        let account = e.account().await.unwrap().unwrap();
        assert_eq!(account.data["historyId"], fake.profile().unwrap().history_id.as_str());

        // Syncing again with nothing new writes nothing.
        let before = versions(&e).await;
        e.sync(&quiet).await.unwrap();
        assert_eq!(versions(&e).await, before);
    }

    #[tokio::test]
    async fn an_invites_calendar_is_fetched_and_older_mails_once() {
        let fake = Arc::new(Fake::sample());
        fake.deliver_sample_invite();
        let e = engine(&fake);
        e.sync(&|_| {}).await.unwrap();
        let invited = async || {
            e.one(EMAIL, json!({"subject": "Invitation: Design review: Calendar"})).await.unwrap().unwrap()
        };
        let mail = invited().await;
        assert_eq!(mail.data["invite"]["uid"], "review@google.com");
        assert_eq!(mail.data["invite"]["method"], "REQUEST");

        // One stored before invites were fetched gets its own, once.
        let forget = json!({"invite": null}).as_object().cloned().unwrap();
        e.docs.update(&mail.id, forget.clone()).await.unwrap();
        e.read_old_invites().await.unwrap();
        assert_eq!(invited().await.data["invite"]["uid"], "review@google.com");
        e.docs.update(&mail.id, forget).await.unwrap();
        e.read_old_invites().await.unwrap();
        assert!(invited().await.data.get("invite").is_none(), "not looked for again");
    }

    #[tokio::test]
    async fn an_attachment_is_fetched_to_open_and_the_document_it_became_is_kept() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let hike = e.one(EMAIL, json!({"subject": "Photos from the hike"})).await.unwrap().unwrap();
        assert_eq!(hike.data["attachments"][1]["name"], "trail-map.pdf");
        assert_eq!(e.opened_as(&hike.id, 1).await.unwrap(), None, "not opened yet");

        let (name, mime, bytes) = e.attachment(&hike.id, 1).await.unwrap();
        assert_eq!((name.as_str(), mime.as_str()), ("trail-map.pdf", "application/pdf"));
        assert!(bytes.starts_with(b"%PDF-"), "the fake's PDFs are PDFs");
        assert!(matches!(e.attachment(&hike.id, 5).await, Err(Error::NotFound(_))));
        assert!(matches!(e.attachment("nobody", 0).await, Err(Error::NotFound(_))));

        // Opened as a document: the email remembers it, through a full sync too.
        e.note_opened(&hike.id, 1, "doc-1").await.unwrap();
        assert_eq!(e.opened_as(&hike.id, 1).await.unwrap().as_deref(), Some("doc-1"));
        assert_eq!(e.opened_as(&hike.id, 0).await.unwrap(), None);
        e.full_sync(&quiet).await.unwrap();
        assert_eq!(e.opened_as(&hike.id, 1).await.unwrap().as_deref(), Some("doc-1"));
    }

    #[tokio::test]
    async fn later_syncs_follow_the_history() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();

        let new = fake.deliver("Ada <ada@example.com>", "Hello", "Hi there");
        e.sync(&quiet).await.unwrap();
        assert_eq!(count(&e, EMAIL).await, 13);
        let thread = e.one(THREAD, json!({"threadId": new.thread_id})).await.unwrap().unwrap();
        assert_eq!(thread.data["unread"], 1);

        // Read elsewhere (Gmail's own app, say), then deleted.
        fake.modify(std::slice::from_ref(&new.id), &[], &["UNREAD".into()]).unwrap();
        e.sync(&quiet).await.unwrap();
        let email = e.one(EMAIL, json!({"gmailId": new.id})).await.unwrap().unwrap();
        assert_eq!(email.data["read"], true);
        assert_eq!(
            e.one(THREAD, json!({"threadId": new.thread_id})).await.unwrap().unwrap().data["unread"],
            0
        );
        fake.delete(&new.id);
        e.sync(&quiet).await.unwrap();
        assert_eq!(count(&e, EMAIL).await, 12);
        assert!(e.one(THREAD, json!({"threadId": new.thread_id})).await.unwrap().is_none());

        // Added and deleted between two syncs: never stored.
        let brief = fake.deliver("Ada <ada@example.com>", "Oops", "Ignore that");
        fake.delete(&brief.id);
        e.sync(&quiet).await.unwrap();
        assert_eq!(count(&e, EMAIL).await, 12);
    }

    #[tokio::test]
    async fn expired_history_means_a_full_sync_without_duplicates() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let photos = fake.messages().into_iter().find(|m| m.subject == "Photos from the hike").unwrap();
        fake.modify(std::slice::from_ref(&photos.id), &["STARRED".into()], &[]).unwrap();
        fake.expire_history();
        e.sync(&quiet).await.unwrap();
        assert_eq!((count(&e, EMAIL).await, count(&e, THREAD).await), (12, 10));
        let email = e.one(EMAIL, json!({"gmailId": photos.id})).await.unwrap().unwrap();
        assert!(labels_of(&email).contains(&"STARRED".to_string()), "labels are refreshed");
    }

    /// What the Mail app does to change a thread: each email's labels, marked pending.
    async fn app_labels(e: &Engine<StoreDocs>, thread: &Doc, add: &[&str], remove: &[&str]) {
        for m in e.all(EMAIL, json!({"threadId": thread.data["threadId"]})).await.unwrap() {
            let mut labels: Vec<String> =
                labels_of(&m).into_iter().filter(|l| !remove.contains(&l.as_str())).collect();
            for a in add {
                if !labels.iter().any(|l| l == a) {
                    labels.push(a.to_string());
                }
            }
            let read = !labels.iter().any(|l| l == "UNREAD");
            let patch =
                json!({"labels": labels, "read": read, "pending": true}).as_object().cloned().unwrap();
            e.docs.update(&m.id, patch).await.unwrap();
        }
    }

    /// What the Mail app does to send: an outbox email.
    async fn app_send(e: &Engine<StoreDocs>, data: Value) -> String {
        let mut data = data.as_object().cloned().unwrap();
        data.insert("outbox".into(), true.into());
        data.insert("from".into(), json!({"address": "you@example.com"}));
        data.insert("date".into(), json!(crate::fake::NEWEST + 3_600_000));
        data.insert("labels".into(), json!(["SENT"]));
        e.docs.create(EMAIL, data).await.unwrap().id
    }

    async fn thread(e: &Engine<StoreDocs>, subject: &str) -> Doc {
        e.threads(json!({"subject": subject})).await.unwrap().remove(0)
    }

    #[test]
    fn gmails_labels_and_pending_changes_merge() {
        let doc = |labels: &[&str], gmail: &[&str], pending: bool| Doc {
            id: "e".into(),
            doc_type: EMAIL.into(),
            created: 0,
            updated: 0,
            data: json!({"labels": labels, "gmailLabels": gmail, "pending": pending})
                .as_object()
                .cloned()
                .unwrap(),
        };
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Not pending: Gmail's word.
        assert_eq!(
            merged(Some(&doc(&["INBOX"], &["INBOX"], false)), &v(&["INBOX", "STARRED"])),
            (v(&["INBOX", "STARRED"]), false)
        );
        // Archived here, read in Gmail meanwhile: both.
        let archived = doc(&["UNREAD"], &["INBOX", "UNREAD"], true);
        assert_eq!(merged(Some(&archived), &v(&["INBOX"])), (v(&[]), true));
        // Gmail did the same already: nothing left to tell it.
        assert_eq!(merged(Some(&archived), &v(&["UNREAD"])), (v(&["UNREAD"]), false));
    }

    #[tokio::test]
    async fn the_apps_changes_reach_gmail_and_threads_follow() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let lunch = thread(&e, "Lunch on Friday?").await;

        // Archive and read the whole thread, as the app does.
        app_labels(&e, &lunch, &[], &["INBOX", "UNREAD"]).await;
        e.push().await.unwrap();
        let t = e.one(THREAD, json!({"$id": lunch.id})).await.unwrap().unwrap();
        assert_eq!((t.data["labels"].clone(), t.data["unread"].as_u64()), (json!(["SENT"]), Some(0)));
        assert!(
            fake.messages()
                .iter()
                .filter(|m| m.thread_id == lunch.data["threadId"])
                .all(|m| !m.labels.contains(&"INBOX".into()))
        );
        for m in e.all(EMAIL, json!({"threadId": lunch.data["threadId"]})).await.unwrap() {
            assert_eq!(
                (m.data.get("pending"), m.data["gmailLabels"].clone()),
                (None, m.data["labels"].clone())
            );
        }
        // Gmail's history of it then changes no email or thread (only where the
        // account's history has got to).
        let mail = async |e: &Engine<StoreDocs>| {
            let mut v = Vec::new();
            for t in [EMAIL, THREAD] {
                v.extend(e.all(t, json!({})).await.unwrap().into_iter().map(|d| (d.id, d.updated)));
            }
            v
        };
        let before = mail(&e).await;
        e.sync(&quiet).await.unwrap();
        assert_eq!(mail(&e).await, before);

        // Trash the bookshop's email: Gmail's own trash.
        let shop = thread(&e, "Your order has shipped").await;
        app_labels(&e, &shop, &["TRASH"], &["INBOX"]).await;
        e.push().await.unwrap();
        let t = e.one(THREAD, json!({"$id": shop.id})).await.unwrap().unwrap();
        assert_eq!(t.data["labels"], json!(["Label_1", "TRASH"]));
        assert!(
            fake.messages()
                .iter()
                .any(|m| m.subject == "Your order has shipped" && m.labels.contains(&"TRASH".into()))
        );
    }

    #[tokio::test]
    async fn changes_wait_for_gmail_and_gmails_own_meanwhile_are_kept() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let photos = thread(&e, "Photos from the hike").await;

        // Starred with no network: the thread shows it at once; Gmail hears later.
        fake.set_failing(Some(gmail::Error::Unreachable("offline".into())));
        app_labels(&e, &photos, &["STARRED"], &[]).await;
        assert!(matches!(e.push().await, Err(Error::Gmail(gmail::Error::Unreachable(_)))));
        let t = e.one(THREAD, json!({"$id": photos.id})).await.unwrap().unwrap();
        assert!(t.data["labels"].as_array().unwrap().contains(&json!("STARRED")));
        fake.set_failing(None);

        // Read in Gmail's own app meanwhile: both changes stand.
        let m = fake.messages().into_iter().find(|m| m.subject == "Photos from the hike").unwrap();
        fake.modify(std::slice::from_ref(&m.id), &[], &["UNREAD".into()]).unwrap();
        e.sync(&quiet).await.unwrap();
        let email = e.one(EMAIL, json!({"gmailId": m.id})).await.unwrap().unwrap();
        assert_eq!(
            (email.data["labels"].clone(), email.data["pending"].clone()),
            (json!(["INBOX", "IMPORTANT", "STARRED"]), json!(true))
        );
        e.push().await.unwrap();
        let m = fake.messages().into_iter().find(|x| x.id == m.id).unwrap();
        assert_eq!(m.labels, ["INBOX", "IMPORTANT", "STARRED"]);

        // A label Gmail doesn't have is refused, and put back.
        app_labels(&e, &photos, &["Label_99"], &[]).await;
        e.push().await.unwrap();
        let email = e.one(EMAIL, json!({"gmailId": m.id})).await.unwrap().unwrap();
        assert_eq!(
            (email.data["labels"].clone(), email.data.get("pending")),
            (json!(["INBOX", "IMPORTANT", "STARRED"]), None)
        );
        // The thread is as it was too, and Mail can say why.
        let t = e.one(THREAD, json!({"$id": photos.id})).await.unwrap().unwrap();
        assert!(!t.data["labels"].as_array().unwrap().contains(&json!("Label_99")));
        let refused = &e.account().await.unwrap().unwrap().data["refused"];
        assert_eq!(refused["subject"], "Photos from the hike");
        assert!(refused["at"].is_i64() && refused["why"].is_string(), "{refused}");
    }

    #[tokio::test]
    async fn an_outbox_emails_files_are_sent_with_it() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let picture = e.docs.put_blob(vec![7; 3000]).await.unwrap();
        let id = app_send(&e, json!({
            "to": [{"address": "rosa@example.com"}], "subject": "Paris", "text": "Look!", "threadId": "outbox-1",
            "attachments": [{"name": "Paris.jpg", "type": "image/jpeg", "blob": {"$blob": picture}}]
        }))
        .await;
        e.push().await.unwrap();
        let sent = e.one(EMAIL, json!({"$id": id})).await.unwrap().unwrap();
        assert!(sent.data.get("outbox").is_none(), "{:?}", sent.data);
        assert_eq!(sent.data["text"], "Look!");
        // Gmail's copy lists it (without the blob, which db may now let go).
        assert_eq!(sent.data["attachments"][0]["name"], "Paris.jpg");
        assert_eq!(sent.data["attachments"][0]["size"], 3000);
        assert!(sent.data["attachments"][0].get("blob").is_none());

        // One whose file is gone isn't sent, and says why.
        let gone = e.docs.put_blob(vec![9; 10]).await.unwrap();
        e.docs.1.borrow_mut().remove(&gone);
        let id = app_send(
            &e,
            json!({
                "to": [{"address": "rosa@example.com"}], "text": "x", "threadId": "outbox-2",
                "attachments": [{"name": "Gone.pdf", "type": "application/pdf", "blob": {"$blob": gone}}]
            }),
        )
        .await;
        e.push().await.unwrap();
        let held = e.one(EMAIL, json!({"$id": id})).await.unwrap().unwrap();
        assert_eq!(held.data["sendError"], "Gone.pdf isn't there any more");

        // Nor one with more than Gmail takes.
        let big = e.docs.put_blob(vec![1; message::MAX_OUT_BYTES / 2 + 1]).await.unwrap();
        let file = json!({"name": "Big.bin", "blob": {"$blob": big}});
        let id = app_send(&e, json!({
            "to": [{"address": "rosa@example.com"}], "text": "x", "threadId": "outbox-3", "attachments": [file, file]
        }))
        .await;
        e.push().await.unwrap();
        let held = e.one(EMAIL, json!({"$id": id})).await.unwrap().unwrap();
        assert_eq!(held.data["sendError"], "Its files are over 25 MB, more than Gmail sends");
    }

    #[tokio::test]
    async fn outbox_emails_are_sent_and_become_gmails_copies() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let lunch = thread(&e, "Lunch on Friday?").await;
        let emails = e.all(EMAIL, json!({"threadId": lunch.data["threadId"]})).await.unwrap();
        let last = emails.iter().max_by_key(|d| d.data["date"].as_i64()).unwrap();

        // A reply, in its thread from the start.
        let id = app_send(&e, json!({
            "to": [{"name": "Rosa Mendes", "address": "rosa@example.com"}], "subject": "Re: Lunch on Friday?",
            "text": "Great, see you!", "threadId": lunch.data["threadId"], "replyTo": {"$link": last.id}
        }))
        .await;
        e.push().await.unwrap();
        let sent = e.one(EMAIL, json!({"$id": id})).await.unwrap().unwrap();
        assert!(sent.data.get("outbox").is_none() && sent.data["gmailId"].is_string(), "{:?}", sent.data);
        assert_eq!(sent.data["threadId"], lunch.data["threadId"]);
        assert_eq!(sent.data["inReplyTo"], last.data["messageId"]);
        assert_eq!(e.one(THREAD, json!({"$id": lunch.id})).await.unwrap().unwrap().data["count"], 4);
        // Gmail's history of the send finds the same document.
        e.sync(&quiet).await.unwrap();
        assert_eq!(e.all(EMAIL, json!({"text": "Great, see you!"})).await.unwrap().len(), 1);

        // Something new, to yourself: its own thread, in the inbox.
        let id = app_send(&e, json!({"to": [{"address": "you@example.com"}], "subject": "Milk", "text": "Buy milk", "threadId": "outbox-1"})).await;
        e.push().await.unwrap();
        assert!(e.one(THREAD, json!({"threadId": "outbox-1"})).await.unwrap().is_none());
        let sent = e.one(EMAIL, json!({"$id": id})).await.unwrap().unwrap();
        let t = e.one(THREAD, json!({"threadId": sent.data["threadId"]})).await.unwrap().unwrap();
        assert_eq!(t.data["labels"], json!(["INBOX", "SENT", "UNREAD"]));
    }

    #[tokio::test]
    async fn a_send_that_cant_go_says_why_and_one_cut_short_isnt_repeated() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let before = fake.messages().len();

        let id =
            app_send(&e, json!({"to": [{"address": "not an address"}], "text": "x", "threadId": "outbox-1"}))
                .await;
        e.push().await.unwrap();
        let doc = e.one(EMAIL, json!({"$id": id})).await.unwrap().unwrap();
        assert_eq!(doc.data["sendError"], "“not an address” isn't an address");
        assert_eq!(fake.messages().len(), before, "nothing went");
        e.push().await.unwrap();
        assert_eq!(fake.messages().len(), before, "nor does it go again until asked");

        // Gmail took one, but maild stopped before it heard: found by its Message-ID.
        // Also when that was before the rename to Moxon.
        for (n, domain) in ["moxon", "idealos"].into_iter().enumerate() {
            let thread = format!("outbox-{}", n + 2);
            let id = app_send(&e, json!({"to": [{"address": "rosa@example.com"}], "subject": "Hi", "text": "Hello", "threadId": thread})).await;
            let outgoing = Outgoing {
                to: vec![message::Address { name: None, address: "rosa@example.com".into() }],
                subject: "Hi".into(),
                ..Default::default()
            };
            let raw = message::compose("you@example.com", &outgoing, None, "d", &format!("<{id}@{domain}>"));
            fake.send(&raw, None).unwrap();
            let started = json!({"sendStarted": true}).as_object().cloned().unwrap();
            e.docs.update(&id, started).await.unwrap();
            e.push().await.unwrap();
            assert_eq!(fake.messages().len(), before + 1 + n, "sent once");
            let doc = e.one(EMAIL, json!({"$id": id})).await.unwrap().unwrap();
            assert!(doc.data["gmailId"].is_string() && doc.data.get("outbox").is_none());
        }
    }

    #[tokio::test]
    async fn an_unsent_email_from_a_backup_waits_and_isnt_sent_twice() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let restored = |thread: &str| {
            json!({"to": [{"address": "rosa@example.com"}], "subject": "Hi", "text": "Hello", "threadId": thread,
                   "sendError": protocol::mail::RESTORED, "sendStarted": true})
        };
        let gone = app_send(&e, restored("outbox-1")).await;
        let raw = message::compose(
            "you@example.com",
            &Outgoing::default(),
            None,
            "d",
            &format!("<{gone}@idealos>"),
        );
        fake.send(&raw, None).unwrap();
        let waiting = app_send(&e, restored("outbox-2")).await;
        let before = fake.messages().len();
        e.push().await.unwrap();
        assert_eq!(fake.messages().len(), before, "nothing goes by itself");
        for t in ["outbox-1", "outbox-2"] {
            assert!(e.one(THREAD, json!({"threadId": t})).await.unwrap().is_some(), "{t} is shown");
        }
        // "Try again" on both: only the one Gmail doesn't have goes.
        for id in [&gone, &waiting] {
            let again = json!({"sendError": null}).as_object().cloned().unwrap();
            e.docs.update(id, again).await.unwrap();
        }
        e.push().await.unwrap();
        assert_eq!(fake.messages().len(), before + 1);
        for id in [&gone, &waiting] {
            let doc = e.one(EMAIL, json!({"$id": id})).await.unwrap().unwrap();
            assert!(doc.data["gmailId"].is_string() && doc.data.get("outbox").is_none());
        }
    }

    #[tokio::test]
    async fn a_full_sync_cut_short_resumes_without_fetching_again() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        fake.limit_fetches(Some(5));
        assert!(matches!(e.sync(&quiet).await, Err(Error::Gmail(gmail::Error::Unreachable(_)))));
        assert_eq!(count(&e, EMAIL).await, 5);
        let account = e.account().await.unwrap().unwrap();
        assert!(account.data.get("historyId").is_none() && account.data["fullSync"]["from"].is_string());
        let first_from = account.data["fullSync"]["from"].clone();

        // Starred in Gmail before the sync resumes, one it already has.
        let newest = fake.messages().last().unwrap().clone();
        fake.modify(std::slice::from_ref(&newest.id), &["STARRED".into()], &[]).unwrap();

        fake.limit_fetches(None);
        let before = fake.fetched();
        e.sync(&quiet).await.unwrap();
        assert_eq!(fake.fetched() - before, 7, "only the 7 it didn't have");
        assert_eq!(count(&e, EMAIL).await, 12);
        let account = e.account().await.unwrap().unwrap();
        assert_eq!((account.data["historyId"].clone(), account.data.get("fullSync")), (first_from, None));
        // The history from where it first began brings the star.
        e.sync(&quiet).await.unwrap();
        let email = e.one(EMAIL, json!({"gmailId": newest.id})).await.unwrap().unwrap();
        assert!(labels_of(&email).contains(&"STARRED".to_string()));
    }

    #[tokio::test]
    async fn older_mail_is_backfilled_a_batch_at_a_time_and_counted() {
        // More mail than a first sync takes: 2,000 newest, then the rest.
        let fake = Arc::new(Fake::new("you@example.com"));
        for i in 0..(FULL_SYNC_MESSAGES as i64 + 250) {
            let labels: &[&str] = if i % 2 == 0 { &["INBOX"] } else { &["Label_9"] };
            fake.deliver_at(
                "Ada <ada@example.com>",
                &format!("Message {i}"),
                "Hi",
                crate::fake::NEWEST - 3_600_000 * (3000 - i),
                labels,
                None,
            );
        }
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        assert_eq!(count(&e, EMAIL).await, FULL_SYNC_MESSAGES as usize);
        // All 1,125 in the inbox, then the newest 875 of the rest: every
        // message back to number 500 (the inbox's older ones besides).
        let inbox = e.all(EMAIL, json!({"labels": {"$contains": "INBOX"}})).await.unwrap();
        assert_eq!(inbox.len(), (FULL_SYNC_MESSAGES as usize + 250) / 2);
        let b = e.backfill_state().await.unwrap();
        let oldest_first = crate::fake::NEWEST - 3_600_000 * (3000 - 500);
        assert_eq!(b["before"], oldest_first, "where the newest messages reached, not the inbox");

        let mut steps = 0;
        while e.backfill().await.unwrap() {
            steps += 1;
            assert!(steps < 10);
        }
        assert_eq!(steps, 3, "the 250 older ones not in the inbox, 100 at a time");
        assert_eq!(count(&e, EMAIL).await, FULL_SYNC_MESSAGES as usize + 250);
        assert_eq!(e.backfill_state().await.unwrap()["done"], true);
        assert!(!e.backfill().await.unwrap(), "and nothing more");

        e.note_stored().await.unwrap();
        let stored = e.account().await.unwrap().unwrap().data["stored"].clone();
        assert_eq!(stored["emails"], FULL_SYNC_MESSAGES as u64 + 250);
        assert!(stored["bytes"].as_u64().unwrap() > 100_000, "{stored}");
    }

    #[tokio::test]
    async fn the_mail_stored_is_counted_at_most_every_fifteen_minutes() {
        // Counting reads every email, and syncs come every minute.
        let fake = Arc::new(Fake::new("you@example.com"));
        for i in 0..3 {
            fake.deliver("Ada <ada@example.com>", &format!("Message {i}"), "Hi");
        }
        let now = std::rc::Rc::new(Cell::new(crate::fake::NEWEST));
        let clock = now.clone();
        let e = engine(&fake).with_clock(move || clock.get());
        let stored = async |e: &Engine<StoreDocs>| {
            e.account().await.unwrap().unwrap().data["stored"]["emails"].clone()
        };
        e.sync(&quiet).await.unwrap();
        e.note_stored().await.unwrap();
        assert_eq!(stored(&e).await, 3);

        for i in 3..5 {
            fake.deliver("Ada <ada@example.com>", &format!("Message {i}"), "Hi");
        }
        e.sync(&quiet).await.unwrap();
        now.set(now.get() + STORED_EVERY_MS - 1);
        e.note_stored().await.unwrap();
        assert_eq!(stored(&e).await, 3, "not counted again yet");

        now.set(now.get() + 1);
        e.note_stored().await.unwrap();
        assert_eq!(stored(&e).await, 5, "counted again fifteen minutes on");
    }

    #[tokio::test]
    async fn a_count_that_fails_waits_fifteen_minutes_too() {
        // Regression (Pi, 2026-12-10): a failing count was tried after every sync.
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.deliver("Ada <ada@example.com>", "Message", "Hi");
        let now = std::rc::Rc::new(Cell::new(crate::fake::NEWEST));
        let clock = now.clone();
        let e = engine(&fake).with_clock(move || clock.get());
        e.sync(&quiet).await.unwrap();
        let break_count = |sql: &str| e.docs.0.borrow().connection().execute_batch(sql).unwrap();
        break_count("ALTER TABLE doc_state RENAME TO doc_state_away");
        assert!(e.note_stored().await.is_err());
        break_count("ALTER TABLE doc_state_away RENAME TO doc_state");

        now.set(now.get() + STORED_EVERY_MS - 1);
        e.note_stored().await.unwrap();
        assert!(e.account().await.unwrap().unwrap().data.get("stored").is_none(), "not tried again yet");
        now.set(now.get() + 1);
        e.note_stored().await.unwrap();
        assert_eq!(e.account().await.unwrap().unwrap().data["stored"]["emails"], 1);
    }

    #[tokio::test]
    async fn a_full_sync_fetches_the_inbox_first_and_shows_it_as_it_goes() {
        let fake = Arc::new(Fake::sample());
        let in_inbox = fake.messages().iter().filter(|m| m.labels.iter().any(|l| l == "INBOX")).count();
        assert!(in_inbox < fake.messages().len());
        let e = engine(&fake);
        // Cut short (Gmail's quota) just after the inbox.
        fake.limit_fetches(Some(in_inbox as u32));
        assert!(e.sync(&quiet).await.is_err());
        let emails = e.all(EMAIL, json!({})).await.unwrap();
        assert_eq!(emails.len(), in_inbox);
        assert!(emails.iter().all(|m| has(m, "INBOX")), "only the inbox so far");
        // And its threads are there to read, though the sync isn't done.
        let threads = e.threads(json!({"labels": {"$contains": "INBOX"}})).await.unwrap();
        assert_eq!(threads.len(), 8);
        assert_eq!(threads[0].data["subject"], "Lunch on Friday?");

        fake.limit_fetches(None);
        e.sync(&quiet).await.unwrap();
        assert_eq!((count(&e, EMAIL).await, count(&e, THREAD).await), (12, 10));
    }

    #[tokio::test]
    async fn threads_show_in_batches_during_a_full_sync() {
        let fake = Arc::new(Fake::new("you@example.com"));
        for i in 0..50 {
            fake.deliver_at(
                "Ada <ada@example.com>",
                &format!("Message {i}"),
                "Hi",
                crate::fake::NEWEST - i,
                &["INBOX"],
                None,
            );
        }
        let e = engine(&fake);
        // Cut short at 45: the 40 of two whole batches were shown before it
        // stopped, and the last 5 when it did.
        fake.limit_fetches(Some(45));
        let seen = RefCell::new(Vec::new());
        assert!(e.sync(&|p| seen.borrow_mut().push(p)).await.is_err());
        assert_eq!(count(&e, THREAD).await, 45);
        assert_eq!(seen.borrow().last(), Some(&Progress::items(40, Some(50))));
        let account = e.account().await.unwrap().unwrap();
        assert!(account.data.get("progress").is_none(), "progress isn't kept in the account");
    }

    #[tokio::test]
    async fn fetches_are_paced() {
        let fake = Arc::new(Fake::sample());
        let pace = Duration::from_millis(20);
        let e = Engine::new(StoreDocs::new(), fake.clone() as Arc<dyn Gmail>).with_pace(pace);
        let start = std::time::Instant::now();
        e.sync(&quiet).await.unwrap();
        let fetched = fake.fetched();
        assert_eq!(fetched, 12);
        assert!(start.elapsed() >= pace * (fetched - 1), "{:?}", start.elapsed());
    }

    #[tokio::test]
    async fn the_backfill_gets_past_inbox_mail_it_already_has() {
        // A full sync's worth of old inbox mail, and newer mail that isn't.
        let fake = Arc::new(Fake::new("you@example.com"));
        let hour = 3_600_000;
        let at = |i: i64| crate::fake::NEWEST - hour * (3000 - i);
        for i in 0..(FULL_SYNC_MESSAGES as i64 + 100) {
            let labels: &[&str] = if i < FULL_SYNC_MESSAGES as i64 { &["INBOX"] } else { &["Label_9"] };
            fake.deliver_at("Ada <ada@example.com>", &format!("Message {i}"), "Hi", at(i), labels, None);
        }
        let e = engine(&fake).with_clock(move || crate::fake::NEWEST);
        e.sync(&quiet).await.unwrap();
        let emails = e.all_of(EMAIL, json!({}), LABEL_FIELDS).await.unwrap();
        assert_eq!(emails.len(), FULL_SYNC_MESSAGES as usize);
        assert!(emails.iter().all(|m| has(m, "INBOX")), "the inbox took the whole sync");
        assert_eq!(
            e.backfill_state().await.unwrap()["before"],
            crate::fake::NEWEST,
            "so it goes back from now"
        );

        let mut steps = 0;
        while e.backfill().await.unwrap() {
            steps += 1;
            assert!(steps < 10, "it stalled");
        }
        assert_eq!(count(&e, EMAIL).await, FULL_SYNC_MESSAGES as usize + 100);
        assert_eq!(e.backfill_state().await.unwrap()["done"], true);
    }

    #[tokio::test]
    async fn the_backfill_can_stop_at_a_date_or_be_off() {
        let fake = Arc::new(Fake::new("you@example.com"));
        for i in 0..(FULL_SYNC_MESSAGES as i64 + 50) {
            fake.deliver_at(
                "Ada <ada@example.com>",
                "Hi",
                "Hi",
                crate::fake::NEWEST - 3_600_000 * (3000 - i),
                &["INBOX"],
                None,
            );
        }
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        e.set_backfill(json!({"off": true})).await.unwrap();
        assert!(!e.backfill().await.unwrap());
        // Back only 20 hours before where the first sync reached.
        let before = e.backfill_state().await.unwrap()["before"].as_i64().unwrap();
        e.set_backfill(json!({"off": null, "since": before - 20 * 3_600_000})).await.unwrap();
        while e.backfill().await.unwrap() {}
        assert_eq!(count(&e, EMAIL).await, FULL_SYNC_MESSAGES as usize + 20);
        assert_eq!(e.backfill_state().await.unwrap()["done"], true);
    }

    #[tokio::test]
    async fn mail_older_than_the_day_kept_is_removed_here_but_not_from_gmail() {
        let fake = Arc::new(Fake::new("you@example.com"));
        for i in 0..30i64 {
            fake.deliver_at(
                "Ada <ada@example.com>",
                &format!("Message {i}"),
                "Hi",
                crate::fake::NEWEST - 3_600_000 * (30 - i),
                &["INBOX"],
                None,
            );
        }
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        assert_eq!((count(&e, EMAIL).await, count(&e, THREAD).await), (30, 30));
        assert_eq!(e.prune().await.unwrap(), 0, "all within the default year");
        // One old email has a change not yet told to Gmail: it stays.
        let old = e.one(EMAIL, json!({"subject": "Message 0"})).await.unwrap().unwrap();
        e.docs.update(&old.id, json!({"pending": true}).as_object().cloned().unwrap()).await.unwrap();
        // Keep the newest 10 hours: messages 20 to 29.
        e.set_backfill(json!({"since": crate::fake::NEWEST - 3_600_000 * 10})).await.unwrap();
        let mut removed = 0;
        loop {
            let n = e.prune().await.unwrap();
            if n == 0 {
                break;
            }
            removed += n;
        }
        assert_eq!(removed, 19);
        assert_eq!((count(&e, EMAIL).await, count(&e, THREAD).await), (11, 11), "their threads go too");
        assert_eq!(fake.messages().len(), 30, "Gmail keeps them all");
        // A sync after doesn't bring them back.
        e.sync(&quiet).await.unwrap();
        assert_eq!(count(&e, EMAIL).await, 11);
    }

    #[tokio::test]
    async fn the_last_year_is_kept_unless_told_otherwise_and_the_window_moves() {
        const DAY: i64 = 86_400_000;
        let fake = Arc::new(Fake::new("you@example.com"));
        for (subject, days_ago) in [("Old", 400), ("Spring", 200), ("Recent", 10)] {
            let at = crate::fake::NEWEST - DAY * days_ago;
            fake.deliver_at("Ada <ada@example.com>", subject, "Hi", at, &["INBOX"], None);
        }
        let now = std::rc::Rc::new(Cell::new(crate::fake::NEWEST));
        let clock = now.clone();
        let e = engine(&fake).with_clock(move || clock.get());
        e.sync(&quiet).await.unwrap();
        let subjects = async |e: &Engine<StoreDocs>| {
            let mut s: Vec<String> = e
                .all(EMAIL, json!({}))
                .await
                .unwrap()
                .iter()
                .map(|d| d.data["subject"].to_string())
                .collect();
            s.sort();
            s.join(" ")
        };
        // "All mail", chosen: nothing goes.
        e.set_backfill(json!({"all": true})).await.unwrap();
        assert_eq!(e.prune().await.unwrap(), 0);
        // Nothing chosen: the last 365 days.
        e.set_backfill(json!({"all": null})).await.unwrap();
        assert_eq!(e.prune().await.unwrap(), 1);
        assert_eq!(subjects(&e).await, r#""Recent" "Spring""#);
        // 180 days on, the window has moved past Spring too.
        now.set(now.get() + DAY * 180);
        assert_eq!(e.prune().await.unwrap(), 1);
        assert_eq!(subjects(&e).await, r#""Recent""#);
        // The last 5 days, chosen.
        now.set(crate::fake::NEWEST);
        e.set_backfill(json!({"keepDays": 5})).await.unwrap();
        assert_eq!(e.prune().await.unwrap(), 1);
        assert_eq!(subjects(&e).await, "");
    }

    #[tokio::test]
    async fn old_mail_is_removed_oldest_first() {
        // Ordered by date, the query uses the date index. (Synced newest first,
        // creation order is the reverse of it.)
        let fake = Arc::new(Fake::new("you@example.com"));
        let total = PRUNE_BATCH as i64 + 100;
        let at = |i: i64| crate::fake::NEWEST - 3_600_000 * (total - i);
        for i in 0..total {
            fake.deliver_at("Ada <ada@example.com>", &format!("Message {i}"), "Hi", at(i), &["INBOX"], None);
        }
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        e.set_backfill(json!({"since": crate::fake::NEWEST})).await.unwrap();
        assert_eq!(e.prune().await.unwrap(), PRUNE_BATCH);
        let mut left: Vec<i64> =
            e.all(EMAIL, json!({})).await.unwrap().iter().map(|d| d.data["date"].as_i64().unwrap()).collect();
        left.sort();
        assert_eq!(left, (PRUNE_BATCH as i64..total).map(at).collect::<Vec<_>>(), "the newest 100 are left");
    }

    #[tokio::test]
    async fn gmail_unreachable_leaves_the_documents_alone() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        fake.deliver("Ada <ada@example.com>", "Hello", "Hi");
        fake.set_failing(Some(gmail::Error::Unreachable("offline".into())));
        let before = versions(&e).await;
        assert!(matches!(e.sync(&quiet).await, Err(Error::Gmail(gmail::Error::Unreachable(_)))));
        assert_eq!(versions(&e).await, before);
        fake.set_failing(None);
        e.sync(&quiet).await.unwrap();
        assert_eq!(count(&e, EMAIL).await, 13, "and catches up after");
    }

    #[tokio::test]
    async fn another_account_replaces_the_old_ones_mail() {
        let fake = Arc::new(Fake::sample());
        let e = engine(&fake);
        e.sync(&quiet).await.unwrap();
        let other = Arc::new(Fake::new("someone@example.org"));
        other.deliver("Ada <ada@example.com>", "Hi", "Hello");
        let e2 = Engine::new(e.docs, other.clone() as Arc<dyn Gmail>);
        assert_eq!(e2.full_sync(&quiet).await.unwrap(), "someone@example.org");
        assert_eq!((count(&e2, EMAIL).await, count(&e2, THREAD).await, count(&e2, LABEL).await), (1, 1, 8));
    }
}
