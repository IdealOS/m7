//! Keeping feeds fresh: which are due, fetching them, and turning what they
//! say into documents.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use fetch::{Fetched, Request};
use protocol::db::{Direction, Doc, OrderBy, Query};
use protocol::feed::{FeedStatus, MAX_BACKOFF_SECS, REFRESH_SECS};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::docs::Docs;
use crate::state::{FeedState, State};
use crate::worker::{Item, Parsed};
use fetch::helper::Fetch;

pub const FEED: &str = "Feed";
pub const FEED_ITEM: &str = "FeedItem";

/// The most items kept of one feed: past it, the oldest go (starred ones and
/// those still in the feed stay).
pub const KEEP_ITEMS: usize = 500;
/// How long a read item is kept, in ms: older read ones go (starred ones and
/// those still in the feed stay).
pub const KEEP_READ_MS: i64 = 90 * 24 * 3600 * 1000;

/// How long to wait after the first failure, in seconds; it doubles with each.
pub const FIRST_BACKOFF_SECS: u64 = 5 * 60;

/// What's asked for, as `Accept`.
const ACCEPT: &str = "application/rss+xml, application/atom+xml, application/feed+json, \
    application/rdf+xml;q=0.9, application/xml;q=0.8, text/xml;q=0.8, application/json;q=0.8, \
    text/html;q=0.5, */*;q=0.1";

/// Which version of how feeds are read made the items kept. Raise it when a
/// change to the worker changes the HTML it makes for an item (enclosures
/// became pictures in 2): each feed is then fetched in full once more, and
/// items still in it whose HTML differs get the new HTML, and their pictures.
pub const PARSER_VERSION: u32 = 2;

/// What a web page that names no feed Feeds can follow says.
pub const NO_FEED_FOUND: &str = "This page doesn't name a feed Feeds can read.";

/// Reads a fetched feed: the sandboxed worker, or the parser itself in tests.
pub type Read = Arc<dyn Fn(&str, &[u8]) -> Result<Parsed, String> + Send + Sync>;

pub struct Engine<D: Docs> {
    pub docs: D,
    fetch: Arc<dyn Fetch + Send + Sync>,
    read: Read,
    state: RefCell<State>,
    pictures: RefCell<Pictures>,
    clock: Box<dyn Fn() -> i64>,
}

/// Most pictures fetched for one feed in one refresh. The items left wait for
/// the next, newest first, so a feed's first fetch doesn't take an hour.
pub const PICTURES_PER_REFRESH: usize = 40;
/// The most full articles fetched for a feed with `fullArticles` in one
/// refresh, newest items first. The rest follow at later refreshes.
pub const ARTICLES_PER_REFRESH: usize = 10;
/// What an item's page is asked for as.
const ACCEPT_PAGE: &str = "text/html, application/xhtml+xml;q=0.9, */*;q=0.1";
/// How many times a picture that couldn't be fetched (a timeout, a busy
/// server) is tried before its item gives up on it.
pub const PICTURE_TRIES: u32 = 3;
/// Most pictures remembered, fetched or failed; past it they're forgotten.
const PICTURES_KEPT: usize = 4096;

/// The pictures fetched lately, so the same one in many items (a feed's logo)
/// is fetched once, and one fetched before its item was finished isn't
/// fetched again.
#[derive(Default)]
struct Pictures {
    /// Blob hashes by URL.
    got: HashMap<String, String>,
    /// Failed tries by URL, of pictures worth trying again.
    tries: HashMap<String, u32>,
    /// Pictures too big to fetch unasked, with their sizes in bytes (0 when
    /// unknown), by URL.
    big: HashMap<String, u64>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// What an `http:` feed says when its `https:` version doesn't work.
pub const NO_HTTPS: &str = "Feeds needs an https:// address, and this site doesn't offer one.";

/// Whether `url` is plain `http:`, which is never fetched.
pub fn is_http(url: &str) -> bool {
    url.trim().get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://"))
}

/// Whether `url` is a web address (`https:` or `http:`).
pub fn is_web(url: &str) -> bool {
    let url = url.trim();
    is_http(url) || url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"))
}

/// A feed's address as feeds are compared: scheme, case and a final slash
/// ignored, as the Feeds app does.
fn same_feed(url: &str) -> String {
    let u = url.trim().to_ascii_lowercase();
    let u = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://")).unwrap_or(&u);
    u.trim_end_matches('/').to_string()
}

/// A feed's address as fetched: an `http:` one is tried once as `https:`.
pub fn fetch_url(url: &str) -> String {
    let url = url.trim();
    match url.get(..7) {
        Some(s) if s.eq_ignore_ascii_case("http://") => format!("https://{}", &url[7..]),
        _ => url.to_string(),
    }
}

/// What the user sees for a failed fetch.
fn words(e: &fetch::Error) -> String {
    use fetch::Error::*;
    match e {
        BadUrl(why) => format!("This address can't be fetched ({why})."),
        Dns(_) => "The server couldn't be found. Check the address, or the network.".into(),
        Forbidden(_) => "This address is on a private network, which Feeds doesn't fetch.".into(),
        Connect(_) => "Couldn't connect to the server securely.".into(),
        Timeout => "The server took too long to answer.".into(),
        TooBig => "The feed is too big.".into(),
        Redirects(_) => "The server redirected too many times.".into(),
        Protocol(_) => "The server's answer didn't make sense.".into(),
    }
}

fn status_words(status: u16) -> String {
    match status {
        401 | 403 => format!("The server refused to send the feed ({status})."),
        404 | 410 => format!("There's no feed at this address any more ({status})."),
        429 => "The server asked Feeds to slow down (429).".into(),
        500..=599 => format!("The server had a problem ({status})."),
        _ => format!("The server answered {status}."),
    }
}

/// `Retry-After` in seconds, if it's a number (a date is ignored).
fn retry_after(v: Option<&str>) -> Option<u64> {
    v?.trim().parse().ok()
}

fn put(m: &mut Map<String, Value>, k: &str, v: &str) {
    if !v.is_empty() {
        m.insert(k.into(), Value::String(v.into()));
    }
}

impl<D: Docs> Engine<D> {
    pub fn new(docs: D, fetch: Arc<dyn Fetch + Send + Sync>, read: Read, state: State) -> Engine<D> {
        Engine {
            docs,
            fetch,
            read,
            state: RefCell::new(state),
            pictures: RefCell::default(),
            clock: Box::new(now_ms),
        }
    }

    pub fn with_clock(mut self, clock: impl Fn() -> i64 + 'static) -> Engine<D> {
        self.clock = Box::new(clock);
        self
    }

    /// Fetch every feed that's due (with `force`, every feed), or only
    /// `only`. Feeds deleted since have their items deleted. Returns when the
    /// next feed falls due, in ms.
    pub async fn refresh(&self, only: Option<&str>, force: bool) -> Result<Option<i64>, String> {
        let feeds = self.docs.query(Query { limit: Some(10_000), ..Query::all(FEED) }).await?;
        self.forget_deleted(&feeds).await;
        for feed in &feeds {
            if only.is_some_and(|id| id != feed.id) {
                continue;
            }
            let Some(url) = feed.data.get("url").and_then(Value::as_str) else { continue };
            let due = {
                let mut state = self.state.borrow_mut();
                let st = state.feeds.entry(feed.id.clone()).or_default();
                if st.url != url {
                    *st = FeedState { url: url.to_string(), ..FeedState::default() };
                }
                force || only.is_some() || st.next <= (self.clock)()
            };
            if due {
                self.fetch_one(feed).await;
                self.state.borrow().save();
            }
        }
        Ok(self.state.borrow().feeds.values().map(|s| s.next).min())
    }

    /// Each feed's fetching, for `status`.
    pub fn status(&self) -> Vec<FeedStatus> {
        let state = self.state.borrow();
        state
            .feeds
            .iter()
            .map(|(id, s)| FeedStatus {
                feed: id.clone(),
                url: s.url.clone(),
                fetched: s.fetched,
                next: Some(s.next),
                failures: s.failures,
                error: s.error.clone(),
            })
            .collect()
    }

    /// Drop what's kept for feeds that are gone, and delete their items.
    async fn forget_deleted(&self, feeds: &[Doc]) {
        let live: BTreeSet<&str> = feeds.iter().map(|f| f.id.as_str()).collect();
        let gone: Vec<String> =
            self.state.borrow().feeds.keys().filter(|id| !live.contains(id.as_str())).cloned().collect();
        for id in gone {
            let q = Query {
                filter: json!({"feed": {"$link": id}}).as_object().cloned().unwrap_or_default(),
                limit: Some(10_000),
                fields: vec!["key".into()],
                ..Query::all(FEED_ITEM)
            };
            match self.docs.query(q).await {
                Ok(items) => {
                    for item in items {
                        if let Err(e) = self.docs.delete(&item.id).await {
                            log::warn!("feedd: couldn't delete an item of a deleted feed: {e}");
                        }
                    }
                    self.state.borrow_mut().feeds.remove(&id);
                }
                Err(e) => log::warn!("feedd: couldn't find a deleted feed's items: {e}"),
            }
        }
        self.state.borrow().save();
    }

