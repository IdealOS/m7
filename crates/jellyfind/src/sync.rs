//! A sync: the server's libraries and what's in them made `JellyfinItem`
//! documents, then their posters fetched.
//!
//! Each item is one document, found again by its `jid` (the server's id). A
//! document is changed only when what the server says of it has; one the server
//! no longer has is deleted, once every library has been read (a sync that
//! fails part way deletes nothing). Posters come last, so the library shows
//! before they're all in: one is fetched when the item has a poster and its
//! document hasn't got that one (the server's tag for it changed, or the cached
//! copy was let go).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use protocol::db::{Doc, Query};
use protocol::jellyfin::ITEM_TYPE;
use serde_json::{Map, Value, json};

use crate::api::{self, Api, Item, Session};
use crate::docs::Docs;

/// Items asked for at a time.
pub const PAGE: u32 = 200;
/// A poster's height, in pixels: twice the tallest the app shows one.
pub const POSTER_HEIGHT: u32 = 480;
/// How long a cached poster is kept, in ms (it's fetched again if let go).
pub const POSTER_KEEP_MS: i64 = 180 * 24 * 60 * 60 * 1000;
/// The longest overview kept, in characters.
const MAX_OVERVIEW: usize = 3900;

/// The fields a document's data holds that come from the server's item, so
/// each is compared, and cleared when the server stops saying it.
pub const FIELDS: &[&str] = &[
    "jid",
    "kind",
    "name",
    "sortName",
    "library",
    "collection",
    "series",
    "seriesName",
    "season",
    "index",
    "parentIndex",
    "year",
    "overview",
    "runtime",
    "added",
    "played",
    "position",
    "width",
    "height",
    "nextUp",
];

/// What a sync did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub created: usize,
    pub changed: usize,
    pub deleted: usize,
    pub posters: usize,
}

/// Why a sync stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    /// The server, in words for the user.
    Server(api::Error),
    /// The database.
    Db(String),
    /// Signed out while it ran.
    Cancelled,
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stop::Server(e) => write!(f, "{e}"),
            Stop::Db(e) => write!(f, "couldn't store the library: {e}"),
            Stop::Cancelled => f.write_str("signed out"),
        }
    }
}

/// Run a blocking call to the server off this thread.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> api::Result<T> + Send + 'static,
) -> api::Result<T> {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|e| Err(api::Error::Unreachable(e.to_string())))
}

/// A kind of collection a library holds that jellyfind syncs: films, shows,
/// home videos, or a mix (no collection type).
fn synced_collection(c: Option<&str>) -> Option<&'static str> {
    match c {
        Some("movies") => Some("movies"),
        Some("tvshows") => Some("tvshows"),
        Some("homevideos") => Some("homevideos"),
        None | Some("") | Some("mixed") => Some("mixed"),
        _ => None,
    }
}

/// Ticks (100 ns) as seconds.
fn secs(ticks: i64) -> f64 {
    (ticks.max(0) as f64 / 10_000_000.0 * 1000.0).round() / 1000.0
}

/// An ISO 8601 time as ms since the epoch.
fn ms(iso: &str) -> Option<i64> {
    iso.parse::<jiff::Timestamp>().ok().map(|t| t.as_millisecond())
}

/// A library's document data, or `None` if it isn't one jellyfind syncs.
pub fn library_data(view: &Item) -> Option<Map<String, Value>> {
    let collection = synced_collection(view.collection_type.as_deref())?;
    if view.id.is_empty() {
        return None;
    }
    let mut d = Map::new();
    d.insert("jid".into(), json!(view.id));
    d.insert("kind".into(), json!("library"));
    d.insert("name".into(), json!(view.name.clone().unwrap_or_default()));
    if let Some(s) = view.sort_name.as_ref().filter(|s| !s.is_empty()) {
        d.insert("sortName".into(), json!(s));
    }
    d.insert("collection".into(), json!(collection));
    Some(d)
}

