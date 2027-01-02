//! The app's state and what its commands do, apart from Tauri so it can be tested
//! against a real backup server.
//!
//! The to-dos and notes live in a Moxon database ([`db::Store`], SQLite and
//! Loro), the same code the device runs, in the app's data folder. It syncs
//! documents of [`TYPES`] with the vault's other devices through the backup server,
//! with backupd's own round ([`sync_once`]): this app is one more device in the
//! vault. It joins with an invite and the vault's recovery code
//! ([`offsite::join`]); the keys go in the Keychain ([`Secrets`]).
//!
//! On a Mac it also has the device's photos, PDFs, music and videos, to look at but
//! not change ([`crate::library`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use backup_crypto::sync::SyncKeys;
use backupd::offsite::state::State;
use backupd::offsite::sync::{FILE_TYPES, Replica, cursor_for, sync_once};
use backupd::offsite::{self, Keys};
use db::{Record, Store};
use protocol::db::{DeletedDoc, DeletedParams, Doc, MAX_QUERY_LIMIT, Query, SYNC_BATCH_BYTES, SyncImported};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::cache::{FileCache, NoFile};
use crate::feeds::{FEED, FEED_ITEM};

/// What the to-do lists are made of.
pub const TODO_TYPES: [&str; 3] = ["Todo", "Project", "Area"];
/// A note.
pub const NOTE: &str = "TextDocument";
/// A file on its way to the device ([`crate::send`]).
pub const SENT_FILE: &str = "SentFile";
/// A note's fields that [`Core::splice`] edits: collaborative text in its schema.
pub const NOTE_TEXTS: [&str; 2] = ["title", "body"];
/// A note's fields that [`Core::update`] sets.
pub const NOTE_FIELDS: [&str; 4] = ["tags", "format", "archived", "project"];
/// The document types this app shows and syncs.
pub const TYPES: &[&str] = &[
    "Todo", "Project", "Area", NOTE, "Document", "Image", "Album", "Video", "Sound", "Track", "Playlist",
    SENT_FILE, FEED, FEED_ITEM,
];
/// The change set origin of edits made here.
pub const ORIGIN: &str = "todo-mac";

/// Where secrets are kept, each under a name: the Keychain, or memory in tests.
pub trait Secrets: Send + Sync {
    fn load(&self, name: &str) -> Result<Option<String>, String>;
    fn save(&self, name: &str, value: &str) -> Result<(), String>;
    /// Forget it, if there is one.
    fn delete(&self, name: &str) -> Result<(), String>;
}

/// The vault's keys.
pub const VAULT_SECRET: &str = "vault";

/// The login Keychain, as generic passwords whose account is the secret's name.
pub struct Keychain;

const KEYCHAIN_SERVICE: &str = "org.idealos.todo";
/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

impl Secrets for Keychain {
    fn load(&self, name: &str) -> Result<Option<String>, String> {
        match security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, name) {
            Ok(bytes) => {
                String::from_utf8(bytes).map(Some).map_err(|_| "the Keychain item is damaged".into())
            }
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(format!("the Keychain: {e}")),
        }
    }

    fn save(&self, name: &str, value: &str) -> Result<(), String> {
        security_framework::passwords::set_generic_password(KEYCHAIN_SERVICE, name, value.as_bytes())
            .map_err(|e| format!("the Keychain: {e}"))
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        match security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, name) {
            Err(e) if e.code() != NOT_FOUND => Err(format!("the Keychain: {e}")),
            _ => Ok(()),
        }
    }
}

/// Secrets in memory, for tests and for trying the app on a throwaway database.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl Secrets for MemorySecrets {
    fn load(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().expect("secrets lock").get(name).cloned())
    }

    fn save(&self, name: &str, value: &str) -> Result<(), String> {
        self.0.lock().expect("secrets lock").insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.lock().expect("secrets lock").remove(name);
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
    /// Files it learned the whereabouts of.
    pub files: usize,
}

/// Kept beside the database: how far through the vault's records this app is, and
/// the types it was syncing on the way there. It passed over records of any other.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Cursor {
    cursor: u64,
    /// Missing from files written before notes: then it's as if there were none.
    #[serde(default)]
    types: Vec<String>,
}

/// An edit to a note's title or body. Positions count characters (code points).
#[derive(Debug, Clone, Deserialize)]
pub struct Splice {
    pub id: String,
    /// One of [`NOTE_TEXTS`].
    pub field: String,
    /// The text the positions are in, as the database last gave it.
    pub base: String,
    pub at: usize,
    pub delete: usize,
    pub insert: String,
}