    async fn fetch_one(&self, feed: &Doc) {
        let insecure = is_http(&self.state.borrow().feeds[&feed.id].url);
        let req = {
            let state = self.state.borrow();
            let st = &state.feeds[&feed.id];
            // One an older feedd read is fetched in full, to be read again.
            let current = st.parser == PARSER_VERSION;
            Request {
                url: fetch_url(&st.url),
                etag: st.etag.clone().filter(|_| current),
                last_modified: st.last_modified.clone().filter(|_| current),
                accept: Some(ACCEPT.into()),
                max_body: None,
                user_agent: None,
                progress: false,
                post: None,
            }
        };
        let fetch = self.fetch.clone();
        let fetched = tokio::task::spawn_blocking(move || fetch.fetch(&req))
            .await
            .unwrap_or_else(|e| Err(fetch::Error::Connect(e.to_string())));
        match fetched {
            Ok(Fetched::NotModified) => {
                if feed.data.get("fullArticles") == Some(&Value::Bool(true))
                    && let Err(e) = self.fetch_waiting_articles(&feed.id).await
                {
                    log::warn!("feedd: couldn't fetch a feed's full articles: {e}");
                }
                self.pictures_for(feed).await;
                self.worked(feed, None).await
            }
            Ok(Fetched::Ok(r)) if r.status == 200 => {
                let read = self.read.clone();
                let (url, body) = (r.url.clone(), r.body.clone());
                let parsed = tokio::task::spawn_blocking(move || read(&url, &body))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                match parsed {
                    Ok(p) if !p.discovered.is_empty() => self.discovered(feed, &r.url, &p.discovered).await,
                    Ok(p) if !p.subscriptions.is_empty() => {
                        // A subscription list rather than a feed: subscribe
                        // to what it names, in place of this Feed.
                        log::info!("feedd: {} is a subscription list", r.url);
                        match self.subscribe_all(&p.subscriptions).await {
                            Ok(_) => {
                                if let Err(e) = self.docs.delete(&feed.id).await {
                                    log::warn!("feedd: couldn't delete a subscription list's Feed: {e}");
                                }
                            }
                            Err(e) => {
                                self.failed(feed, format!("Couldn't subscribe to its feeds: {e}"), None).await
                            }
                        }
                    }
                    Ok(p) => {
                        if let Err(e) = self.apply(feed, &p).await {
                            log::warn!("feedd: couldn't keep {}'s items: {e}", r.url);
                        }
                        if let Err(e) = self.prune(feed, &p).await {
                            log::warn!("feedd: couldn't drop {}'s old items: {e}", r.url);
                        }
                        if feed.data.get("fullArticles") == Some(&Value::Bool(true))
                            && let Err(e) = self.fetch_waiting_articles(&feed.id).await
                        {
                            log::warn!("feedd: couldn't fetch {}'s full articles: {e}", r.url);
                        }
                        self.pictures_for(feed).await;
                        {
                            let mut state = self.state.borrow_mut();
                            let st = state.feeds.get_mut(&feed.id).expect("entered");
                            st.etag = r.etag.clone();
                            st.last_modified = r.last_modified.clone();
                            st.parser = PARSER_VERSION;
                        }
                        self.worked(feed, r.moved.then_some(r.url.as_str())).await;
                    }
                    Err(why) => {
                        log::info!("feedd: {} isn't a feed it can read: {why}", r.url);
                        let words = if why.starts_with(crate::worker::NAMES_NO_FEED) {
                            NO_FEED_FOUND
                        } else {
                            "This isn't a feed Feeds can read."
                        };
                        self.failed(feed, words.into(), None).await;
                    }
                }
            }
            Ok(Fetched::Ok(_)) | Err(_) if insecure => self.failed(feed, NO_HTTPS.into(), None).await,
            Ok(Fetched::Ok(r)) => {
                self.failed(feed, status_words(r.status), retry_after(r.retry_after.as_deref())).await
            }
            Err(e) => self.failed(feed, words(&e), None).await,
        }
    }

    /// Subscribe to each of `subs` not already subscribed to: a Feed each,
    /// with its title. Returns how many were new.
    pub async fn subscribe_all(&self, subs: &[crate::opml::Subscription]) -> Result<usize, String> {
        let feeds = self
            .docs
            .query(Query { limit: Some(10_000), fields: vec!["url".into()], ..Query::all(FEED) })
            .await?;
        let mut have: BTreeSet<String> =
            feeds.iter().filter_map(|f| f.data.get("url").and_then(Value::as_str)).map(same_feed).collect();
        let mut added = 0;
        for sub in subs {
            if !is_web(&sub.url) || !have.insert(same_feed(&sub.url)) {
                continue;
            }
            let mut data = Map::new();
            put(&mut data, "url", sub.url.trim());
            put(&mut data, "title", &sub.title);
            self.docs.create(FEED, data).await?;
            added += 1;
        }
        Ok(added)
    }

    /// `import_opml`: read `opml`, a subscription list, in the worker, and
    /// subscribe to the feeds it names that aren't subscribed to yet.
    pub async fn import_opml(&self, opml: String) -> Result<protocol::feed::ImportOpmlResult, String> {
        let read = self.read.clone();
        let parsed = tokio::task::spawn_blocking(move || read("", opml.as_bytes()))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        let subs = match parsed {
            Ok(p) if !p.subscriptions.is_empty() => p.subscriptions,
            Ok(_) | Err(_) => return Err("This isn't a subscription list (OPML) Feeds can read.".into()),
        };
        let added = self.subscribe_all(&subs).await.map_err(|e| format!("Couldn't subscribe: {e}"))?;
        Ok(protocol::feed::ImportOpmlResult { found: subs.len(), added })
    }

    /// A web page was fetched rather than a feed, naming `found`: the Feed
    /// moves to the first, and is fetched again at once. A page reached that
    /// way that is a page again fails, so two pages can't send feedd round.
    async fn discovered(&self, feed: &Doc, page: &str, found: &[String]) {
        let came_from = self.state.borrow().feeds[&feed.id].found_from.clone();
        if came_from.is_some() {
            log::info!("feedd: {page} was found as a feed, but is a page");
            return self.failed(feed, NO_FEED_FOUND.into(), None).await;
        }
        let to = found[0].clone();
        log::info!("feedd: {page} is a page; its feed is {to}");
        let q = Query {
            filter: json!({"url": to}).as_object().cloned().unwrap_or_default(),
            limit: Some(2),
            fields: vec!["url".into()],
            ..Query::all(FEED)
        };
        if let Ok(same) = self.docs.query(q).await
            && same.iter().any(|d| d.id != feed.id)
        {
            log::info!("feedd: {to} is already subscribed to; dropping the copy");
            if let Err(e) = self.docs.delete(&feed.id).await {
                log::warn!("feedd: couldn't delete a copy of a feed: {e}");
            }
            return;
        }
        let mut patch = Map::new();
        patch.insert("url".into(), Value::String(to.clone()));
        if feed.data.contains_key("error") {
            patch.insert("error".into(), Value::Null);
        }
        match self.docs.update(&feed.id, patch).await {
            Ok(_) => {
                let mut state = self.state.borrow_mut();
                state.feeds.insert(
                    feed.id.clone(),
                    FeedState { url: to, found_from: Some(page.to_string()), ..FeedState::default() },
                );
            }
            Err(e) => {
                log::warn!("feedd: couldn't move a feed to the one its page names: {e}");
                self.failed(feed, NO_FEED_FOUND.into(), None).await;
            }
        }
    }

    /// A fetch worked: due again in [`REFRESH_SECS`], its error cleared, and
    /// its address changed if the feed has moved for good, or was `http:` and
    /// worked as `https:`.
    async fn worked(&self, feed: &Doc, moved_to: Option<&str>) {
        let now = (self.clock)();
        // Moving to an address another Feed already has makes this one a
        // copy of it: it goes (its items with it, at the next look).
        let to = {
            let state = self.state.borrow();
            let st = &state.feeds[&feed.id];
            moved_to.map(str::to_owned).or_else(|| is_http(&st.url).then(|| fetch_url(&st.url)))
        };
        if let Some(to) = to.as_deref() {
            let q = Query {
                filter: json!({"url": to}).as_object().cloned().unwrap_or_default(),
                limit: Some(2),
                fields: vec!["url".into()],
                ..Query::all(FEED)
            };
            if let Ok(same) = self.docs.query(q).await
                && same.iter().any(|d| d.id != feed.id)
            {
                log::info!("feedd: {to} is already subscribed to; dropping the copy");
                if let Err(e) = self.docs.delete(&feed.id).await {
                    log::warn!("feedd: couldn't delete a copy of a feed: {e}");
                }
                return;
            }
        }
        let mut patch = Map::new();
        {
            let mut state = self.state.borrow_mut();
            let st = state.feeds.get_mut(&feed.id).expect("entered");
            st.fetched = Some(now);
            st.next = now + REFRESH_SECS as i64 * 1000;
            st.failures = 0;
            st.error = None;
            if let Some(to) = to.filter(|to| *to != st.url) {
                patch.insert("url".into(), Value::String(to.clone()));
                st.url = to;
            }
        }
        if feed.data.contains_key("error") {
            patch.insert("error".into(), Value::Null);
        }
        if !patch.is_empty()
            && let Err(e) = self.docs.update(&feed.id, patch).await
        {
            log::warn!("feedd: couldn't update a feed: {e}");
        }
    }

