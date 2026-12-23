//! Sync end to end (#150): two devices' databases, each with its own enrolled key
//! in one vault on a real backup server on a local port, syncing to-dos through it.

use std::path::PathBuf;
use std::sync::Arc;

use backup_crypto::VaultKey;
use backup_crypto::sync::SyncKeys;
use backup_server::registry::{self, Invite, RegistryFile, Role, Vault};
use backup_server::server::{self, Config, Server};
use backupd::offsite::client::Client;
use backupd::offsite::files;
use backupd::offsite::run::Source;
use backupd::offsite::state::State;
use backupd::offsite::sync::{Synced, sync_once};
use ed25519_dalek::SigningKey;
use serde_json::{Map, Value, json};

/// A backup server on a free port, run on its own thread, with one vault.
struct TestServer {
    url: String,
    data: PathBuf,
    vault: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(quota: u64) -> TestServer {
        let data = std::env::temp_dir().join(format!("backupd-sync-{}", registry::new_id()));
        let server = Arc::new(Server::open(Config::new(data.clone())).unwrap());
        let vault = registry::new_id();
        RegistryFile::new(&data)
            .update(backup_server::now(), |r| {
                r.vaults.insert(vault.clone(), Vault { name: "test".into(), quota, created: 0 });
                Ok(())
            })
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let runtime =
                tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            runtime.block_on(async {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                server::run(listener, server, async {
                    let _ = stopped.await;
                })
                .await;
            });
        });
        TestServer { url, data, vault, stop: Some(stop), thread: Some(thread) }
    }

    /// A device's client: a new key, enrolled in the vault with an invite code.
    fn device(&self) -> Client {
        let code = registry::new_code();
        RegistryFile::new(&self.data)
            .update(backup_server::now(), |r| {
                r.invites.push(Invite {
                    code_sha256: registry::code_sha256(&code),
                    vault: self.vault.clone(),
                    role: Role::Device,
                    name: "device".into(),
                    expires: backup_server::now() + 3600,
                });
                Ok(())
            })
            .unwrap();
        let seed: [u8; 32] =
            hex::decode(protocol::sha256::hex(registry::new_id().as_bytes())).unwrap().try_into().unwrap();
        let client = Client::new(&self.url, SigningKey::from_bytes(&seed), 0);
        client.enrol(&code, "device").unwrap();
        client
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

/// A device: its database, its key on the server, and its cursor.
struct Device {
    store: db::Store,
    client: Client,
    cursor: u64,
}

impl Device {
    fn new(server: &TestServer) -> Device {
        let mut store = db::Store::open_in_memory().unwrap();
        store.set_sync_types(&["Todo"]).unwrap();
        Device { store, client: server.device(), cursor: 0 }
    }

    fn sync(&mut self, keys: &SyncKeys) -> Synced {
        let done = sync_once(&self.client, keys, &mut self.store, self.cursor).unwrap();
        self.cursor = done.cursor;
        assert_eq!(done.skipped, 0);
        done
    }
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

/// The server sees each document's records only under a keyed name, sealed.
#[test]
fn two_devices_sync_todos_through_the_server() {
    let server = TestServer::start(1 << 30);
    let keys = SyncKeys::new(&VaultKey::generate());
    let (mut pi, mut mac) = (Device::new(&server), Device::new(&server));

    let todo = pi.store.create("Todo", &obj(json!({"title": "Buy milk", "start": "inbox"})), "todo").unwrap();
    pi.store.create("Note", &obj(json!({"text": "stays here"})), "notes").unwrap();
    assert_eq!(pi.sync(&keys).sent, 1);
    let got = mac.sync(&keys);
    assert_eq!((got.received, got.changed), (1, 1));
    assert_eq!(mac.store.get(&todo.id).unwrap().data, todo.data);
    assert!(mac.store.query(&protocol::db::Query::all("Note")).unwrap().is_empty());
    // Nothing new on either side: nothing sent, nothing changed.
    assert_eq!(mac.sync(&keys).sent, 0);
    assert_eq!(pi.sync(&keys).changed, 0);

    // Edited on both while apart; both end the same, keeping both edits.
    pi.store.update(&todo.id, &obj(json!({"when": "2026-12-12"})), "todo").unwrap();
    mac.store.update(&todo.id, &obj(json!({"notes": "oat"})), "todo").unwrap();
    mac.sync(&keys);
    pi.sync(&keys);
    mac.sync(&keys);
    let (a, b) = (pi.store.get(&todo.id).unwrap().data, mac.store.get(&todo.id).unwrap().data);
    assert_eq!(a, b);
    assert_eq!(a, obj(json!({"title": "Buy milk", "start": "inbox", "when": "2026-12-12", "notes": "oat"})));

    // Completed and then deleted on the Mac: gone on the Pi too.
    mac.store.update(&todo.id, &obj(json!({"completed": 1})), "todo").unwrap();
    mac.store.delete(&todo.id, "todo").unwrap();
    mac.sync(&keys);
    pi.sync(&keys);
    assert!(pi.store.get(&todo.id).is_err());

    // A third device joining later catches up from the start.
    let mut laptop = Device::new(&server);
    let fresh = pi.store.create("Todo", &obj(json!({"title": "Call Bob"})), "todo").unwrap();
    pi.sync(&keys);
    laptop.sync(&keys);
    assert_eq!(laptop.store.get(&fresh.id).unwrap(), fresh, "with its dates");
    assert!(laptop.store.get(&todo.id).is_err());
}

#[test]
fn records_from_another_vault_key_are_skipped() {
    let server = TestServer::start(1 << 30);
    let (mut pi, mut mac) = (Device::new(&server), Device::new(&server));
    pi.store.create("Todo", &obj(json!({"title": "secret"})), "todo").unwrap();
    pi.sync(&SyncKeys::new(&VaultKey::generate()));
    let done = sync_once(&mac.client, &SyncKeys::new(&VaultKey::generate()), &mut mac.store, 0).unwrap();
    assert_eq!((done.received, done.skipped, done.cursor), (0, 1, 1));
    assert!(mac.store.query(&protocol::db::Query::all("Todo")).unwrap().is_empty());
}

#[test]
fn a_full_vault_refuses_records_and_nothing_is_marked_sent() {
    let server = TestServer::start(10);
    let keys = SyncKeys::new(&VaultKey::generate());
    let mut pi = Device::new(&server);
    pi.store.create("Todo", &obj(json!({"title": "too big for ten bytes"})), "todo").unwrap();
    let err = sync_once(&pi.client, &keys, &mut pi.store, 0).unwrap_err();
    assert!(err.to_string().contains("quota"), "{err}");
    // Still to send next time.
    assert_eq!(pi.store.sync_outgoing(10).unwrap().records.len(), 1);
}

/// A photo and its thumbnail on the Pi: the Mac gets the document, learns where the
/// files are, and downloads them when it wants them.
#[test]
fn files_of_synced_documents_are_found_and_fetched() {
    let server = TestServer::start(1 << 30);
    let vault = VaultKey::generate();
    let keys = SyncKeys::new(&vault);
    let dir = std::env::temp_dir().join(format!("backupd-files-{}", registry::new_id()));
    let (db_path, blobs) = (dir.join("pi.db"), db::Blobs::new(dir.join("blobs")).unwrap());
    let mut pi = Device { store: db::Store::open(&db_path).unwrap(), client: server.device(), cursor: 0 };
    let mut mac = Device::new(&server);
    pi.store.set_sync_types(&["Image"]).unwrap();
    mac.store.set_sync_types(&["Image"]).unwrap();

    let add = |store: &mut db::Store, bytes: &[u8]| {
        let (hash, size) = blobs.write(&mut &bytes[..], u64::MAX).unwrap();
        store.add_blob(&hash, size).unwrap();
        hash
    };
    // More than one part (16 MiB), and not all the same.
    let original: Vec<u8> = (0..17u32 << 20).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let photo = add(&mut pi.store, &original);
    let thumbs = [add(&mut pi.store, b"a small picture"), add(&mut pi.store, b"another")];
    let secret = add(&mut pi.store, b"not synced");
    for thumb in &thumbs {
        let image = json!({"blob": {"$blob": photo}, "type": "image/jpeg", "thumb": {"$blob": thumb}});
        pi.store.create("Image", &obj(image), "photos").unwrap();
    }
    pi.store.create("Diary", &obj(json!({"scan": {"$blob": secret}})), "diary").unwrap();

    let mut pi_state = State::open(&dir.join("pi-offsite.db")).unwrap();
    let source = Source { db: &db_path, blobs: blobs.dir(), passwords: None };
    pi.sync(&keys);
    assert_eq!(files::share(&source, &vault, &pi.client, &mut pi_state).unwrap(), 3);
    assert_eq!(files::share(&source, &vault, &pi.client, &mut pi_state).unwrap(), 0, "said once");

    let got = mac.sync(&keys);
    assert_eq!((got.changed, got.files.len()), (2, 3));
    let mut mac_state = State::open(&dir.join("mac-offsite.db")).unwrap();
    let cache = db::Blobs::new(dir.join("cache")).unwrap();
    let fetch = |state: &State, hash: &str| files::fetch(&vault, &mac.client, state, &cache, hash);
    assert!(!fetch(&mac_state, &photo).unwrap(), "nobody told it yet");
    mac_state.add_files(&got.files).unwrap();
    assert!(fetch(&mac_state, &thumbs[0]).unwrap());
    let stored: Vec<String> = cache.files().unwrap().into_iter().map(|f| f.0).collect();
    let mut both = thumbs.to_vec();
    both.sort();
    assert_eq!(stored, both, "the other thumbnail came in the same pack");
    assert!(fetch(&mac_state, &photo).unwrap());
    assert!(std::fs::read(cache.path(&photo).unwrap()).unwrap() == original);
    assert!(!fetch(&mac_state, &secret).unwrap());

    // The server lost the photo: the Pi, which has it, sends it and says so again.
    let there = |s: &State, h: &str| s.file(h).unwrap().is_some();
    let lost = pi_state.file(&photo).unwrap().unwrap().parts[0].at.object.clone();
    pi_state.add_damaged(&lost).unwrap();
    assert!(!there(&pi_state, &photo) && there(&pi_state, &thumbs[0]));
    assert_eq!(files::share(&source, &vault, &pi.client, &mut pi_state).unwrap(), 1);
    let again = mac.sync(&keys).files;
    assert_ne!(again[0].parts[0].at.object, lost);
    std::fs::remove_dir_all(&dir).unwrap();
}
