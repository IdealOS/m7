//! What sociald asks of db: the pictures of a post, as the app that posts
//! them; a place for a timeline's pictures; and the documents apps keep
//! scheduled posts in.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Read;

use bus_client::service::{error, put_blob, share_blob};
use bus_client::{CallError, Client};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::db;
use protocol::social::code;
use serde_json::{Value, json};

/// db, or maps in tests.
pub enum Db {
    Bus(Client),
    Memory(Memory),
}

#[derive(Default)]
pub struct Memory {
    pub blobs: BTreeMap<String, Vec<u8>>,
    pub docs: RefCell<BTreeMap<String, Value>>,
}

fn lost(e: CallError) -> BusError {
    match e {
        CallError::Bus(e) => e,
        CallError::Disconnected => error(bus_code::SERVICE_GONE, "sociald lost the bus"),
    }
}

/// `params`, asked as `app` if an app asked.
fn as_app(mut params: Value, app: Option<&str>) -> Value {
    if let Some(app) = app {
        params["as"] = json!(app);
    }
    params
}

impl Db {
    /// Document `id`'s data, if it's there for `app` to read.
    pub async fn doc(&self, id: &str, app: Option<&str>) -> Result<Option<Value>, BusError> {
        let bus = match self {
            Db::Memory(m) => return Ok(m.docs.borrow().get(id).cloned()),
            Db::Bus(bus) => bus,
        };
        match bus.request(db::SERVICE, db::method::GET, as_app(json!({"id": id}), app)).await.map_err(lost) {
            Ok(mut doc) => Ok(Some(doc["data"].take())),
            Err(e) if e.code == crate::NOT_FOUND => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Merge `patch` into document `id` as `app`, which has to be allowed to change it.
    pub async fn patch(&self, id: &str, patch: Value, app: Option<&str>) -> Result<(), BusError> {
        let bus = match self {
            Db::Memory(m) => {
                let mut docs = m.docs.borrow_mut();
                let doc = docs.get_mut(id).ok_or_else(|| error(crate::NOT_FOUND, "no such document"))?;
                for (k, v) in patch.as_object().into_iter().flatten() {
                    match v {
                        Value::Null => drop(doc.as_object_mut().expect("an object").remove(k)),
                        v => doc[k] = v.clone(),
                    }
                }
                return Ok(());
            }
            Db::Bus(bus) => bus,
        };
        let params = as_app(json!({"id": id, "patch": patch}), app);
        bus.request(db::SERVICE, db::method::UPDATE, params).await.map(|_| ()).map_err(lost)
    }

    /// Keep `bytes` for `app` to read for a while: their hash.
    pub async fn keep_blob(&self, bytes: Vec<u8>, app: Option<&str>) -> Result<String, String> {
        let bus = match self {
            Db::Memory(_) => return Ok(format!("{} bytes", bytes.len())),
            Db::Bus(bus) => bus,
        };
        let hash = put_blob(bus, bytes).await?;
        if let Some(app) = app {
            share_blob(bus, &hash, app, crate::thumbs::KEEP_MS).await?;
        }
        Ok(hash)
    }

    /// Up to `max` + 1 bytes of blob `hash`, read as `app` if an app asked.
    pub async fn read_blob(&self, hash: &str, app: Option<&str>, max: usize) -> Result<Vec<u8>, BusError> {
        let bus = match self {
            Db::Memory(m) => {
                return m.blobs.get(hash).cloned().ok_or_else(|| error(crate::NOT_FOUND, "no such picture"));
            }
            Db::Bus(bus) => bus,
        };
        let params = as_app(json!({"hash": hash}), app);
        let mut reply = bus
            .request_with(db::SERVICE, db::method::GET_BLOB, params, Vec::new(), None)
            .await
            .map_err(lost)?;
        let unreadable = |why: String| error(code::UNAVAILABLE, format!("couldn't read a picture: {why}"));
        let fd = reply.fds.pop().ok_or_else(|| unreadable("db sent no file".into()))?;
        tokio::task::spawn_blocking(move || {
            let mut bytes = Vec::new();
            std::fs::File::from(fd).take(max as u64 + 1).read_to_end(&mut bytes).map(|_| bytes)
        })
        .await
        .map_err(|e| unreadable(e.to_string()))?
        .map_err(|e| unreadable(e.to_string()))
    }
}
