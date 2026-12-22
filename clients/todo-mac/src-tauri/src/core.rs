//! The app's state and what its commands do, apart from Tauri so it can be tested
//! against a real backup server.
//!
//! The to-dos live in an IdealOS database ([`db::Store`], SQLite and Loro), the
//! same code the device runs, in the app's data folder. It syncs `Todo`, `Project`
//! and `Area` documents with the vault's other devices through the backup server,
//! with backupd's own round ([`sync_once`]): this app is one more device in the
//! vault. It joins with an invite and the vault's recovery code
//! ([`offsite::join`]); the keys go in the Keychain ([`Secrets`]).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use backup_crypto::sync::SyncKeys;
use backupd::offsite::sync::{Replica, sync_once};
use backupd::offsite::{self, Keys};
use db::{Record, Store};
use protocol::db::{Doc, MAX_QUERY_LIMIT, Query, SYNC_BATCH_BYTES, SyncImported};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The document types this app shows and syncs.
pub const TYPES: [&str; 3] = ["Todo", "Project", "Area"];
/// The change set origin of edits made here.
pub const ORIGIN: &str = "todo-mac";

/// Where the vault's keys are kept: the Keychain, or memory in tests.
pub trait Secrets: Send + Sync {
    fn load(&self) -> Result<Option<String>, String>;
    fn save(&self, value: &str) -> Result<(), String>;
}

/// The login Keychain, as a generic password.
pub struct Keychain;

const KEYCHAIN_SERVICE: &str = "org.idealos.todo";
const KEYCHAIN_ACCOUNT: &str = "vault";
/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

impl Secrets for Keychain {
    fn load(&self) -> Result<Option<String>, String> {
        match security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT) {
            Ok(bytes) => {
                String::from_utf8(bytes).map(Some).map_err(|_| "the Keychain item is damaged".into())
            }
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(format!("the Keychain: {e}")),
        }
    }

    fn save(&self, value: &str) -> Result<(), String> {
        security_framework::passwords::set_generic_password(
            KEYCHAIN_SERVICE,
            KEYCHAIN_ACCOUNT,
            value.as_bytes(),
        )
        .map_err(|e| format!("the Keychain: {e}"))
    }
}

/// Secrets in memory, for tests.
#[derive(Default)]
pub struct MemorySecrets(Mutex<Option<String>>);

impl Secrets for MemorySecrets {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().expect("secrets lock").clone())
    }

    fn save(&self, value: &str) -> Result<(), String> {
        *self.0.lock().expect("secrets lock") = Some(value.to_owned());
        Ok(())
    }
}

/// What the window shows about sync.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Status {
    /// Joined to a vault: syncing every minute.
    pub joined: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub busy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<LastSync>,
    /// Why the last round failed, until one succeeds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What a finished round did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct LastSync {
    /// When it finished (ms).
    pub at: i64,
    pub sent: usize,
    pub received: usize,
    pub changed: usize,
    pub skipped: usize,
}

/// Kept beside the database: how far through the vault's records this app is.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Cursor {
    cursor: u64,
}

pub struct Core {
    store: Mutex<Store>,
    dir: PathBuf,
    secrets: Box<dyn Secrets>,
    keys: Mutex<Option<Keys>>,
    status: Mutex<Status>,
    /// Held during a round.
    syncing: Mutex<()>,
    /// Tests only: a server on a local port.
    allow_http: bool,
}