/// An item's document data, in `library`, or `None` if it isn't a kind
/// jellyfind keeps.
pub fn item_data(item: &Item, library: &str) -> Option<Map<String, Value>> {
    let kind = match item.kind.as_deref()? {
        "Movie" => "movie",
        "Series" => "series",
        "Season" => "season",
        "Episode" => "episode",
        "Video" => "video",
        _ => return None,
    };
    if item.id.is_empty() {
        return None;
    }
    let mut d = Map::new();
    let mut put = |k: &str, v: Value| {
        d.insert(k.into(), v);
    };
    let text = |s: &Option<String>| s.as_ref().filter(|s| !s.is_empty()).cloned();
    put("jid", json!(item.id));
    put("kind", json!(kind));
    put("name", json!(item.name.clone().unwrap_or_default()));
    put("library", json!(library));
    if let Some(s) = text(&item.sort_name) {
        put("sortName", json!(s));
    }
    if matches!(kind, "season" | "episode") {
        if let Some(s) = text(&item.series_id) {
            put("series", json!(s));
        }
        if let Some(s) = text(&item.series_name) {
            put("seriesName", json!(s));
        }
    }
    if kind == "episode"
        && let Some(s) = text(&item.season_id)
    {
        put("season", json!(s));
    }
    if let Some(i) = item.index_number {
        put("index", json!(i));
    }
    if kind == "episode"
        && let Some(i) = item.parent_index_number
    {
        put("parentIndex", json!(i));
    }
    if let Some(y) = item.production_year {
        put("year", json!(y));
    }
    if let Some(o) = text(&item.overview) {
        let o: String = o.chars().take(MAX_OVERVIEW).collect();
        put("overview", json!(o.trim()));
    }
    if let Some(t) = item.run_time_ticks.filter(|&t| t > 0) {
        put("runtime", json!(secs(t)));
    }
    if let Some(a) = item.date_created.as_deref().and_then(ms) {
        put("added", json!(a));
    }
    if let Some(u) = &item.user_data {
        put("played", json!(u.played));
        if u.playback_position_ticks > 0 && !u.played {
            put("position", json!(secs(u.playback_position_ticks)));
        }
    }
    if let (Some(w), Some(h)) = (item.width.filter(|&w| w > 0), item.height.filter(|&h| h > 0)) {
        put("width", json!(w));
        put("height", json!(h));
    }
    Some(d)
}

/// The merge patch that makes `old` say what `new` does, over [`FIELDS`]; empty
/// if it says it already.
pub fn patch(old: &Map<String, Value>, new: &Map<String, Value>) -> Map<String, Value> {
    let mut p = Map::new();
    for &f in FIELDS {
        match (old.get(f), new.get(f)) {
            (a, Some(b)) if a != Some(b) => {
                p.insert(f.into(), b.clone());
            }
            (Some(_), None) => {
                p.insert(f.into(), Value::Null);
            }
            _ => {}
        }
    }
    p
}

/// The places of the episodes in Next up, by jid: 0 is the one to show first.
type NextUp = HashMap<String, usize>;

/// Ask the server what's next up. `None` if it couldn't say: a server that
/// fails at this one still has a library to sync, and what was next up stays.
async fn next_up(api: &Arc<dyn Api>, s: &Session) -> Result<Option<NextUp>, Stop> {
    let (a, session) = (api.clone(), s.clone());
    match blocking(move || a.next_up(&session)).await {
        Ok(items) => Ok(Some(items.into_iter().enumerate().map(|(n, i)| (i.id, n)).collect())),
        Err(api::Error::Denied) => Err(Stop::Server(api::Error::Denied)),
        Err(e) => {
            log::info!("jellyfind: the server couldn't say what's next up: {e}");
            Ok(None)
        }
    }
}

/// Bring only `nextUp` up to date, as after an episode was watched: quicker
/// than a sync, which reads every library.
pub async fn refresh_next_up<D: Docs>(docs: &D, api: Arc<dyn Api>, s: &Session) -> Result<(), Stop> {
    let Some(next) = next_up(&api, s).await? else { return Ok(()) };
    for d in all_items(docs).await.map_err(Stop::Db)? {
        let place = d.data.get("jid").and_then(Value::as_str).and_then(|jid| next.get(jid)).map(|n| json!(n));
        if d.data.get("nextUp") != place.as_ref() {
            let mut p = Map::new();
            p.insert("nextUp".into(), place.unwrap_or(Value::Null));
            docs.update(&d.id, p).await.map_err(Stop::Db)?;
        }
    }
    Ok(())
}

/// A document's id, data and poster tag wanted, by jid, as the sync goes.
struct Known {
    docs: HashMap<String, Doc>,
    seen: HashSet<String>,
    /// Posters wanted: jid, and the server's tag.
    posters: Vec<(String, String)>,
}

