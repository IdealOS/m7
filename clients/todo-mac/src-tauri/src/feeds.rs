//! The device's news feeds, to read here too.
//!
//! The device's `feedd` fetches them, and its database is all this app needs: making a
//! `Feed` subscribes to it, deleting one unsubscribes, and feedd sees to the rest
//! (`crates/protocol/src/feed.rs`). An item is changed here only by marking it read or
//! starred. This app never fetches a feed, nor reads one's XML.

use db::Store;
use protocol::db::{Direction, Doc, MAX_QUERY_LIMIT, OrderBy, Query};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::core::{Core, ORIGIN};

pub const FEED: &str = "Feed";
pub const FEED_ITEM: &str = "FeedItem";

/// An item's fields that a list shows. Its article stays here until it's opened.
const ITEM_FIELDS: [&str; 8] = ["feed", "title", "link", "author", "date", "summary", "read", "starred"];
/// How much of an item's summary the window gets, in characters: its lists show a line.
const SUMMARY: usize = 240;
/// The longest address `Feed`'s schema takes.
const MOST_URL: usize = 2048;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Feeds {
    pub feeds: Vec<Doc>,
    /// The newest first, without their articles.
    pub items: Vec<Doc>,
}

/// What to change of items. What's None stays as it is.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Marks {
    pub read: Option<bool>,
    pub starred: Option<bool>,
}

fn every(store: &Store, q: Query) -> Result<Vec<Doc>, String> {
    let mut all = Vec::new();
    loop {
        let offset = Some(all.len() as u32);
        let page = store.query(&Query { limit: Some(MAX_QUERY_LIMIT), offset, ..q.clone() });
        let page = page.map_err(|e| e.to_string())?;
        let n = page.len();
        all.extend(page);
        if n < MAX_QUERY_LIMIT as usize {
            return Ok(all);
        }
    }
}

impl Core {
    /// Every feed, and every item of theirs.
    pub fn feeds(&self) -> Result<Feeds, String> {
        // On a connection of its own: there may be thousands, and typing shouldn't wait.
        let store = Store::open_reader(&self.database()).map_err(|e| e.to_string())?;
        let feeds = every(&store, Query::all(FEED))?;
        let mut items = every(
            &store,
            Query {
                order_by: vec![OrderBy("date".into(), Direction::Desc)],
                fields: ITEM_FIELDS.iter().map(ToString::to_string).collect(),
                ..Query::all(FEED_ITEM)
            },
        )?;
        for item in &mut items {
            if let Some(Value::String(s)) = item.data.get_mut("summary")
                && let Some((end, _)) = s.char_indices().nth(SUMMARY)
            {
                s.truncate(end);
            }
        }
        Ok(Feeds { feeds, items })
    }

    /// An item's article, a simple HTML tree (simplehtml's `Doc`), if it has one.
    pub fn article(&self, id: &str) -> Result<Option<Value>, String> {
        let mut doc = match self.store.lock().expect("store lock").get(id) {
            Ok(doc) if doc.doc_type == FEED_ITEM => doc,
            Ok(_) | Err(db::Error::NotFound(_)) => return Err("That article isn't here any more.".into()),
            Err(e) => return Err(e.to_string()),
        };
        Ok(doc.data.remove("htmlTree"))
    }

    /// Subscribe to the feed at `url`: the device fetches it once it has synced.
    pub fn subscribe(&self, url: &str) -> Result<Doc, String> {
        let web = ["https://", "http://"].iter().any(|s| {
            url.get(..s.len()).is_some_and(|start| start.eq_ignore_ascii_case(s)) && url.len() > s.len()
        });
        if !web || url.len() > MOST_URL || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("That isn't a web address.".into());
        }
        let data = Map::from_iter([("url".to_owned(), Value::from(url))]);
        self.store.lock().expect("store lock").create(FEED, &data, ORIGIN).map_err(|e| e.to_string())
    }

    /// Unsubscribe from feed `id`. The device then deletes its items, everywhere.
    pub fn unsubscribe(&self, id: &str) -> Result<(), String> {
        let mut store = self.store.lock().expect("store lock");
        match store.get(id) {
            Ok(doc) if doc.doc_type == FEED => {
                store.delete(id, ORIGIN).map(|_| ()).map_err(|e| e.to_string())
            }
            Ok(doc) => Err(format!("a {} isn't a feed", doc.doc_type)),
            // Deleted on another device meanwhile.
            Err(db::Error::NotFound(_)) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Mark items read or not, or starred or not. Those that are gone are passed over: the
    /// device drops old ones.
    pub fn mark_items(&self, ids: &[String], marks: Marks) -> Result<(), String> {
        let wanted: Map<String, Value> = [("read", marks.read), ("starred", marks.starred)]
            .into_iter()
            .filter_map(|(field, on)| Some((field.to_owned(), Value::from(on?))))
            .collect();
        for id in ids {
            // Let go of between items: there may be thousands.
            let mut store = self.store.lock().expect("store lock");
            let doc = match store.get(id) {
                Ok(doc) => doc,
                Err(db::Error::NotFound(_)) => continue,
                Err(e) => return Err(e.to_string()),
            };
            if doc.doc_type != FEED_ITEM {
                return Err(format!("a {} can't be marked read", doc.doc_type));
            }
            let is = |field: &str| doc.data.get(field).and_then(Value::as_bool).unwrap_or(false);
            if wanted.iter().any(|(field, on)| Some(is(field)) != on.as_bool()) {
                store.update(id, &wanted, ORIGIN).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}