impl Core {
    /// Open (or make) the database in `dir`, and the keys in `secrets` if joined.
    pub fn open(dir: &Path, secrets: Box<dyn Secrets>, allow_http: bool) -> Result<Core, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut store = Store::open(&dir.join("todo.db")).map_err(|e| e.to_string())?;
        let have = store.sync_types().map_err(|e| e.to_string())?;
        if TYPES.iter().any(|t| !have.iter().any(|h| h == t)) {
            store.set_sync_types(&TYPES).map_err(|e| e.to_string())?;
        }
        let keys = match secrets.load()? {
            Some(s) => Some(
                serde_json::from_str::<Value>(&s)
                    .ok()
                    .and_then(|v| Keys::from_secret(&v))
                    .ok_or("the vault's keys in the Keychain are damaged")?,
            ),
            None => None,
        };
        let status = Status {
            joined: keys.is_some(),
            server: keys.as_ref().map(|k| k.server.clone()),
            ..Status::default()
        };
        Ok(Core {
            store: Mutex::new(store),
            dir: dir.to_owned(),
            secrets,
            keys: Mutex::new(keys),
            status: Mutex::new(status),
            syncing: Mutex::new(()),
            allow_http,
        })
    }

    pub fn status(&self) -> Status {
        self.status.lock().expect("status lock").clone()
    }

    /// Join the vault another device set up: an invite to it, from its server's
    /// owner, and the recovery code that device showed.
    pub fn join(
        &self,
        server: &str,
        invite: &str,
        recovery_code: &str,
        name: &str,
    ) -> Result<Status, String> {
        if self.keys.lock().expect("keys lock").is_some() {
            return Err("this device has joined a vault already".into());
        }
        let keys =
            offsite::join(server, invite, recovery_code, name, self.allow_http).map_err(|e| e.to_string())?;
        self.secrets.save(&keys.to_secret().to_string())?;
        let server = keys.server.clone();
        *self.keys.lock().expect("keys lock") = Some(keys);
        let mut status = self.status.lock().expect("status lock");
        (status.joined, status.server, status.error) = (true, Some(server), None);
        Ok(status.clone())
    }

    /// Every to-do, project and area.
    pub fn docs(&self) -> Result<Vec<Doc>, String> {
        let store = self.store.lock().expect("store lock");
        let mut all = Vec::new();
        for t in TYPES {
            let mut offset = 0u32;
            loop {
                let q = Query { limit: Some(MAX_QUERY_LIMIT), offset: Some(offset), ..Query::all(t) };
                let page = store.query(&q).map_err(|e| e.to_string())?;
                let n = page.len() as u32;
                all.extend(page);
                if n < MAX_QUERY_LIMIT {
                    break;
                }
                offset += n;
            }
        }
        Ok(all)
    }

    pub fn create(&self, doc_type: &str, data: &Map<String, Value>) -> Result<Doc, String> {
        if !TYPES.contains(&doc_type) {
            return Err(format!("this app doesn't make {doc_type} documents"));
        }
        self.store.lock().expect("store lock").create(doc_type, data, ORIGIN).map_err(|e| e.to_string())
    }

    pub fn update(&self, id: &str, patch: &Map<String, Value>) -> Result<Doc, String> {
        let mut store = self.store.lock().expect("store lock");
        let doc = store.get(id).map_err(|e| e.to_string())?;
        if !TYPES.contains(&doc.doc_type.as_str()) {
            return Err(format!("this app doesn't change {} documents", doc.doc_type));
        }
        store.update(id, patch, ORIGIN).map_err(|e| e.to_string())
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let mut store = self.store.lock().expect("store lock");
        let doc = store.get(id).map_err(|e| e.to_string())?;
        if !TYPES.contains(&doc.doc_type.as_str()) {
            return Err(format!("this app doesn't delete {} documents", doc.doc_type));
        }
        store.delete(id, ORIGIN).map(|_| ()).map_err(|e| e.to_string())
    }

    /// One round: send what changed here, take in what the vault's other devices
    /// sent. Not joined: nothing. A round already running: an error.
    pub fn sync(&self) -> Result<LastSync, String> {
        let Ok(_held) = self.syncing.try_lock() else { return Err("sync is running already".into()) };
        let (client, keys) = {
            let keys = self.keys.lock().expect("keys lock");
            let Some(k) = keys.as_ref() else { return Err("join a vault first".into()) };
            (k.client(0), SyncKeys::new(&k.vault))
        };
        self.status.lock().expect("status lock").busy = true;
        let path = self.dir.join("sync.json");
        let cursor = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Cursor>(&b).ok())
            .unwrap_or_default()
            .cursor;
        let result = sync_once(&client, &keys, &mut Locked(&self.store), cursor)
            .map_err(|e| e.to_string())
            .and_then(|done| {
                let bytes = serde_json::to_vec(&Cursor { cursor: done.cursor }).expect("serializes");
                std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
                Ok(LastSync {
                    at: now_ms(),
                    sent: done.sent,
                    received: done.received,
                    changed: done.changed,
                    skipped: done.skipped,
                })
            });
        let mut status = self.status.lock().expect("status lock");
        status.busy = false;
        match &result {
            Ok(last) => (status.last, status.error) = (Some(*last), None),
            Err(e) => status.error = Some(e.clone()),
        }
        result
    }
}

/// The store, locked for each step of a round rather than the whole of it, so the
/// window can read and write while the network is slow.
struct Locked<'a>(&'a Mutex<Store>);

impl Replica for Locked<'_> {
    type Batch = db::Outgoing;

    fn outgoing(&mut self, limit: u32) -> offsite::Result<(Vec<Record>, db::Outgoing)> {
        let out = self
            .0
            .lock()
            .expect("store lock")
            .sync_outgoing_within(limit, SYNC_BATCH_BYTES)
            .map_err(|e| offsite::Error::Local(e.to_string()))?;
        Ok((out.records.clone(), out))
    }

    fn sent(&mut self, batch: db::Outgoing) -> offsite::Result<()> {
        Replica::sent(&mut *self.0.lock().expect("store lock"), batch)
    }

    fn import(&mut self, records: Vec<Record>, origin: &str) -> offsite::Result<SyncImported> {
        Replica::import(&mut *self.0.lock().expect("store lock"), records, origin)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