/// Sync the library `s` can see into `docs`. `cancelled` is asked between
/// steps; `progress` hears libraries done of all of them.
pub async fn sync<D: Docs>(
    docs: &D,
    api: Arc<dyn Api>,
    s: &Session,
    now: i64,
    cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Summary, Stop> {
    let mut summary = Summary::default();
    let existing = all_items(docs).await.map_err(Stop::Db)?;
    let mut known = Known { docs: HashMap::new(), seen: HashSet::new(), posters: Vec::new() };
    for d in existing {
        if let Some(jid) = d.data.get("jid").and_then(Value::as_str) {
            // Two for one jid (shouldn't happen): keep the first, drop the rest.
            if known.docs.contains_key(jid) {
                docs.delete(&d.id).await.map_err(Stop::Db)?;
                summary.deleted += 1;
            } else {
                known.docs.insert(jid.to_owned(), d);
            }
        }
    }

    let (a, session) = (api.clone(), s.clone());
    let views = blocking(move || a.views(&session)).await.map_err(Stop::Server)?;
    let libraries: Vec<(&Item, Map<String, Value>)> =
        views.iter().filter_map(|v| library_data(v).map(|d| (v, d))).collect();
    let next = next_up(&api, s).await?;
    let total = libraries.len() as u64;
    progress(0, total);
    for (n, (view, data)) in libraries.iter().enumerate() {
        if cancelled() {
            return Err(Stop::Cancelled);
        }
        keep(docs, &mut known, view, data.clone(), &mut summary).await?;
        let mut start = 0;
        loop {
            let (a, session, lib) = (api.clone(), s.clone(), view.id.clone());
            let page = blocking(move || a.items(&session, &lib, start, PAGE)).await.map_err(Stop::Server)?;
            if cancelled() {
                return Err(Stop::Cancelled);
            }
            let got = page.items.len() as u32;
            for item in &page.items {
                if let Some(mut d) = item_data(item, &view.id) {
                    let place = match &next {
                        Some(next) => next.get(&item.id).map(|n| json!(n)),
                        None => known.docs.get(&item.id).and_then(|d| d.data.get("nextUp").cloned()),
                    };
                    if let Some(place) = place {
                        d.insert("nextUp".into(), place);
                    }
                    keep(docs, &mut known, item, d, &mut summary).await?;
                }
            }
            start += got;
            if got == 0 || start >= page.total_record_count {
                break;
            }
        }
        progress(n as u64 + 1, total);
    }

    // Everything read: what the server no longer has goes.
    let gone: Vec<String> =
        known.docs.iter().filter(|(jid, _)| !known.seen.contains(*jid)).map(|(_, d)| d.id.clone()).collect();
    for id in gone {
        docs.delete(&id).await.map_err(Stop::Db)?;
        summary.deleted += 1;
    }

    // Posters whose cached copy was let go are fetched again too.
    let held: Vec<String> = known
        .seen
        .iter()
        .filter_map(|jid| known.docs.get(jid)?.data.get("poster")?.as_str().map(str::to_owned))
        .collect();
    let missing: HashSet<String> = if held.is_empty() {
        HashSet::new()
    } else {
        docs.missing_blobs(held).await.map_err(Stop::Db)?.into_iter().collect()
    };
    for jid in &known.seen {
        let Some(d) = known.docs.get(jid) else { continue };
        if let Some(p) = d.data.get("poster").and_then(Value::as_str)
            && missing.contains(p)
            && let Some(tag) = d.data.get("posterTag").and_then(Value::as_str)
            && !known.posters.iter().any(|(j, _)| j == jid)
        {
            known.posters.push((jid.clone(), tag.to_owned()));
        }
    }
    for (jid, tag) in std::mem::take(&mut known.posters) {
        if cancelled() {
            return Err(Stop::Cancelled);
        }
        let Some(doc) = known.docs.get(&jid) else { continue };
        let (a, session, j, t) = (api.clone(), s.clone(), jid.clone(), tag.clone());
        let bytes = match blocking(move || a.poster(&session, &j, &t, POSTER_HEIGHT)).await {
            Ok(b) if is_picture(&b) => b,
            // A poster that can't be had is left out; the item still shows.
            Ok(_) | Err(api::Error::Unreachable(_)) => continue,
            Err(e) => return Err(Stop::Server(e)),
        };
        let hash = docs.put_blob(bytes).await.map_err(Stop::Db)?;
        docs.cache_blob(&hash, &doc.id, now + POSTER_KEEP_MS).await.map_err(Stop::Db)?;
        let mut p = Map::new();
        p.insert("poster".into(), json!(hash));
        p.insert("posterTag".into(), json!(tag));
        docs.update(&doc.id, p).await.map_err(Stop::Db)?;
        summary.posters += 1;
    }
    Ok(summary)
}

/// Every `JellyfinItem`, a page at a time (a bus message holds only so much).
pub async fn all_items<D: Docs>(docs: &D) -> Result<Vec<Doc>, String> {
    const AT_ONCE: u32 = 1000;
    let mut all = Vec::new();
    loop {
        let mut q = Query::all(ITEM_TYPE);
        q.limit = Some(AT_ONCE);
        q.offset = Some(all.len() as u32);
        let page = docs.query(q).await?;
        let n = page.len();
        all.extend(page);
        if n < AT_ONCE as usize {
            return Ok(all);
        }
    }
}

/// A JPEG or PNG, by its first bytes.
fn is_picture(b: &[u8]) -> bool {
    b.starts_with(&[0xff, 0xd8, 0xff]) || b.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Make or change `item`'s document to say `data`, and note its poster if it
/// needs fetching.
async fn keep<D: Docs>(
    docs: &D,
    known: &mut Known,
    item: &Item,
    data: Map<String, Value>,
    summary: &mut Summary,
) -> Result<(), Stop> {
    if !known.seen.insert(item.id.clone()) {
        return Ok(()); // listed twice (in two libraries): the first counts
    }
    let doc = match known.docs.get(&item.id) {
        Some(old) => {
            let p = patch(&old.data, &data);
            if p.is_empty() {
                old.clone()
            } else {
                summary.changed += 1;
                docs.update(&old.id, p).await.map_err(Stop::Db)?
            }
        }
        None => {
            summary.created += 1;
            docs.create(ITEM_TYPE, data).await.map_err(Stop::Db)?
        }
    };
    let tag = item.image_tags.as_ref().and_then(|t| t.primary.clone()).filter(|t| !t.is_empty());
    let has = doc.data.get("posterTag").and_then(Value::as_str);
    match tag {
        Some(t) if has != Some(t.as_str()) || doc.data.get("poster").is_none() => {
            known.posters.push((item.id.clone(), t));
        }
        None if has.is_some() => {
            let mut p = Map::new();
            p.insert("poster".into(), Value::Null);
            p.insert("posterTag".into(), Value::Null);
            docs.update(&doc.id, p).await.map_err(Stop::Db)?;
        }
        _ => {}
    }
    known.docs.insert(item.id.clone(), doc);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ImageTags, UserData};

    #[test]
    fn an_episode_becomes_a_document() {
        let e = Item {
            id: "e1".into(),
            name: Some("Pilot".into()),
            kind: Some("Episode".into()),
            series_id: Some("s1".into()),
            series_name: Some("Show".into()),
            season_id: Some("se1".into()),
            index_number: Some(2),
            parent_index_number: Some(1),
            run_time_ticks: Some(26_000_000_000),
            date_created: Some("2024-03-01T10:00:00.0000000Z".into()),
            user_data: Some(UserData { played: false, playback_position_ticks: 6_000_000_000 }),
            image_tags: Some(ImageTags { primary: Some("t".into()) }),
            ..Item::default()
        };
        let d = Value::Object(item_data(&e, "lib").unwrap());
        assert_eq!(
            d,
            json!({
                "jid": "e1", "kind": "episode", "name": "Pilot", "library": "lib", "series": "s1",
                "seriesName": "Show", "season": "se1", "index": 2, "parentIndex": 1, "runtime": 2600.0,
                "added": 1_709_287_200_000i64, "played": false, "position": 600.0
            })
        );
        let watched = Item { user_data: Some(UserData { played: true, playback_position_ticks: 5 }), ..e };
        assert!(item_data(&watched, "lib").unwrap().get("position").is_none(), "a finished one has no place");
        assert!(
            item_data(&Item { id: "x".into(), kind: Some("Audio".into()), ..Item::default() }, "l").is_none()
        );
    }

    #[test]
    fn only_video_libraries_are_kept() {
        let view = |c: Option<&str>| Item {
            id: "v".into(),
            name: Some("V".into()),
            collection_type: c.map(Into::into),
            ..Item::default()
        };
        assert_eq!(library_data(&view(Some("movies"))).unwrap()["collection"], "movies");
        assert_eq!(library_data(&view(None)).unwrap()["collection"], "mixed");
        assert!(library_data(&view(Some("music"))).is_none());
        assert!(library_data(&view(Some("boxsets"))).is_none());
    }

    #[test]
    fn a_patch_has_only_what_changed() {
        let old = json!({"jid": "a", "name": "A", "position": 5.0, "poster": "p"});
        let new = json!({"jid": "a", "name": "B"});
        let p = patch(old.as_object().unwrap(), new.as_object().unwrap());
        assert_eq!(
            Value::Object(p),
            json!({"name": "B", "position": null}),
            "the poster isn't the server's to clear here"
        );
        assert!(patch(new.as_object().unwrap(), new.as_object().unwrap()).is_empty());
    }
}
