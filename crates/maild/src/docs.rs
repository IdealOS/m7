//! The documents maild keeps, behind a small trait: db over the bus when it
//! runs, an in-memory store in tests.

use bus_client::Client;
use bus_client::service::to_value;
use protocol::db::{
    self, CreateParams, Doc, DocsResult, IdParams, Query, TypeUsage, UpdateParams, UsageResult,
};
use serde_json::{Map, Value};

pub type Result<T> = std::result::Result<T, String>;

/// What [`Docs::get_blob`] says of a blob bigger than it was asked to read.
pub const TOO_BIG: &str = "too big";

/// Reading and writing documents.
#[allow(async_fn_in_trait)]
pub trait Docs {
    async fn query(&self, q: Query) -> Result<Vec<Doc>>;
    async fn create(&self, doc_type: &str, data: Map<String, Value>) -> Result<Doc>;
    /// Apply a JSON merge patch.
    async fn update(&self, id: &str, patch: Map<String, Value>) -> Result<Doc>;
    async fn delete(&self, id: &str) -> Result<()>;
    /// How many documents of `doc_type` there are, and their bytes.
    async fn usage(&self, doc_type: &str) -> Result<TypeUsage>;
    /// Store `bytes` as a blob; its hash.
    async fn put_blob(&self, bytes: Vec<u8>) -> Result<String>;
    /// Keep blob `hash` as a cached copy for document `doc` until `expires`.
    async fn cache_blob(&self, hash: &str, doc: &str, expires: i64) -> Result<()>;
    /// Blob `hash`'s bytes, if it's no bigger than `max`.
    async fn get_blob(&self, hash: &str, max: usize) -> Result<Vec<u8>>;
}

/// db, over the bus, as maild (with its own rights).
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

    async fn delete(&self, id: &str) -> Result<()> {
        self.ask::<Value>(db::method::DELETE, to_value(IdParams { id: id.into() })).await.map(|_| ())
    }

    async fn usage(&self, doc_type: &str) -> Result<TypeUsage> {
        let r: UsageResult = self.ask(db::method::USAGE, serde_json::json!({"type": doc_type})).await?;
        Ok(r.types.get(doc_type).copied().unwrap_or_default())
    }

    async fn put_blob(&self, bytes: Vec<u8>) -> Result<String> {
        bus_client::service::put_blob(&self.bus, bytes).await
    }

    async fn cache_blob(&self, hash: &str, doc: &str, expires: i64) -> Result<()> {
        let p = db::CacheBlobParams { hash: hash.into(), doc: doc.into(), expires };
        self.ask::<Value>(db::method::CACHE_BLOB, to_value(p)).await.map(|_| ())
    }

    async fn get_blob(&self, hash: &str, max: usize) -> Result<Vec<u8>> {
        let params = serde_json::json!({"hash": hash});
        let mut reply = self
            .bus
            .request_with(db::SERVICE, db::method::GET_BLOB, params, Vec::new(), None)
            .await
            .map_err(|e| format!("db: {e}"))?;
        let fd = reply.fds.pop().ok_or("db sent no blob")?;
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::from(fd)
                .take(max as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("reading a blob: {e}"))?;
            if bytes.len() > max { Err(TOO_BIG.to_owned()) } else { Ok(bytes) }
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

/// The database in memory, as maild's documents (tests).
#[cfg(test)]
/// The store, and each blob's bytes.
pub struct StoreDocs(
    pub std::cell::RefCell<::db::Store>,
    pub std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>>,
);

#[cfg(test)]
impl Default for StoreDocs {
    fn default() -> StoreDocs {
        StoreDocs::new()
    }
}

#[cfg(test)]
impl StoreDocs {
    pub fn new() -> StoreDocs {
        StoreDocs(
            std::cell::RefCell::new(::db::Store::open_in_memory().expect("an in-memory store")),
            Default::default(),
        )
    }
}

#[cfg(test)]
impl Docs for StoreDocs {
    async fn query(&self, q: Query) -> Result<Vec<Doc>> {
        self.0.borrow().query(&q).map_err(|e| e.to_string())
    }
    async fn create(&self, t: &str, data: Map<String, Value>) -> Result<Doc> {
        self.0.borrow_mut().create(t, &data, "service:mail").map_err(|e| e.to_string())
    }
    async fn update(&self, id: &str, patch: Map<String, Value>) -> Result<Doc> {
        self.0.borrow_mut().update(id, &patch, "service:mail").map_err(|e| e.to_string())
    }
    async fn delete(&self, id: &str) -> Result<()> {
        self.0.borrow_mut().delete(id, "service:mail").map(|_| ()).map_err(|e| e.to_string())
    }
    async fn usage(&self, t: &str) -> Result<TypeUsage> {
        let all = self.0.borrow().usage(Some(t)).map_err(|e| e.to_string())?;
        Ok(all.get(t).copied().unwrap_or_default())
    }
    async fn put_blob(&self, bytes: Vec<u8>) -> Result<String> {
        let hash = ::db::sha256::hex(&bytes);
        self.0.borrow_mut().add_blob(&hash, bytes.len() as u64).map_err(|e| e.to_string())?;
        self.1.borrow_mut().insert(hash.clone(), bytes);
        Ok(hash)
    }
    async fn cache_blob(&self, hash: &str, doc: &str, expires: i64) -> Result<()> {
        self.0.borrow_mut().cache_blob(hash, doc, expires).map_err(|e| e.to_string())
    }
    async fn get_blob(&self, hash: &str, max: usize) -> Result<Vec<u8>> {
        match self.1.borrow().get(hash) {
            Some(b) if b.len() > max => Err(TOO_BIG.to_owned()),
            Some(b) => Ok(b.clone()),
            None => Err(format!("db: not_found: no blob {hash}")),
        }
    }
}

/// A merge patch that turns `old` into `new`: `new`'s fields, and null for the
/// ones only `old` has. Empty if they're the same, so nothing need be written.
pub fn replacing(old: &Map<String, Value>, new: &Map<String, Value>) -> Map<String, Value> {
    let mut patch = Map::new();
    for (k, v) in new {
        if old.get(k) != Some(v) {
            patch.insert(k.clone(), v.clone());
        }
    }
    for k in old.keys() {
        if !new.contains_key(k) {
            patch.insert(k.clone(), Value::Null);
        }
    }
    patch
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_replacing_patch_holds_only_what_changed() {
        let m = |v: Value| v.as_object().unwrap().clone();
        let old = m(json!({"a": 1, "b": [1, 2], "c": "x"}));
        assert_eq!(
            Value::from(replacing(&old, &m(json!({"a": 1, "b": [1, 2, 3]})))),
            json!({"b": [1, 2, 3], "c": null})
        );
        assert!(replacing(&old, &old).is_empty());
    }
}