    /// A fetch failed: tried again later, later each time. An `http:` feed
    /// isn't tried again on its own: it has had its one try as `https:`.
    async fn failed(&self, feed: &Doc, why: String, retry_after: Option<u64>) {
        let now = (self.clock)();
        {
            let mut state = self.state.borrow_mut();
            let st = state.feeds.get_mut(&feed.id).expect("entered");
            st.failures += 1;
            let backoff = FIRST_BACKOFF_SECS.saturating_mul(1 << (st.failures - 1).min(16));
            let wait = backoff.max(retry_after.unwrap_or(0)).min(MAX_BACKOFF_SECS);
            st.next = if is_http(&st.url) { i64::MAX } else { now + wait as i64 * 1000 };
            st.error = Some(why.clone());
        }
        if feed.data.get("error").and_then(Value::as_str) != Some(why.as_str()) {
            let patch = json!({"error": why}).as_object().cloned().unwrap_or_default();
            if let Err(e) = self.docs.update(&feed.id, patch).await {
                log::warn!("feedd: couldn't update a feed: {e}");
            }
        }
    }

    /// Old items dropped: past the newest [`KEEP_ITEMS`], and read ones older
    /// than [`KEEP_READ_MS`]. Starred items stay, and so do items still in
    /// the feed (dropped, they'd come back unread at the next fetch).
    async fn prune(&self, feed: &Doc, p: &Parsed) -> Result<(), String> {
        let q = Query {
            filter: json!({"feed": {"$link": feed.id}}).as_object().cloned().unwrap_or_default(),
            limit: Some(10_000),
            fields: ["key", "date", "read", "starred"].map(String::from).to_vec(),
            order_by: vec![OrderBy("date".into(), Direction::Desc)],
            ..Query::all(FEED_ITEM)
        };
        let items = self.docs.query(q).await?;
        let current: BTreeSet<&str> = p.items.iter().map(|i| i.key.as_str()).collect();
        let now = (self.clock)();
        let flag = |d: &Doc, k: &str| d.data.get(k).and_then(Value::as_bool).unwrap_or(false);
        for (n, item) in items.iter().enumerate() {
            let key = item.data.get("key").and_then(Value::as_str).unwrap_or("");
            if flag(item, "starred") || current.contains(key) {
                continue;
            }
            let date = item.data.get("date").and_then(Value::as_i64).unwrap_or(now);
            let stale = flag(item, "read") && now - date > KEEP_READ_MS;
            if n >= KEEP_ITEMS || stale {
                self.docs.delete(&item.id).await?;
            }
        }
        Ok(())
    }

    /// What the feed said, kept: the Feed's title (unless it has one), link
    /// and description; a FeedItem for each item not seen before, and those
    /// seen before updated if they changed. `read` is the user's, never
    /// touched. Items that have left the feed are kept.
    async fn apply(&self, feed: &Doc, p: &Parsed) -> Result<(), String> {
        let mut patch = Map::new();
        let has = |k: &str| feed.data.get(k).and_then(Value::as_str).unwrap_or("");
        if has("title").is_empty() && !p.title.is_empty() {
            patch.insert("title".into(), p.title.clone().into());
        }
        for (k, v) in [("link", &p.link), ("description", &p.description)] {
            if !v.is_empty() && has(k) != v {
                patch.insert(k.into(), v.clone().into());
            }
        }
        if !patch.is_empty() {
            self.docs.update(&feed.id, patch).await?;
        }

        // Read by an older feedd: its items' trees are compared too, and
        // rebuilt where the new parser makes different ones.
        let reread = self.state.borrow().feeds.get(&feed.id).is_some_and(|st| st.parser != PARSER_VERSION);
        let mut fields =
            ["key", "title", "link", "author", "summary", "date", "fullArticle"].map(String::from).to_vec();
        if reread {
            fields.push("htmlTree".into());
        }
        let q = Query {
            filter: json!({"feed": {"$link": feed.id}}).as_object().cloned().unwrap_or_default(),
            limit: Some(10_000),
            fields,
            ..Query::all(FEED_ITEM)
        };
        let existing: HashMap<String, Doc> = self
            .docs
            .query(q)
            .await?
            .into_iter()
            .filter_map(|d| Some((d.data.get("key")?.as_str()?.to_string(), d)))
            .collect();
        let now = (self.clock)();
        let mut seen = BTreeSet::new();
        // Oldest first, so items without dates sort in the feed's order.
        for item in p.items.iter().rev() {
            if !seen.insert(item.key.as_str()) {
                continue;
            }
            let data = item_data(&feed.id, item);
            match existing.get(&item.key) {
                None => {
                    let mut data = data;
                    data.entry("date").or_insert(now.into());
                    data.insert("read".into(), false.into());
                    self.docs.create(FEED_ITEM, data).await?;
                }
                Some(old) => {
                    let full = old.data.get("fullArticle") == Some(&Value::Bool(true));
                    let changed = ["title", "link", "author", "summary"]
                        .iter()
                        .any(|k| old.data.get(*k) != data.get(*k))
                        || (data.contains_key("date") && old.data.get("date") != data.get("date"))
                        || (reread && !full && old.data.get("htmlTree") != data.get("htmlTree"));
                    if changed {
                        let mut patch = data;
                        patch.remove("feed");
                        patch.remove("key");
                        // Its pictures are fetched again, for the new tree.
                        for k in [
                            "title",
                            "link",
                            "author",
                            "summary",
                            "htmlTree",
                            "htmlImages",
                            "htmlImagesTooBig",
                            // The full article, if it had one, is the
                            // feed's version again, until it's fetched anew.
                            "fullArticle",
                            "articleError",
                        ] {
                            patch.entry(k).or_insert(Value::Null);
                        }
                        self.docs.update(&old.id, patch).await?;
                    }
                }
            }
        }
        Ok(())
    }

    /// [`Engine::fetch_waiting_pictures`] for `feed`, a failure logged.
    async fn pictures_for(&self, feed: &Doc) {
        let r = match self.forget_missing_pictures(&feed.id).await {
            Ok(()) => self.fetch_waiting_pictures(&feed.id).await,
            Err(e) => Err(e),
        };
        if let Err(e) = r {
            log::warn!("feedd: couldn't keep the pictures of a feed's items: {e}");
        }
    }

