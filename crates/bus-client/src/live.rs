//! Following the database's live queries from a service.
//!
//! [`follow`] keeps a `watch` going for as long as the service runs: it asks
//! again when the database isn't there (yet, or any more), keeps the result's
//! documents by id as the parts arrive, and hands the whole result to a callback
//! after each one. [`setting`] reads one setting out of such a result.
//!
//! Each service that follows settings used to carry its own copy of this loop.

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::time::Duration;

use protocol::db::{self, Doc, WatchEvent};
use serde_json::Value;

use crate::Client;

/// A live query's result: its documents, by id.
pub type Docs = HashMap<String, Doc>;

/// How long to wait before asking the database again.
const RETRY: Duration = Duration::from_secs(3);

/// Follow the live query `query` until `changed` says to stop
/// ([`ControlFlow::Break`]). `changed` gets the whole result after every part:
/// first what matches now, then again after each change. If the database isn't
/// there, or the query ends, it's asked again a little later, and the result
/// starts over from what matches then.
pub async fn follow(bus: &Client, query: Value, mut changed: impl FnMut(&Docs) -> ControlFlow<()>) {
    loop {
        if let Ok(mut stream) = bus.request_stream(db::SERVICE, db::method::WATCH, query.clone()).await {
            let mut docs = Docs::new();
            while let Some(Ok(part)) = stream.next().await {
                // A part this build can't read changes nothing.
                let Ok(event) = serde_json::from_value::<WatchEvent>(part) else { continue };
                apply(&mut docs, event);
                if changed(&docs).is_break() {
                    return;
                }
            }
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Bring `docs` up to date with one part of a live query's answer.
pub fn apply(docs: &mut Docs, event: WatchEvent) {
    match event {
        WatchEvent::Initial { docs: all, .. } => *docs = all.into_iter().map(|d| (d.id.clone(), d)).collect(),
        WatchEvent::Diff { added, changed, removed, .. } => {
            for id in removed {
                docs.remove(&id);
            }
            for d in added.into_iter().chain(changed) {
                docs.insert(d.id.clone(), d);
            }
        }
    }
}

/// The value of setting `key` among the `Setting` documents `docs`, if it's set.
/// There should be one document for a key; of several, the one changed last
/// decides.
pub fn setting<'a>(docs: &'a Docs, key: &str) -> Option<&'a Value> {
    docs.values()
        .filter(|d| d.data.get("key").and_then(Value::as_str) == Some(key))
        .max_by_key(|d| d.updated)
        .and_then(|d| d.data.get("value"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc(id: &str, key: &str, value: Value, updated: i64) -> Doc {
        serde_json::from_value(json!({
            "id": id, "type": "Setting", "created": 0, "updated": updated,
            "data": {"key": key, "value": value},
        }))
        .unwrap()
    }

    #[test]
    fn parts_add_change_and_remove_documents() {
        let mut docs = Docs::new();
        let first =
            vec![doc("a", "audio.output", json!("hdmi"), 1), doc("b", "audio.leveling", json!("off"), 1)];
        apply(&mut docs, WatchEvent::Initial { docs: first, as_of: None, more: false });
        assert_eq!(setting(&docs, "audio.output"), Some(&json!("hdmi")));
        let diff = WatchEvent::Diff {
            as_of: None,
            added: vec![doc("c", "audio.auto_switch", json!(false), 2)],
            changed: vec![doc("a", "audio.output", json!("usb"), 2)],
            removed: vec!["b".into()],
            order: None,
            more: false,
        };
        apply(&mut docs, diff);
        assert_eq!(setting(&docs, "audio.output"), Some(&json!("usb")));
        assert_eq!(setting(&docs, "audio.auto_switch"), Some(&json!(false)));
        assert_eq!(setting(&docs, "audio.leveling"), None, "removed");
        // A new first part starts over.
        apply(&mut docs, WatchEvent::Initial { docs: Vec::new(), as_of: None, more: false });
        assert!(docs.is_empty());
    }

    #[test]
    fn of_two_documents_for_a_key_the_one_changed_last_decides() {
        let mut docs = Docs::new();
        let both = vec![
            doc("old", "k", json!(1), 10),
            doc("new", "k", json!(2), 20),
            doc("other", "kk", json!(3), 30),
        ];
        apply(&mut docs, WatchEvent::Initial { docs: both, as_of: None, more: false });
        assert_eq!(setting(&docs, "k"), Some(&json!(2)));
        assert_eq!(setting(&docs, "missing"), None);
    }
}