/// Whether `doc` is a file the device's Editor opened from a server. It has a
/// note's type, but editing it here would have the device write it to the server.
pub(crate) fn is_server_file(doc: &Doc) -> bool {
    doc.doc_type == NOTE && doc.data.contains_key("remote")
}

/// What became of a [`Splice`].
#[derive(Debug, Clone, Serialize)]
pub struct Spliced {
    /// False if the text was no longer `base`, as when sync had just changed it:
    /// nothing was edited, and the edit's positions must be worked out again.
    pub applied: bool,
    /// The note as it is now.
    pub doc: Doc,
}

/// Whether this app makes, changes and deletes documents of `doc_type`. The library's
/// it only shows.
fn is_ours(doc_type: &str) -> bool {
    TYPES.contains(&doc_type) && (TODO_TYPES.contains(&doc_type) || doc_type == NOTE)
}

pub struct Core {
    pub(crate) store: Mutex<Store>,
    pub(crate) dir: PathBuf,
    /// The library's files that have been downloaded.
    pub(crate) files: FileCache,
    pub(crate) secrets: Box<dyn Secrets>,
    pub(crate) keys: Mutex<Option<Keys>>,
    status: Mutex<Status>,
    /// Held during a round.
    syncing: Mutex<()>,
    /// Held while files are sent to the backup server.
    pub(crate) uploading: Mutex<()>,
    /// Held while a file is added to the outbox, or it's tidied.
    pub(crate) outbox: Mutex<()>,
    /// Why the last upload failed, until one succeeds.
    pub(crate) upload_problem: Mutex<Option<String>>,
    /// Why files that were last added weren't, in words for the window.
    pub(crate) refused: Mutex<Vec<String>>,
    /// Tests only: a server on a local port.
    allow_http: bool,
}

impl Core {
    /// Open (or make) the database in `dir`, and the keys in `secrets` if joined. The
    /// library's files are kept in `cache`, up to about `cache_bytes` of them.
    pub fn open(
        dir: &Path,
        (cache, cache_bytes): (&Path, u64),
        secrets: Box<dyn Secrets>,
        allow_http: bool,
    ) -> Result<Core, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if dir.join(LEAVING).exists() {
            // It was stopped partway through leaving the vault.
            erase(dir, &*secrets)?;
        }
        let store = open_store(dir)?;
        let keys = match secrets.load(VAULT_SECRET)? {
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
        let files = FileCache::open(cache, cache_bytes)?;
        if keys.is_none() {
            // A download that was going on as the app left the vault may have finished.
            files.clear()?;
        }
        Ok(Core {
            store: Mutex::new(store),
            files,
            dir: dir.to_owned(),
            secrets,
            keys: Mutex::new(keys),
            status: Mutex::new(status),
            syncing: Mutex::new(()),
            uploading: Mutex::new(()),
            outbox: Mutex::new(()),
            upload_problem: Mutex::new(None),
            refused: Mutex::default(),
            allow_http,
        })
    }

    pub(crate) fn database(&self) -> PathBuf {
        self.dir.join("todo.db")
    }

    /// Where the vault's files are, as its devices told ([`files`]).
    pub(crate) fn file_record(&self) -> PathBuf {
        self.dir.join("files.db")
    }

    /// Files on their way to the device.
    pub(crate) fn outbox_dir(&self) -> PathBuf {
        self.dir.join("outbox")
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
        self.secrets.save(VAULT_SECRET, &keys.to_secret().to_string())?;
        let server = keys.server.clone();
        *self.keys.lock().expect("keys lock") = Some(keys);
        let mut status = self.status.lock().expect("status lock");
        (status.joined, status.server, status.error) = (true, Some(server), None);
        Ok(status.clone())
    }

    /// Leave the vault, and delete everything here that came from it or was going to it:
    /// the vault's other devices keep theirs. What they don't have yet is sent first, and
    /// the server is told to take this device's key no more, so a backup of this device
    /// can't get back in. If either can't be done, it hasn't left, unless `anyway`.
    pub fn leave(&self, anyway: bool) -> Result<Status, String> {
        // Held throughout: a round would put the vault's documents back.
        let _syncing = self.syncing.lock().expect("syncing lock");
        let client = match self.keys.lock().expect("keys lock").as_ref() {
            Some(k) => k.client(0),
            None => return Err("this device hasn't joined a vault".into()),
        };
        if !anyway {
            if let Err(offsite::Error::Network(e)) = client.check() {
                log::warn!("leaving the vault: {e}");
                return Err(NoFile::Offline.to_string());
            }
            self.round()?;
            let waiting = self.sending()?.files.iter().filter(|f| !f.uploaded && f.error.is_none()).count();
            if waiting > 0 {
                let files = if waiting == 1 { "1 file is".into() } else { format!("{waiting} files are") };
                return Err(format!("{files} still uploading."));
            }
        }
        match client.leave() {
            // Refused: the server's owner had revoked the key already.
            Ok(()) | Err(offsite::Error::Refused(_)) => {}
            Err(e) if anyway => log::warn!("leaving the vault: {e}"),
            Err(e) => return Err(e.to_string()),
        }

        let marker = self.dir.join(LEAVING);
        std::fs::write(&marker, b"").map_err(|e| format!("{}: {e}", marker.display()))?;
        *self.keys.lock().expect("keys lock") = None;
        {
            let _outbox = self.outbox.lock().expect("outbox lock");
            let mut store = self.store.lock().expect("store lock");
            // Closed before its files go: closing deletes its log by name, which would be
            // the new database's.
            *store = Store::open_in_memory().map_err(|e| e.to_string())?;
            erase(&self.dir, &*self.secrets)?;
            *store = open_store(&self.dir)?;
        }
        self.files.clear()?;
        *self.upload_problem.lock().expect("problem lock") = None;
        self.clear_refused();
        let mut status = self.status.lock().expect("status lock");
        *status = Status::default();
        Ok(status.clone())
    }