    /// Have feed `feed`'s items from the last [`webimage::CACHE_DAYS`] whose
    /// pictures dbd has let go (the user cleared the cache) fetched again: their
    /// `htmlImages` go, so [`Engine::fetch_waiting_pictures`] finds them. Older
    /// items keep boxes. (So are those whose `htmlImages` are blob references,
    /// from before pictures were a cache: they're fetched again, as cached
    /// copies.)
    async fn forget_missing_pictures(&self, feed: &str) -> Result<(), String> {
        let since = (self.clock)() - webimage::CACHE_DAYS * 24 * 3600 * 1000;
        let q = Query {
            filter: json!({
                "feed": {"$link": feed},
                "htmlImages": {"$exists": true},
                "date": {"$gte": since},
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
            limit: Some(1000),
            fields: vec!["htmlImages".into()],
            ..Query::all(FEED_ITEM)
        };
        let items = self.docs.query(q).await?;
        let images = |d: &Doc| -> Vec<Value> {
            d.data
                .get("htmlImages")
                .and_then(Value::as_object)
                .map(|m| m.values().cloned().collect())
                .unwrap_or_default()
        };
        let mut hashes: Vec<String> =
            items.iter().flat_map(images).filter_map(|v| v.as_str().map(str::to_owned)).collect();
        hashes.sort();
        hashes.dedup();
        let mut missing: BTreeSet<String> = BTreeSet::new();
        for chunk in hashes.chunks(protocol::db::MAX_MISSING_BLOBS) {
            missing.extend(self.docs.missing_blobs(chunk.to_vec()).await?);
        }
        for item in &items {
            let redo = images(item).iter().any(|v| v.as_str().is_none_or(|h| missing.contains(h)));
            if redo {
                let patch = json!({"htmlImages": null}).as_object().cloned().unwrap_or_default();
                self.docs.update(&item.id, patch).await?;
            }
        }
        Ok(())
    }

    /// Fetch the pictures from the web of feed `feed`'s items that are
    /// waiting for theirs (an HTML tree, and no `htmlImages` yet), newest
    /// first.
    async fn fetch_waiting_pictures(&self, feed: &str) -> Result<(), String> {
        let q = Query {
            filter: json!({
                "feed": {"$link": feed},
                "htmlTree": {"$exists": true},
                "htmlImages": {"$exists": false},
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
            order_by: vec![OrderBy("date".into(), Direction::Desc)],
            limit: Some(PICTURES_PER_REFRESH as u32),
            fields: vec!["htmlTree".into()],
            ..Query::all(FEED_ITEM)
        };
        let waiting = self
            .docs
            .query(q)
            .await?
            .into_iter()
            .map(|d| {
                let srcs = d.data.get("htmlTree").map(picture_srcs).unwrap_or_default();
                (d.id, srcs)
            })
            .collect();
        self.fetch_pictures(waiting).await
    }

    /// Fetch the pictures from the web `items` (FeedItem ids, with the URLs
    /// each shows) show, in order, and give each item whose pictures are all
    /// fetched (or not to be had) its `htmlImages`: cached blobs' hashes by URL, empty if it
    /// shows none. One left waiting (out of fetches for this refresh, or with
    /// a picture to try again) is done at the next refresh, which finds it
    /// still without `htmlImages`.
    async fn fetch_pictures(&self, items: Vec<(String, Vec<String>)>) -> Result<(), String> {
        let mut fetches = 0;
        for (id, srcs) in items {
            let mut images = Map::new();
            let mut big = Map::new();
            let mut finished = true;
            for src in srcs {
                if let Some(&bytes) = self.pictures.borrow().big.get(&src) {
                    big.insert(src, bytes.into());
                    continue;
                }
                // One fetched lately is cached for this item too, if dbd
                // still has it (the cache may have been cleared).
                let known = self.pictures.borrow().got.get(&src).cloned();
                if let Some(hash) = known {
                    if self.docs.cache_blob(&hash, &id, webimage::cache_until((self.clock)())).await.is_ok() {
                        images.insert(src, hash.into());
                        continue;
                    }
                    self.pictures.borrow_mut().got.remove(&src);
                }
                if self.pictures.borrow().tries.get(&src).is_some_and(|n| *n >= PICTURE_TRIES) {
                    continue;
                }
                if fetches == PICTURES_PER_REFRESH {
                    finished = false;
                    break;
                }
                fetches += 1;
                let fetch = self.fetch.clone();
                let url = src.clone();
                let outcome = tokio::task::spawn_blocking(move || webimage::fetch_one(fetch.as_ref(), &url))
                    .await
                    .unwrap_or_else(|e| webimage::Outcome::Later(e.to_string()));
                if let webimage::Outcome::TooBig(bytes) = outcome {
                    log::info!("feedd: the picture from {src} is too big to fetch unasked");
                    let bytes = bytes.unwrap_or(0);
                    self.pictures.borrow_mut().big.insert(src.clone(), bytes);
                    big.insert(src, bytes.into());
                    continue;
                }
                let (hash, tries) = match outcome {
                    webimage::Outcome::Got(bytes) => {
                        let hash = self.docs.put_blob(bytes).await?;
                        self.docs.cache_blob(&hash, &id, webimage::cache_until((self.clock)())).await?;
                        (Some(hash), 0)
                    }
                    webimage::Outcome::Gone(why) => {
                        log::info!("feedd: no picture from {src}: {why}");
                        (None, PICTURE_TRIES)
                    }
                    webimage::Outcome::Later(why) => {
                        log::info!("feedd: couldn't fetch a picture from {src} now: {why}");
                        (None, 1)
                    }
                    webimage::Outcome::TooBig(_) => unreachable!("handled above"),
                };
                let mut pictures = self.pictures.borrow_mut();
                if pictures.got.len() + pictures.tries.len() + pictures.big.len() >= PICTURES_KEPT {
                    *pictures = Pictures::default();
                }
                match hash {
                    Some(hash) => {
                        images.insert(src.clone(), hash.clone().into());
                        pictures.got.insert(src, hash);
                    }
                    None => {
                        let n = pictures.tries.entry(src).or_default();
                        *n = (*n + tries).min(PICTURE_TRIES);
                        // One to try again keeps its item waiting for it.
                        finished &= *n >= PICTURE_TRIES;
                    }
                }
            }
            if finished {
                let big = if big.is_empty() { Value::Null } else { big.into() };
                let patch = json!({"htmlImages": images, "htmlImagesTooBig": big})
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                self.docs.update(&id, patch).await?;
            }
        }
        Ok(())
    }

    /// For a feed whose Feed has `fullArticles`: fetch the full article of
    /// its newest items that have none yet (and haven't failed to), at most
    /// [`ARTICLES_PER_REFRESH`] at a time.
    async fn fetch_waiting_articles(&self, feed: &str) -> Result<(), String> {
        let q = Query {
            filter: json!({
                "feed": {"$link": feed},
                "fullArticle": {"$exists": false},
                "articleError": {"$exists": false},
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
            order_by: vec![OrderBy("date".into(), Direction::Desc)],
            limit: Some(ARTICLES_PER_REFRESH as u32),
            fields: vec!["link".into()],
            ..Query::all(FEED_ITEM)
        };
        for item in self.docs.query(q).await? {
            let link = item.data.get("link").and_then(Value::as_str).unwrap_or("").to_string();
            if let Err(why) = self.article_of(&item.id, &link).await {
                log::info!("feedd: no full article from {link}: {why}");
            }
        }
        Ok(())
    }

    /// `load_article`: fetch FeedItem `item`'s own web page and keep its main
    /// article as the item's tree, because the user asked.
    pub async fn load_article(&self, item: &str) -> Result<(), String> {
        let q = Query {
            filter: json!({"$id": item}).as_object().cloned().unwrap_or_default(),
            limit: Some(1),
            fields: vec!["link".into()],
            ..Query::all(FEED_ITEM)
        };
        let doc = self.docs.query(q).await?.into_iter().next().ok_or("There's no such item.")?;
        let link = doc.data.get("link").and_then(Value::as_str).unwrap_or("").to_string();
        self.article_of(item, &link).await
    }

    /// Fetch `link`, item `item`'s page, have the worker find its article,
    /// and keep it: `htmlTree` becomes the article (its pictures are fetched
    /// again) and `fullArticle` is set. If that fails, `articleError` says
    /// why, in words for the user, and the item keeps the feed's version.
    async fn article_of(&self, item: &str, link: &str) -> Result<(), String> {
        let r = self.fetch_article(link).await;
        let patch = match &r {
            Ok(tree) => json!({
                "htmlTree": tree,
                "fullArticle": true,
                "articleError": null,
                "htmlImages": null,
                "htmlImagesTooBig": null,
            }),
            Err(why) => json!({"articleError": why}),
        };
        self.docs.update(item, patch.as_object().cloned().unwrap_or_default()).await?;
        r.map(|_| ())
    }

    /// The article on page `link`, as a simple HTML tree.
    async fn fetch_article(&self, link: &str) -> Result<Value, String> {
        let link = link.trim();
        let https = link.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"));
        if !(https || is_http(link)) || link.len() > crate::rss::MAX_URL {
            return Err("The item doesn't link to a web page.".into());
        }
        let req = Request {
            url: fetch_url(link),
            etag: None,
            last_modified: None,
            accept: Some(ACCEPT_PAGE.into()),
            max_body: None,
            user_agent: None,
            progress: false,
            post: None,
        };
        let fetch = self.fetch.clone();
        let fetched = tokio::task::spawn_blocking(move || fetch.fetch(&req))
            .await
            .unwrap_or_else(|e| Err(fetch::Error::Connect(e.to_string())));
        let page = match fetched {
            Ok(Fetched::Ok(r)) if r.status == 200 => r,
            Ok(Fetched::Ok(r)) => return Err(status_words(r.status).replace("the feed", "the page")),
            Ok(Fetched::NotModified) => return Err("The server's answer didn't make sense.".into()),
            Err(e) => return Err(words(&e).replace("The feed", "The page")),
        };
        let read = self.read.clone();
        let url = format!("{}{}", crate::worker::ARTICLE, page.url);
        let parsed = tokio::task::spawn_blocking(move || read(&url, &page.body))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match parsed {
            Ok(p) => p.article.ok_or_else(|| "The article is too long to keep.".to_string()),
            Err(why) => {
                log::info!("feedd: reader mode found nothing in {link}: {why}");
                Err("Couldn't find the article on its page.".into())
            }
        }
    }

    /// Fetch picture `url` of FeedItem `item`, one too big to fetch unasked
    /// (listed in its `htmlImagesTooBig`), because the user asked: up to
    /// [`webimage::MAX_ASKED_BYTES`]. Once it's kept it moves to the item's
    /// `htmlImages`. One that can't be shown even so leaves the list, so the
    /// page stops offering it; the error says why. `progress` hears how the
    /// picture's coming as it comes, on a thread of its own.
    pub async fn load_picture(
        &self,
        item: &str,
        url: &str,
        progress: impl Fn(fetch::Progress) + Send + 'static,
    ) -> Result<(), String> {
        let q = Query {
            filter: json!({"$id": item}).as_object().cloned().unwrap_or_default(),
            limit: Some(1),
            fields: vec!["htmlImages".into(), "htmlImagesTooBig".into()],
            ..Query::all(FEED_ITEM)
        };
        let doc = self.docs.query(q).await?.into_iter().next().ok_or("There's no such item.")?;
        let field = |k: &str| doc.data.get(k).and_then(Value::as_object).cloned().unwrap_or_default();
        let (mut images, mut big) = (field("htmlImages"), field("htmlImagesTooBig"));
        if !big.contains_key(url) {
            return Err("The item doesn't offer that picture.".into());
        }
        let fetch = self.fetch.clone();
        let src = url.to_string();
        let outcome = tokio::task::spawn_blocking(move || {
            webimage::fetch_up_to_with(fetch.as_ref(), &src, webimage::MAX_ASKED_BYTES, &mut |p| progress(p))
        })
        .await
        .unwrap_or_else(|e| webimage::Outcome::Later(e.to_string()));
        let result = match outcome {
            webimage::Outcome::Got(bytes) => {
                let hash = self.docs.put_blob(bytes).await?;
                self.docs.cache_blob(&hash, item, webimage::cache_until((self.clock)())).await?;
                self.pictures.borrow_mut().got.insert(url.to_string(), hash.clone());
                images.insert(url.to_string(), hash.into());
                Ok(())
            }
            webimage::Outcome::Later(why) => return Err(format!("Couldn't load the picture now: {why}")),
            webimage::Outcome::Gone(why) => Err(format!("The picture can't be shown: {why}")),
            webimage::Outcome::TooBig(_) => Err(format!(
                "The picture is bigger than {} MB, too big to load.",
                webimage::MAX_ASKED_BYTES >> 20
            )),
        };
        self.pictures.borrow_mut().big.remove(url);
        big.remove(url);
        // A patch merges into the object: a key goes by being null.
        let big = if big.is_empty() { Value::Null } else { json!({ url: null }) };
        let patch =
            json!({"htmlImages": images, "htmlImagesTooBig": big}).as_object().cloned().unwrap_or_default();
        self.docs.update(item, patch).await?;
        result
    }
}

/// The pictures from the web an item's HTML tree shows.
fn picture_srcs(tree: &Value) -> Vec<String> {
    match simplehtml::Doc::deserialize(tree) {
        Ok(doc) => webimage::remote_srcs(&doc),
        Err(_) => Vec::new(),
    }
}

/// A FeedItem's data for `item` of feed `feed`.
fn item_data(feed: &str, item: &Item) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("feed".into(), json!({"$link": feed}));
    m.insert("key".into(), item.key.clone().into());
    put(&mut m, "title", &item.title);
    put(&mut m, "link", &item.link);
    put(&mut m, "author", &item.author);
    put(&mut m, "summary", &item.summary);
    if let Some(d) = item.date {
        m.insert("date".into(), d.into());
    }
    if let Some(t) = &item.html_tree {
        m.insert("htmlTree".into(), t.clone());
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::StoreDocs;
    use fetch::{Error, Response};
    use std::sync::Mutex;

    /// A pretend web: each URL's answer, and the requests made.
    #[derive(Default)]
    struct Web {
        answers: Mutex<HashMap<String, Result<Fetched, Error>>>,
        asked: Mutex<Vec<Request>>,
    }

    impl Web {
        fn serve(&self, url: &str, answer: Result<Fetched, Error>) {
            self.answers.lock().unwrap().insert(url.into(), answer);
        }
        fn rss(&self, url: &str, xml: &str) {
            let r = Response {
                status: 200,
                url: url.into(),
                etag: Some("\"e1\"".into()),
                body: xml.as_bytes().to_vec(),
                ..Response::default()
            };
            self.serve(url, Ok(Fetched::Ok(r)));
        }
    }

    impl Fetch for Web {
        fn fetch(&self, req: &Request) -> Result<Fetched, Error> {
            self.asked.lock().unwrap().push(req.clone());
            self.answers.lock().unwrap().get(&req.url).cloned().unwrap_or(Err(Error::Dns("no".into())))
        }

        /// The whole body at once, told as one step.
        fn fetch_with_progress(
            &self,
            req: &Request,
            progress: &mut dyn FnMut(fetch::Progress),
        ) -> Result<Fetched, Error> {
            let r = self.fetch(req);
            if let Ok(Fetched::Ok(resp)) = &r {
                let n = resp.body.len() as u64;
                progress(fetch::Progress::bytes(n, Some(n)));
            }
            r
        }
    }

    const CLOCK: i64 = 1_796_637_600_000;

    fn engine(web: Arc<Web>, clock: Arc<Mutex<i64>>) -> Engine<StoreDocs> {
        let read: Read = Arc::new(crate::worker::work);
        Engine::new(StoreDocs::new(), web, read, State::in_memory())
            .with_clock(move || *clock.lock().unwrap())
    }

    async fn items(e: &Engine<StoreDocs>) -> Vec<Map<String, Value>> {
        e.docs.query(Query::all(FEED_ITEM)).await.unwrap().into_iter().map(|d| d.data).collect()
    }

    async fn feed(e: &Engine<StoreDocs>, id: &str) -> Map<String, Value> {
        e.docs.query(Query::all(FEED)).await.unwrap().into_iter().find(|d| d.id == id).unwrap().data
    }

    fn rss(items: &[(&str, &str)]) -> String {
        let items: String = items
            .iter()
            .map(|(guid, title)| format!("<item><guid>{guid}</guid><title>{title}</title><description>&lt;p&gt;{title} text&lt;/p&gt;</description></item>"))
            .collect();
        format!(
            "<rss><channel><title>Tram Notes</title><link>https://tram.example/</link>{items}</channel></rss>"
        )
    }

    fn data(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn page(title: &str) -> String {
        let para = "<p>The tram crossed the river at dawn, its bell ringing over the water as the city woke. Riders leaned on the rail to watch the mist lift off the old docks, and the driver slowed for the curve by the mill.</p>";
        format!(
            "<html><head><title>{title}</title></head><body><nav><a href='/'>Home</a> <a href='/about'>About</a></nav>\
             <article><h1>{title}</h1>{}<p><img src='/img/full.jpg' alt='dawn'></p></article>\
             <footer>Copyright Tram Notes. <a href='/privacy'>Privacy</a></footer></body></html>",
            para.repeat(6)
        )
    }

    fn html_page(web: &Web, url: &str, html: &str) {
        let r =
            Response { status: 200, url: url.into(), body: html.as_bytes().to_vec(), ..Response::default() };
        web.serve(url, Ok(Fetched::Ok(r)));
    }

    fn tree_text(v: &Value) -> String {
        let doc = simplehtml::Doc::deserialize(v).unwrap();
        doc.nodes
            .iter()
            .filter_map(|n| match &n.kind {
                simplehtml::Kind::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    const SHORT: &str = "<rss><channel><title>Tram Notes</title>\
        <item><guid>1</guid><title>Dawn crossing</title><link>https://tram.example/dawn</link><description>Just a teaser.</description></item>\
        <item><guid>2</guid><title>Gone</title><link>https://tram.example/gone</link><description>Another teaser.</description></item>\
        </channel></rss>";

    #[tokio::test]
    async fn a_full_article_is_fetched_when_asked() {
        let web = Arc::new(Web::default());
        web.rss("https://tram.example/feed.xml", SHORT);
        html_page(&web, "https://tram.example/dawn", &page("Dawn crossing"));
        let e = engine(web.clone(), Arc::new(Mutex::new(CLOCK)));
        e.docs.create(FEED, data(json!({"url": "https://tram.example/feed.xml"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        let find =
            |its: &[Map<String, Value>], key: &str| its.iter().find(|i| i["key"] == key).cloned().unwrap();
        let ids: HashMap<String, String> = e
            .docs
            .query(Query::all(FEED_ITEM))
            .await
            .unwrap()
            .into_iter()
            .map(|d| (d.data["key"].as_str().unwrap().to_string(), d.id))
            .collect();
        // Not fetched unasked.
        assert!(!web.asked.lock().unwrap().iter().any(|r| r.url == "https://tram.example/dawn"));

        e.load_article(&ids["1"]).await.unwrap();
        let it = find(&items(&e).await, "1");
        assert_eq!(it["fullArticle"], true);
        let text = tree_text(&it["htmlTree"]);
        assert!(text.contains("mist lift off the old docks"), "{text}");
        assert!(!text.contains("Privacy") && !text.contains("Just a teaser"), "{text}");
        assert_eq!(picture_srcs(&it["htmlTree"]), ["https://tram.example/img/full.jpg"]);

        // The feed lists it unchanged: the article stays.
        e.refresh(None, true).await.unwrap();
        let it = find(&items(&e).await, "1");
        assert_eq!(it["fullArticle"], true);
        assert!(tree_text(&it["htmlTree"]).contains("old docks"));

        // A page that can't be had: the error is kept, the teaser stays.
        let why = e.load_article(&ids["2"]).await.unwrap_err();
        let it = find(&items(&e).await, "2");
        assert_eq!(it["articleError"], why.as_str());
        assert!(it.get("fullArticle").is_none());
        assert!(tree_text(&it["htmlTree"]).contains("Another teaser"));

        // The feed changes the item: back to the feed's version.
        web.rss("https://tram.example/feed.xml", &SHORT.replace("Just a teaser.", "A new teaser."));
        e.refresh(None, true).await.unwrap();
        let it = find(&items(&e).await, "1");
        assert!(it.get("fullArticle").is_none());
        assert!(tree_text(&it["htmlTree"]).contains("A new teaser"));
    }

    #[tokio::test]
    async fn a_feed_with_full_articles_gets_them_for_new_items() {
        let web = Arc::new(Web::default());
        web.rss("https://tram.example/feed.xml", SHORT);
        html_page(&web, "https://tram.example/dawn", &page("Dawn crossing"));
        html_page(&web, "https://tram.example/gone", "<html><body><p>Hi.</p></body></html>");
        let e = engine(web.clone(), Arc::new(Mutex::new(CLOCK)));
        e.docs
            .create(FEED, data(json!({"url": "https://tram.example/feed.xml", "fullArticles": true})))
            .await
            .unwrap();
        e.refresh(None, false).await.unwrap();
        let its = items(&e).await;
        let dawn = its.iter().find(|i| i["key"] == "1").unwrap();
        assert_eq!(dawn["fullArticle"], true);
        let gone = its.iter().find(|i| i["key"] == "2").unwrap();
        assert_eq!(gone["articleError"], "Couldn't find the article on its page.");
        // Neither is fetched again.
        let pages = || {
            web.asked
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.url.ends_with("/dawn") || r.url.ends_with("/gone"))
                .count()
        };
        let before = pages();
        e.refresh(None, true).await.unwrap();
        assert_eq!(pages(), before);
    }

    const OPML: &str = r#"<opml version="2.0"><body><outline text="Folder">
<outline text="Tram" xmlUrl="https://tram.example/feed.xml"/>
<outline text="Go" title="The Go Blog" xmlUrl="https://go.dev/blog/feed.atom"/></outline>
<outline text="Old" xmlUrl="http://old.example/rss/"/></body></opml>"#;

    async fn feed_urls(e: &Engine<StoreDocs>) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = e
            .docs
            .query(Query::all(FEED))
            .await
            .unwrap()
            .into_iter()
            .map(|d| {
                let s = |k: &str| d.data.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                (s("url"), s("title"))
            })
            .collect();
        v.sort();
        v
    }

    #[tokio::test]
    async fn an_opml_list_subscribes_to_new_feeds_only() {
        let web = Arc::new(Web::default());
        let e = engine(web, Arc::new(Mutex::new(CLOCK)));
        e.docs.create(FEED, data(json!({"url": "https://old.example/rss"}))).await.unwrap();
        let r = e.import_opml(OPML.into()).await.unwrap();
        assert_eq!((r.found, r.added), (3, 2));
        assert_eq!(
            feed_urls(&e).await,
            [
                ("https://go.dev/blog/feed.atom".into(), "The Go Blog".into()),
                ("https://old.example/rss".into(), String::new()),
                ("https://tram.example/feed.xml".into(), "Tram".into()),
            ]
        );
        // Again: nothing new.
        assert_eq!(e.import_opml(OPML.into()).await.unwrap().added, 0);
        assert!(e.import_opml("<rss><channel/></rss>".into()).await.is_err());
        assert!(e.import_opml("nonsense".into()).await.is_err());
    }

    #[tokio::test]
    async fn a_feed_whose_address_is_a_list_becomes_its_feeds() {
        let web = Arc::new(Web::default());
        web.rss("https://me.example/subscriptions.opml", OPML);
        let e = engine(web, Arc::new(Mutex::new(CLOCK)));
        e.docs.create(FEED, data(json!({"url": "https://me.example/subscriptions.opml"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        let urls: Vec<String> = feed_urls(&e).await.into_iter().map(|(u, _)| u).collect();
        assert_eq!(
            urls,
            ["http://old.example/rss/", "https://go.dev/blog/feed.atom", "https://tram.example/feed.xml"]
        );
    }

    #[tokio::test]
    async fn a_new_feed_is_fetched_and_its_items_kept() {
        let web = Arc::new(Web::default());
        let clock = Arc::new(Mutex::new(CLOCK));
        web.rss("https://tram.example/feed.xml", &rss(&[("2", "Second"), ("1", "First")]));
        let e = engine(web.clone(), clock.clone());
        // An http: feed is tried as https:, and keeps the https: address.
        let f = e.docs.create(FEED, data(json!({"url": "http://tram.example/feed.xml"}))).await.unwrap();
        let next = e.refresh(None, false).await.unwrap();
        assert_eq!(next, Some(CLOCK + REFRESH_SECS as i64 * 1000));
        let fd = feed(&e, &f.id).await;
        assert_eq!(fd["url"], "https://tram.example/feed.xml");
        assert_eq!(fd["title"], "Tram Notes");
        assert_eq!(fd["link"], "https://tram.example/");
        let its = items(&e).await;
        assert_eq!(its.len(), 2);
        assert_eq!(its[0]["title"], "First");
        assert_eq!(its[0]["feed"], json!({"$link": f.id}));
        assert_eq!(its[0]["read"], false);
        assert_eq!(its[0]["summary"], "First text");
        assert_eq!(its[0]["date"], CLOCK);
        assert!(its[0]["htmlTree"].is_object());

        // Not due yet: nothing fetched.
        e.refresh(None, false).await.unwrap();
        assert_eq!(web.asked.lock().unwrap().len(), 1);

        // Due: fetched with the ETag; a new item comes, a read one stays read,
        // a changed one changes.
        let first = e.docs.query(Query::all(FEED_ITEM)).await.unwrap()[0].id.clone();
        e.docs.update(&first, data(json!({"read": true}))).await.unwrap();
        web.rss(
            "https://tram.example/feed.xml",
            &rss(&[("3", "Third"), ("2", "Second, fixed"), ("1", "First")]),
        );
        *clock.lock().unwrap() += REFRESH_SECS as i64 * 1000;
        e.refresh(None, false).await.unwrap();
        assert_eq!(web.asked.lock().unwrap()[1].etag.as_deref(), Some("\"e1\""));
        let its = items(&e).await;
        let titles: Vec<_> = its.iter().map(|i| i["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["First", "Second, fixed", "Third"]);
        assert_eq!(its[0]["read"], true);

        // Unchanged: nothing written.
        web.serve("https://tram.example/feed.xml", Ok(Fetched::NotModified));
        e.refresh(None, true).await.unwrap();
        assert_eq!(items(&e).await.len(), 3);

        // Deleted: its items go too.
        e.docs.delete(&f.id).await.unwrap();
        e.refresh(None, false).await.unwrap();
        assert!(items(&e).await.is_empty());
        assert!(e.status().is_empty());
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![90u8; (w * h * 3) as usize]).unwrap();
        out
    }

    fn picture(web: &Web, url: &str, status: u16, body: Vec<u8>) {
        let r = Response { status, url: url.into(), body, ..Response::default() };
        web.serve(url, Ok(Fetched::Ok(r)));
    }

    /// A feed of one item showing `imgs`.
    fn picture_feed(imgs: &[&str]) -> String {
        let imgs: String = imgs.iter().map(|src| format!("&lt;img src=&quot;{src}&quot;&gt;")).collect();
        format!(
            "<rss><channel><title>Comics</title><item><guid>1</guid><title>One</title>\
             <description>&lt;p&gt;Today&lt;/p&gt;{imgs}</description></item></channel></rss>"
        )
    }

    #[tokio::test]
    async fn an_items_pictures_from_the_web_are_fetched_and_cached() {
        let web = Arc::new(Web::default());
        let clock = Arc::new(Mutex::new(CLOCK));
        let e = engine(web.clone(), clock.clone());
        let comic = png(40, 30);
        picture(&web, "https://comics.example/1.png", 200, comic.clone());
        picture(&web, "https://comics.example/gone.png", 404, vec![]);
        picture(&web, "https://comics.example/page.png", 200, b"<html>not a picture</html>".to_vec());
        web.serve("https://slow.example/2.png", Err(Error::Timeout));
        web.rss(
            "https://comics.example/rss",
            &picture_feed(&[
                // http: is fetched as https:, never in the clear.
                "http://comics.example/1.png",
                "https://comics.example/gone.png",
                "https://comics.example/page.png",
                "https://slow.example/2.png",
            ]),
        );
        e.docs.create(FEED, data(json!({"url": "https://comics.example/rss"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        let asked = |web: &Web| -> Vec<String> {
            web.asked.lock().unwrap().iter().map(|r| r.url.clone()).filter(|u| !u.ends_with("rss")).collect()
        };
        assert_eq!(
            asked(&web),
            [
                "https://comics.example/1.png",
                "https://comics.example/gone.png",
                "https://comics.example/page.png",
                "https://slow.example/2.png"
            ]
        );
        assert!(web.asked.lock().unwrap()[1].accept.as_deref() == Some(webimage::ACCEPT));
        // One to try again: the item waits for it.
        assert!(!items(&e).await[0].contains_key("htmlImages"));

        // Next time only that one is fetched, and once it's had its tries the
        // item keeps what it got.
        for _ in 1..PICTURE_TRIES {
            *clock.lock().unwrap() += REFRESH_SECS as i64 * 1000;
            e.refresh(None, false).await.unwrap();
        }
        assert_eq!(asked(&web).iter().filter(|u| u.contains("slow")).count(), PICTURE_TRIES as usize);
        assert_eq!(asked(&web).iter().filter(|u| u.contains("1.png")).count(), 1, "fetched once");
        let hash = ::db::sha256::hex(&comic);
        assert_eq!(items(&e).await[0]["htmlImages"], json!({"http://comics.example/1.png": hash}));
        let before = asked(&web).len();
        *clock.lock().unwrap() += REFRESH_SECS as i64 * 1000;
        e.refresh(None, false).await.unwrap();
        assert_eq!(asked(&web).len(), before, "nothing more to fetch");

        // It's a cached copy for the item, which history doesn't keep: once the
        // user clears the cache it's gone, and the next refresh fetches it again.
        assert_eq!(e.docs.0.borrow().cache_docs(&hash).unwrap().len(), 1);
        assert_eq!(e.docs.0.borrow_mut().clear_cache().unwrap(), [(hash.clone(), comic.len() as u64)]);
        web.serve("https://comics.example/rss", Ok(Fetched::NotModified));
        e.refresh(None, true).await.unwrap();
        assert_eq!(asked(&web).iter().filter(|u| u.contains("1.png")).count(), 2, "fetched again");
        assert_eq!(items(&e).await[0]["htmlImages"], json!({"http://comics.example/1.png": hash}));
        assert!(e.docs.0.borrow().missing_blobs(std::slice::from_ref(&hash)).unwrap().is_empty());
    }

    #[tokio::test]
    async fn items_an_older_feedd_kept_get_the_pictures_it_missed() {
        // NASA's Image of the Day: the picture is only an enclosure, which
        // feedd before PARSER_VERSION 2 left out of the item's HTML.
        let web = Arc::new(Web::default());
        let clock = Arc::new(Mutex::new(CLOCK));
        let e = engine(web.clone(), clock.clone());
        let photo = png(40, 30);
        picture(&web, "https://www.nasa.example/1.png", 200, photo.clone());
        web.rss(
            "https://www.nasa.example/iotd",
            "<rss><channel><title>Image of the Day</title><item><guid>1</guid><title>Orion</title>\
             <description>The crew inspects Orion.</description>\
             <enclosure url=\"https://www.nasa.example/1.png\" length=\"9\" type=\"image/png\"/>\
             </item></channel></rss>",
        );
        let f = e.docs.create(FEED, data(json!({"url": "https://www.nasa.example/iotd"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        let hash = ::db::sha256::hex(&photo);
        assert_eq!(items(&e).await[0]["htmlImages"], json!({"https://www.nasa.example/1.png": hash}));

        // As an older feedd left it: text only, no pictures, read by version 1.
        let id = e.docs.query(Query::all(FEED_ITEM)).await.unwrap()[0].id.clone();
        let old_tree = serde_json::to_value(simplehtml::normalize("The crew inspects Orion.")).unwrap();
        e.docs.update(&id, data(json!({"htmlTree": old_tree, "htmlImages": {}}))).await.unwrap();
        e.state.borrow_mut().feeds.get_mut(&f.id).unwrap().parser = 1;

        // Fetched in full (no ETag), its HTML rebuilt and its picture fetched.
        *clock.lock().unwrap() += REFRESH_SECS as i64 * 1000;
        e.refresh(None, false).await.unwrap();
        let last_feed_fetch =
            web.asked.lock().unwrap().iter().rev().find(|r| r.url.ends_with("iotd")).cloned();
        assert_eq!(last_feed_fetch.unwrap().etag, None);
        let it = &items(&e).await[0];
        let srcs = picture_srcs(&it["htmlTree"]);
        assert_eq!(srcs, ["https://www.nasa.example/1.png"]);
        assert_eq!(it["htmlImages"], json!({"https://www.nasa.example/1.png": hash}));
        assert_eq!(e.state.borrow().feeds[&f.id].parser, PARSER_VERSION);

        // Current now: the ETag is sent again, and the item is left alone.
        *clock.lock().unwrap() += REFRESH_SECS as i64 * 1000;
        e.refresh(None, false).await.unwrap();
        let last_feed_fetch =
            web.asked.lock().unwrap().iter().rev().find(|r| r.url.ends_with("iotd")).cloned();
        assert_eq!(last_feed_fetch.unwrap().etag.as_deref(), Some("\"e1\""));
    }

    #[tokio::test]
    async fn a_picture_too_big_to_fetch_unasked_is_fetched_when_asked() {
        let web = Arc::new(Web::default());
        let clock = Arc::new(Mutex::new(CLOCK));
        let e = engine(web.clone(), clock.clone());
        let mut big = png(40, 30);
        big.resize(webimage::MAX_BYTES + 1, 0);
        picture(&web, "https://comics.example/big.png", 200, big.clone());
        web.serve("https://comics.example/huge.png", Err(Error::TooBig));
        picture(&web, "https://comics.example/small.png", 200, png(4, 4));
        web.rss(
            "https://comics.example/rss",
            &picture_feed(&[
                "https://comics.example/big.png",
                "https://comics.example/huge.png",
                "https://comics.example/small.png",
            ]),
        );
        e.docs.create(FEED, data(json!({"url": "https://comics.example/rss"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        let it = &items(&e).await[0];
        assert_eq!(it["htmlImages"].as_object().unwrap().len(), 1, "only the small one");
        assert_eq!(
            it["htmlImagesTooBig"],
            json!({"https://comics.example/big.png": webimage::MAX_BYTES + 1, "https://comics.example/huge.png": 0})
        );
        // Not tried again unasked.
        let asked = web.asked.lock().unwrap().len();
        *clock.lock().unwrap() += REFRESH_SECS as i64 * 1000;
        e.refresh(None, false).await.unwrap();
        assert_eq!(web.asked.lock().unwrap().iter().skip(asked).filter(|r| r.url.contains("big")).count(), 0);

        let id = e.docs.query(Query::all(FEED_ITEM)).await.unwrap()[0].id.clone();
        // Only a picture the item offers.
        assert!(e.load_picture(&id, "https://comics.example/other.png", |_| {}).await.is_err());
        // Asked: fetched with room for it, and kept.
        let told = Arc::new(Mutex::new(Vec::new()));
        let heard = told.clone();
        e.load_picture(&id, "https://comics.example/big.png", move |p| heard.lock().unwrap().push(p))
            .await
            .unwrap();
        let total = Some(big.len() as u64);
        assert_eq!(
            *told.lock().unwrap(),
            [fetch::Progress::bytes(big.len() as u64, total)],
            "its progress is told"
        );
        let last = web.asked.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.max_body, Some(webimage::MAX_ASKED_BYTES));
        let it = &items(&e).await[0];
        assert_eq!(it["htmlImages"]["https://comics.example/big.png"], ::db::sha256::hex(&big));
        assert_eq!(it["htmlImagesTooBig"], json!({"https://comics.example/huge.png": 0}));
        // Too big even when asked: it says so, and stops being offered.
        let why = e.load_picture(&id, "https://comics.example/huge.png", |_| {}).await.unwrap_err();
        assert!(why.contains("too big"), "{why}");
        assert!(!items(&e).await[0].contains_key("htmlImagesTooBig"));
    }

    #[tokio::test]
    async fn a_refresh_fetches_only_so_many_pictures() {
        let web = Arc::new(Web::default());
        let clock = Arc::new(Mutex::new(CLOCK));
        let e = engine(web.clone(), clock.clone());
        let items_xml: String = (0..30)
            .map(|i| {
                picture(&web, &format!("https://comics.example/{i}a.png"), 200, png(2, 2 + i));
                picture(&web, &format!("https://comics.example/{i}b.png"), 200, png(3, 2 + i));
                format!(
                    "<item><guid>{i}</guid><title>Day {i}</title><pubDate>Mon, 07 Dec 2026 10:{i:02}:00 GMT</pubDate>\
                     <description>&lt;img src=&quot;https://comics.example/{i}a.png&quot;&gt;\
                     &lt;img src=&quot;https://comics.example/{i}b.png&quot;&gt;</description></item>"
                )
            })
            .collect();
        web.rss("https://comics.example/rss", &format!("<rss><channel>{items_xml}</channel></rss>"));
        e.docs.create(FEED, data(json!({"url": "https://comics.example/rss"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        let done = |its: &[Map<String, Value>]| its.iter().filter(|i| i.contains_key("htmlImages")).count();
        assert_eq!(done(&items(&e).await), PICTURES_PER_REFRESH / 2);
        assert_eq!(web.asked.lock().unwrap().len(), 1 + PICTURES_PER_REFRESH);
        // The feed's first items (its newest) got theirs first.
        let its = items(&e).await;
        assert!(its.iter().find(|i| i["key"] == "29").unwrap().contains_key("htmlImages"));
        assert!(!its.iter().find(|i| i["key"] == "0").unwrap().contains_key("htmlImages"));
        // The rest come with the next refresh, though the feed hasn't changed.
        web.serve("https://comics.example/rss", Ok(Fetched::NotModified));
        e.refresh(None, true).await.unwrap();
        assert_eq!(done(&items(&e).await), 30);
        // An item that changes has its pictures fetched again.
        picture(&web, "https://comics.example/new.png", 200, png(5, 5));
        let changed = items_xml.replacen("Day 0<", "Day 0, fixed<", 1).replacen("0a.png", "new.png", 1);
        web.rss("https://comics.example/rss", &format!("<rss><channel>{changed}</channel></rss>"));
        e.refresh(None, true).await.unwrap();
        let day0 = items(&e).await.into_iter().find(|i| i["key"] == "0").unwrap();
        assert!(day0["htmlImages"].get("https://comics.example/new.png").is_some(), "{day0:?}");
    }

    #[tokio::test]
    async fn a_failing_feed_says_why_and_backs_off() {
        let web = Arc::new(Web::default());
        let clock = Arc::new(Mutex::new(CLOCK));
        let e = engine(web.clone(), clock.clone());
        let f = e.docs.create(FEED, data(json!({"url": "https://nowhere.example/"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        assert!(feed(&e, &f.id).await["error"].as_str().unwrap().contains("couldn't be found"));
        let s = &e.status()[0];
        assert_eq!((s.failures, s.next), (1, Some(CLOCK + FIRST_BACKOFF_SECS as i64 * 1000)));
        e.refresh(None, true).await.unwrap();
        assert_eq!(e.status()[0].next, Some(CLOCK + 2 * FIRST_BACKOFF_SECS as i64 * 1000));

        // A 429 waits as long as it says; a page that isn't a feed says so.
        let busy = Response {
            status: 429,
            url: "https://nowhere.example/".into(),
            retry_after: Some("7200".into()),
            ..Response::default()
        };
        web.serve("https://nowhere.example/", Ok(Fetched::Ok(busy)));
        e.refresh(None, true).await.unwrap();
        assert_eq!(e.status()[0].next, Some(CLOCK + 7200 * 1000));
        web.rss("https://nowhere.example/", "<html><body>a page</body></html>");
        e.refresh(None, true).await.unwrap();
        assert_eq!(feed(&e, &f.id).await["error"], NO_FEED_FOUND);
        web.rss("https://nowhere.example/", "not a feed");
        e.refresh(None, true).await.unwrap();
        assert_eq!(feed(&e, &f.id).await["error"], "This isn't a feed Feeds can read.");

        // Working again clears the error.
        web.rss("https://nowhere.example/", &rss(&[("1", "One")]));
        e.refresh(Some(&f.id), false).await.unwrap();
        assert!(!feed(&e, &f.id).await.contains_key("error"));
        assert_eq!(e.status()[0].failures, 0);
    }

    #[tokio::test]
    async fn an_http_feed_without_https_says_so_and_isnt_tried_again() {
        let web = Arc::new(Web::default());
        let clock = Arc::new(Mutex::new(CLOCK));
        let e = engine(web.clone(), clock.clone());
        let f = e.docs.create(FEED, data(json!({"url": "http://plain.example/rss"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        assert_eq!(web.asked.lock().unwrap()[0].url, "https://plain.example/rss");
        let fd = feed(&e, &f.id).await;
        assert_eq!(
            (fd["url"].as_str(), fd["error"].as_str()),
            (Some("http://plain.example/rss"), Some(NO_HTTPS))
        );
        *clock.lock().unwrap() += 30 * 24 * 3_600_000;
        e.refresh(None, false).await.unwrap();
        assert_eq!(web.asked.lock().unwrap().len(), 1);
        // Asked for, it's tried once more.
        e.refresh(Some(&f.id), false).await.unwrap();
        assert_eq!(web.asked.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn an_http_feed_already_subscribed_as_https_is_dropped() {
        let web = Arc::new(Web::default());
        web.rss("https://tram.example/feed.xml", &rss(&[("1", "One")]));
        let e = engine(web.clone(), Arc::new(Mutex::new(CLOCK)));
        e.docs.create(FEED, data(json!({"url": "https://tram.example/feed.xml"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        e.docs.create(FEED, data(json!({"url": "http://tram.example/feed.xml"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        e.refresh(None, false).await.unwrap();
        let feeds = e.docs.query(Query::all(FEED)).await.unwrap();
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds[0].data["url"], "https://tram.example/feed.xml");
        assert_eq!(items(&e).await.len(), 1);
    }

    #[tokio::test]
    async fn a_feed_moved_for_good_gets_its_new_address() {
        let web = Arc::new(Web::default());
        let e = engine(web.clone(), Arc::new(Mutex::new(CLOCK)));
        let moved = Response {
            status: 200,
            url: "https://new.example/rss".into(),
            moved: true,
            body: rss(&[("1", "One")]).into_bytes(),
            ..Response::default()
        };
        web.serve("https://old.example/rss", Ok(Fetched::Ok(moved)));
        let f = e
            .docs
            .create(FEED, data(json!({"url": "https://old.example/rss", "title": "Mine"})))
            .await
            .unwrap();
        e.refresh(None, false).await.unwrap();
        let fd = feed(&e, &f.id).await;
        assert_eq!(fd["url"], "https://new.example/rss");
        // The user's own title stays.
        assert_eq!(fd["title"], "Mine");
    }

    #[tokio::test]
    async fn a_sites_page_leads_to_its_feed() {
        let web = Arc::new(Web::default());
        let e = engine(web.clone(), Arc::new(Mutex::new(CLOCK)));
        let page = r#"<!doctype html><html><head><link rel="alternate" type="application/atom+xml" href="/atom.xml"></head></html>"#;
        web.rss("https://bold.example/", page);
        web.rss(
            "https://bold.example/atom.xml",
            "<feed xmlns='http://www.w3.org/2005/Atom'><title>Bold</title><entry><id>1</id><title>One</title></entry></feed>",
        );
        let f = e.docs.create(FEED, data(json!({"url": "https://bold.example/"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        assert_eq!(feed(&e, &f.id).await["url"], "https://bold.example/atom.xml");
        assert!(items(&e).await.is_empty(), "the page has no items");
        // The next look fetches the feed it names.
        e.refresh(None, false).await.unwrap();
        let fd = feed(&e, &f.id).await;
        assert_eq!(fd["title"], "Bold");
        assert_eq!(items(&e).await[0]["title"], "One");
    }

    #[tokio::test]
    async fn a_page_found_as_a_feed_that_is_a_page_again_fails() {
        let web = Arc::new(Web::default());
        let e = engine(web.clone(), Arc::new(Mutex::new(CLOCK)));
        let to = |href: &str| {
            format!("<html><head><link rel=alternate type=application/rss+xml href={href}></head></html>")
        };
        web.rss("https://a.example/", &to("https://b.example/"));
        web.rss("https://b.example/", &to("https://a.example/"));
        let f = e.docs.create(FEED, data(json!({"url": "https://a.example/"}))).await.unwrap();
        e.refresh(None, false).await.unwrap();
        e.refresh(None, false).await.unwrap();
        let fd = feed(&e, &f.id).await;
        assert_eq!(fd["url"], "https://b.example/");
        assert_eq!(fd["error"], NO_FEED_FOUND);
        assert_eq!(web.asked.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn old_items_go_but_starred_and_current_ones_stay() {
        let web = Arc::new(Web::default());
        let clock = Arc::new(Mutex::new(CLOCK));
        let e = engine(web.clone(), clock.clone());
        let f = e.docs.create(FEED, data(json!({"url": "https://tram.example/feed.xml"}))).await.unwrap();
        let day = 24 * 3600 * 1000;
        // Three old read items (one starred), one old unread, and more than
        // KEEP_ITEMS recent ones.
        for (key, date, read, starred) in [
            ("old-read", CLOCK - 100 * day, true, false),
            ("old-starred", CLOCK - 100 * day, true, true),
            ("old-unread", CLOCK - 100 * day, false, false),
            ("old-current", CLOCK - 100 * day, true, false),
        ] {
            let d =
                json!({"feed": {"$link": f.id}, "key": key, "date": date, "read": read, "starred": starred});
            e.docs.create(FEED_ITEM, data(d)).await.unwrap();
        }
        for n in 0..KEEP_ITEMS - 10 {
            let d = json!({"feed": {"$link": f.id}, "key": format!("r{n}"), "date": CLOCK - n as i64 * 1000, "read": false});
            e.docs.create(FEED_ITEM, data(d)).await.unwrap();
        }
        for n in 0..20 {
            let d = json!({"feed": {"$link": f.id}, "key": format!("ancient{n}"), "date": CLOCK - 200 * day - n, "read": false});
            e.docs.create(FEED_ITEM, data(d)).await.unwrap();
        }
        web.rss("https://tram.example/feed.xml", &rss(&[("old-current", "Still here")]));
        e.refresh(None, false).await.unwrap();
        let all = e.docs.query(Query { limit: Some(10_000), ..Query::all(FEED_ITEM) }).await.unwrap();
        let keys: BTreeSet<String> =
            all.iter().map(|d| d.data["key"].as_str().unwrap().to_string()).collect();
        assert!(keys.contains("old-starred"));
        assert!(keys.contains("old-current"));
        // Read and old: gone. Unread and among the newest KEEP_ITEMS: kept.
        assert!(!keys.contains("old-read"));
        assert!(keys.contains("old-unread"));
        assert_eq!(keys.iter().filter(|k| k.starts_with('r')).count(), KEEP_ITEMS - 10);
        // Past the newest KEEP_ITEMS, unread or not, they go: 490 recent and
        // 4 old come first, so 6 of the 20 ancient ones stay.
        assert_eq!(keys.iter().filter(|k| k.starts_with("ancient")).count(), 6);
    }
}
