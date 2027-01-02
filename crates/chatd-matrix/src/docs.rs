//! The documents the service keeps, behind a small trait: db over the bus when
//! it runs, an in-memory store in tests (the same shape as maild's).

use bus_client::Client;
use bus_client::service::to_value;
use protocol::db::{self, CreateParams, Doc, DocsResult, EraseParams, Query, UpdateParams};
use serde_json::{Map, Value};

pub type Result<T> = std::result::Result<T, String>;

/// Reading and writing documents.
#[allow(async_fn_in_trait)]
pub trait Docs {
    async fn query(&self, q: Query) -> Result<Vec<Doc>>;
    async fn create(&self, doc_type: &str, data: Map<String, Value>) -> Result<Doc>;
    /// Remove documents for good, with their history.
    async fn erase(&self, ids: Vec<String>) -> Result<()>;
    /// Apply a JSON merge patch.
    async fn update(&self, id: &str, patch: Map<String, Value>) -> Result<Doc>;
}

/// db, over the bus, as the service (with its own rights).
pub struct BusDocs {
    pub bus: Client,
}

impl BusDocs {
    async fn ask<T: serde::de::DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        let v = self.bus.request(db::SERVICE, method, params).await.map_err(|e| format!("db: {e}"))?;
        serde_json::from_value(v).map_err(|e| format!("db answered {method} oddly: {e}"))
    }
}

impl Docs for BusDocs {
    async fn query(&self, q: Query) -> Result<Vec<Doc>> {
        Ok(self.ask::<DocsResult>(db::method::QUERY, to_value(q)).await?.docs)
    }

    async fn create(&self, doc_type: &str, data: Map<String, Value>) -> Result<Doc> {
        let p = CreateParams { doc_type: doc_type.into(), data, change_set: None };
        self.ask(db::method::CREATE, to_value(p)).await
    }

    async fn update(&self, id: &str, patch: Map<String, Value>) -> Result<Doc> {
        self.ask(db::method::UPDATE, to_value(UpdateParams { id: id.into(), patch, change_set: None })).await
    }

    async fn erase(&self, ids: Vec<String>) -> Result<()> {
        for ids in ids.chunks(ERASE_AT_ONCE) {
            let p = EraseParams { ids: ids.to_vec(), dry_run: false, everywhere: false };
            self.ask::<Value>(db::method::ERASE, to_value(p)).await?;
        }
        Ok(())
    }
}

/// The most documents erased at once: what other apps write waits for no more than these.
const ERASE_AT_ONCE: usize = 100;

/// The database in memory (tests).
#[cfg(test)]
pub struct StoreDocs(pub std::cell::RefCell<::db::Store>);

#[cfg(test)]
impl Default for StoreDocs {
    fn default() -> StoreDocs {
        StoreDocs::new()
    }
}

#[cfg(test)]
impl StoreDocs {
    pub fn new() -> StoreDocs {
        StoreDocs(std::cell::RefCell::new(::db::Store::open_in_memory().expect("an in-memory store")))
    }
}

#[cfg(test)]
impl Docs for StoreDocs {
    async fn query(&self, q: Query) -> Result<Vec<Doc>> {
        self.0.borrow().query(&q).map_err(|e| e.to_string())
    }
    async fn create(&self, t: &str, data: Map<String, Value>) -> Result<Doc> {
        self.0.borrow_mut().create(t, &data, "service:chat-matrix").map_err(|e| e.to_string())
    }
    async fn erase(&self, ids: Vec<String>) -> Result<()> {
        for id in ids {
            self.0.borrow_mut().delete(&id, "service:chat-matrix").map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    async fn update(&self, id: &str, patch: Map<String, Value>) -> Result<Doc> {
        self.0.borrow_mut().update(id, &patch, "service:chat-matrix").map_err(|e| e.to_string())
    }
}

/// A query from JSON in db's own shape.
pub fn query(v: Value) -> Query {
    serde_json::from_value(v).expect("a well-formed query")
}

/// A merge patch from a JSON object.
pub fn patch(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => panic!("a patch is an object"),
    }
}

/// The fields of `patch` that would change `data`: empty if none would, so
/// nothing need be written.
pub fn changes(data: &Map<String, Value>, patch: Map<String, Value>) -> Map<String, Value> {
    patch.into_iter().filter(|(k, v)| data.get(k).unwrap_or(&Value::Null) != v).collect()
}

/// The document id a link field holds.
pub fn link_of(v: Option<&Value>) -> Option<&str> {
    v?.get("$link")?.as_str()
}

/// A link to document `id`.
pub fn link(id: &str) -> Value {
    serde_json::json!({ "$link": id })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_what_would_change_is_written() {
        let data = patch(json!({"a": 1, "b": "x"}));
        assert!(changes(&data, patch(json!({"a": 1, "c": null}))).is_empty());
        assert_eq!(
            Value::from(changes(&data, patch(json!({"a": 2, "b": null})))),
            json!({"a": 2, "b": null})
        );
    }
}