    /// Every to-do, project and area.
    pub fn docs(&self) -> Result<Vec<Doc>, String> {
        self.all(&TODO_TYPES)
    }

    /// Every note. Files opened from a server aren't notes (see [`is_server_file`]).
    pub fn notes(&self) -> Result<Vec<Doc>, String> {
        let mut notes = self.all(&[NOTE])?;
        notes.retain(|d| !is_server_file(d));
        Ok(notes)
    }

    pub(crate) fn all(&self, types: &[&str]) -> Result<Vec<Doc>, String> {
        let store = self.store.lock().expect("store lock");
        let mut all = Vec::new();
        for &t in types {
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
        if !is_ours(doc_type) {
            return Err(format!("this app doesn't make {doc_type} documents"));
        }
        self.store.lock().expect("store lock").create(doc_type, data, ORIGIN).map_err(|e| e.to_string())
    }

    /// Change a to-do, project or area, or a note's [`NOTE_FIELDS`]. A note's text is
    /// edited with [`Core::splice`] instead, so it merges with edits made elsewhere.
    pub fn update(&self, id: &str, patch: &Map<String, Value>) -> Result<Doc, String> {
        self.update_typed(id, patch, &HashMap::new())
    }

    /// [`Core::update`] with texts that were typed in place of those in `base`, by
    /// field. What sync changed in them meanwhile is kept.
    pub fn update_typed(
        &self,
        id: &str,
        patch: &Map<String, Value>,
        base: &HashMap<String, String>,
    ) -> Result<Doc, String> {
        let mut store = self.store.lock().expect("store lock");
        let doc = store.get(id).map_err(|e| e.to_string())?;
        if doc.doc_type == NOTE && TYPES.contains(&NOTE) {
            if is_server_file(&doc) {
                return Err("this app doesn't change files on a server".into());
            }
            if let Some(field) = patch.keys().find(|k| !NOTE_FIELDS.contains(&k.as_str())) {
                return Err(format!("this app doesn't set a note's {field}"));
            }
        } else if !TODO_TYPES.contains(&doc.doc_type.as_str()) {
            return Err(format!("this app doesn't change {} documents", doc.doc_type));
        }
        let mut patch = patch.clone();
        for (field, base) in base {
            let now = doc.data.get(field).and_then(Value::as_str);
            if let (Some(Value::String(typed)), Some(now)) = (patch.get_mut(field), now)
                && now != base
            {
                *typed = db::merge_texts(base, typed, now).map_err(|e| e.to_string())?;
            }
        }
        store.update(id, &patch, ORIGIN).map_err(|e| e.to_string())
    }

    /// Edit a note's title or body, if it's still the text the edit was made to.
    pub fn splice(&self, edit: &Splice) -> Result<Spliced, String> {
        let Splice { id, field, base, at, delete, insert } = edit;
        if !NOTE_TEXTS.contains(&field.as_str()) {
            return Err(format!("this app doesn't edit a note's {field}"));
        }
        // Held throughout, so sync can't change the text between the check and the edit.
        let mut store = self.store.lock().expect("store lock");
        let doc = store.get(id).map_err(|e| e.to_string())?;
        if doc.doc_type != NOTE || !TYPES.contains(&NOTE) {
            return Err(format!("this app doesn't edit the text of {} documents", doc.doc_type));
        }
        if is_server_file(&doc) {
            return Err("this app doesn't edit files on a server".into());
        }
        if doc.data.get(field).and_then(Value::as_str).unwrap_or("") != base {
            return Ok(Spliced { applied: false, doc });
        }
        store.splice(id, field, *at, *delete, insert, ORIGIN).map_err(|e| e.to_string())?;
        Ok(Spliced { applied: true, doc: store.get(id).map_err(|e| e.to_string())? })
    }

    /// The notes deleted here or on another device, the latest first: at most as many
    /// as the database lists at once.
    pub fn deleted_notes(&self) -> Result<Vec<DeletedDoc>, String> {
        let store = self.store.lock().expect("store lock");
        let p = DeletedParams {
            doc_type: Some(NOTE.into()),
            limit: Some(200),
            system: true,
            ..Default::default()
        };
        let mut docs = store.deleted(&p).map_err(|e| e.to_string())?.docs;
        // Not files opened from a server, which aren't notes (see [`is_server_file`]).
        docs.retain(|d| store.at(&d.id, d.change_set).is_ok_and(|data| !data.contains_key("remote")));
        Ok(docs)
    }

    /// Bring back a deleted note, as it was when it was deleted.
    pub fn bring_back(&self, id: &str) -> Result<Doc, String> {
        let found = self.deleted_notes()?.into_iter().find(|d| d.id == id);
        let gone = found.ok_or("that note can't be brought back any more")?;
        let mut store = self.store.lock().expect("store lock");
        store.put_back(id, gone.change_set, ORIGIN).map_err(|e| e.to_string())?;
        store.get(id).map_err(|e| e.to_string())
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let mut store = self.store.lock().expect("store lock");
        let doc = store.get(id).map_err(|e| e.to_string())?;
        if !is_ours(&doc.doc_type) {
            return Err(format!("this app doesn't delete {} documents", doc.doc_type));
        }
        store.delete(id, ORIGIN).map(|_| ()).map_err(|e| e.to_string())
    }

    /// One round: send what changed here, take in what the vault's other devices
    /// sent. Not joined: nothing. A round already running: an error.
    pub fn sync(&self) -> Result<LastSync, String> {
        let Ok(_held) = self.syncing.try_lock() else { return Err("sync is running already".into()) };
        self.round()
    }

    /// [`Core::sync`], with `syncing` held.
    fn round(&self) -> Result<LastSync, String> {
        let (client, keys) = {
            let keys = self.keys.lock().expect("keys lock");
            let Some(k) = keys.as_ref() else { return Err("join a vault first".into()) };
            (k.client(0), SyncKeys::new(&k.vault))
        };
        self.status.lock().expect("status lock").busy = true;
        let path = self.dir.join("sync.json");
        let last = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Cursor>(&b).ok())
            .unwrap_or_default();
        // What tells of files counts as a type: an app from before the library passed those over.
        let types: Vec<String> = TYPES.iter().copied().chain(FILE_TYPES).map(str::to_owned).collect();
        let cursor = cursor_for(last.cursor, &last.types, &types);
        let result = sync_once(&client, &keys, &mut Locked(&self.store), cursor)
            .map_err(|e| e.to_string())
            .and_then(|done| {
                if !done.told.is_empty() {
                    // Before the cursor, which says they've been read.
                    State::open(&self.file_record())
                        .and_then(|mut s| s.take_in(&done.told))
                        .map_err(|e| e.to_string())?;
                }
                let bytes = serde_json::to_vec(&Cursor { cursor: done.cursor, types }).expect("serializes");
                std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
                Ok(LastSync {
                    at: now_ms(),
                    sent: done.sent,
                    received: done.received,
                    changed: done.changed,
                    skipped: done.skipped,
                    files: done.files().len(),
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

/// In the app's folder while it's leaving the vault, so that it finishes if it's stopped.
const LEAVING: &str = "leaving";

/// Open (or make) the database in `dir`, syncing [`TYPES`].
fn open_store(dir: &Path) -> Result<Store, String> {
    let mut store = Store::open(&dir.join("todo.db")).map_err(|e| e.to_string())?;
    let have = store.sync_types().map_err(|e| e.to_string())?;
    if TYPES.iter().any(|t| !have.iter().any(|h| h == t)) {
        store.set_sync_types(TYPES).map_err(|e| e.to_string())?;
    }
    Ok(store)
}

/// Delete the vault's keys and what's kept of it in `dir`, then [`LEAVING`].
fn erase(dir: &Path, secrets: &dyn Secrets) -> Result<(), String> {
    secrets.delete(VAULT_SECRET)?;
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "outbox" {
            std::fs::remove_dir_all(entry.path()).map_err(io)?;
        // With SQLite's files beside them.
        } else if name == "sync.json" || name.starts_with("todo.db") || name.starts_with("files.db") {
            std::fs::remove_file(entry.path()).map_err(io)?;
        }
    }
    std::fs::remove_file(dir.join(LEAVING)).map_err(io)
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
