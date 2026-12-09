//! The documents jellyfind keeps, behind a small trait: db over the bus when it
//! runs, an in-memory store in tests.

use bus_client::Client;
use bus_client::service::to_value;
use protocol::db::{
    self, CacheBlobParams, CreateParams, Doc, DocsResult, IdParams, MissingBlobsParams, MissingBlobsResult,
    Query, UpdateParams,
};
use serde_json::{Map, Value};

pub type Result<T> = std::result::Result<T, String>;

/// Reading and writing documents.
#[allow(async_fn_in_trait)]
pub trait Docs {
    async fn query(&self, q: Query) -> Result<Vec<Doc>>;
    async fn create(&self, doc_type: &str, data: Map<String, Value>) -> Result<Doc>;
    /// Apply a JSON merge patch.
    async fn update(&self, id: &str, patch: Map<String, Value>) -> Result<Doc>;
    async fn delete(&self, id: &str) -> Result<()>;
    /// Store `bytes` as a blob; its hash.
    async fn put_blob(&self, bytes: Vec<u8>) -> Result<String>;
    /// Keep blob `hash` as a cached copy for document `doc` until `expires`.
    async fn cache_blob(&self, hash: &str, doc: &str, expires: i64) -> Result<()>;
    /// Which of `hashes` aren't stored any more.
    async fn missing_blobs(&self, hashes: Vec<String>) -> Result<Vec<String>>;
}

/// db, over the bus, as jellyfind.
#[derive(Clone)]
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

    async fn put_blob(&self, bytes: Vec<u8>) -> Result<String> {
        bus_client::service::put_blob(&self.bus, bytes).await
    }

    async fn cache_blob(&self, hash: &str, doc: &str, expires: i64) -> Result<()> {
        let p = CacheBlobParams { hash: hash.into(), doc: doc.into(), expires };
        self.ask::<Value>(db::method::CACHE_BLOB, to_value(p)).await.map(|_| ())
    }

    async fn missing_blobs(&self, hashes: Vec<String>) -> Result<Vec<String>> {
        let r: MissingBlobsResult =
            self.ask(db::method::MISSING_BLOBS, to_value(MissingBlobsParams { hashes })).await?;
        Ok(r.missing)
    }
}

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
        self.0.borrow_mut().create(t, &data, "service:jellyfin").map_err(|e| e.to_string())
    }
    async fn update(&self, id: &str, patch: Map<String, Value>) -> Result<Doc> {
        self.0.borrow_mut().update(id, &patch, "service:jellyfin").map_err(|e| e.to_string())
    }
    async fn delete(&self, id: &str) -> Result<()> {
        self.0.borrow_mut().delete(id, "service:jellyfin").map(|_| ()).map_err(|e| e.to_string())
    }
    async fn put_blob(&self, bytes: Vec<u8>) -> Result<String> {
        let hash = ::db::sha256::hex(&bytes);
        self.0.borrow_mut().add_blob(&hash, bytes.len() as u64).map_err(|e| e.to_string())?;
        Ok(hash)
    }
    async fn cache_blob(&self, hash: &str, doc: &str, expires: i64) -> Result<()> {
        self.0.borrow_mut().cache_blob(hash, doc, expires).map_err(|e| e.to_string())
    }
    async fn missing_blobs(&self, hashes: Vec<String>) -> Result<Vec<String>> {
        self.0.borrow().missing_blobs(&hashes).map_err(|e| e.to_string())
    }
}
