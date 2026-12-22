//! The desktop background's pictures, kept from the daily clean-up.
//!
//! A `Setting` names a photo or the globe's maps as `{"$blob": hash}`, which is what
//! stops [`db::compact_history`] deleting them. Settings written before that hold the
//! bare hash, which nothing counts as a use; they're made references here, just
//! before each clean-up.

use db::Store;
use serde_json::{Map, Value, json};

/// The settings that name pictures, and where in their value.
const KEYS: [&str; 2] = ["desktop.background", "desktop.globe_maps"];
const FIELDS: [&str; 3] = ["blob", "day", "night"];

/// Make bare hashes in the background's settings references. One whose blob is gone
/// already is left as it is: a reference needs a blob. Returns how many changed.
pub fn refer(store: &mut Store) -> db::Result<usize> {
    let query =
        serde_json::from_value(json!({"type": "Setting", "where": {"key": {"$in": KEYS}}})).expect("a query");
    let mut changed = 0;
    for doc in store.query(&query)? {
        let mut patch = Map::new();
        for field in FIELDS {
            let Some(hash) = doc.data.get("value").and_then(|v| v.get(field)).and_then(Value::as_str) else {
                continue;
            };
            // Readers take either case; references are lowercase.
            let hash = hash.to_ascii_lowercase();
            match store.blob_info(&hash) {
                Ok(_) => {
                    patch.insert(field.into(), json!({"$blob": hash}));
                }
                Err(db::Error::NotFound(_) | db::Error::Invalid(_)) => {}
                Err(e) => return Err(e),
            }
        }
        if !patch.is_empty() {
            changed += patch.len();
            let patch = Map::from_iter([("value".to_owned(), Value::Object(patch))]);
            store.update(&doc.id, &patch, "dbd")?;
        }
    }
    Ok(changed)
}
