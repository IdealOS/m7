//! The app's core against a real backup server: it joins the vault an IdealOS
//! device set up, and to-dos go both ways, as they do between the Pi and this Mac.

use std::path::PathBuf;
use std::sync::Arc;

use backup_crypto::sync::SyncKeys;
use backup_server::registry::{self, Invite, RegistryFile, Role, Vault};
use backup_server::server::{self, Config, Server};
use backupd::offsite::sync::sync_once;
use backupd::offsite::{Keys, set_up};
use protocol::db::Query;
use serde_json::{Map, Value, json};
use todo_mac::core::{Core, MemorySecrets, Secrets};

const FAST_KDF: backup_crypto::KdfParams =
    backup_crypto::KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("todo-mac-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// A backup server on a free port, on its own thread.
struct BackupServer {
    url: String,
    data: PathBuf,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl BackupServer {
    fn start(data: PathBuf) -> BackupServer {
        let server = Arc::new(Server::open(Config::new(data.clone())).unwrap());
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
        BackupServer { url, data, stop: Some(stop), thread: Some(thread) }
    }

    fn vault(&self) -> String {
        let id = registry::new_id();
        RegistryFile::new(&self.data)
            .update(backup_server::now(), |r| {
                r.vaults.insert(id.clone(), Vault { name: "test".into(), quota: 1 << 30, created: 0 });
                Ok(())
            })
            .unwrap();
        id
    }

    fn invite(&self, vault: &str) -> String {
        let code = registry::new_code();
        RegistryFile::new(&self.data)
            .update(backup_server::now(), |r| {
                r.invites.push(Invite {
                    code_sha256: registry::code_sha256(&code),
                    vault: vault.into(),
                    role: Role::Device,
                    name: "device".into(),
                    expires: backup_server::now() + 3600,
                });
                Ok(())
            })
            .unwrap();
        code
    }
}

impl Drop for BackupServer {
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

/// The IdealOS device: its database, syncing to-dos with backupd's round.
struct Device {
    store: db::Store,
    keys: Keys,
    cursor: u64,
}

impl Device {
    fn sync(&mut self) {
        let done =
            sync_once(&self.keys.client(0), &SyncKeys::new(&self.keys.vault), &mut self.store, self.cursor)
                .unwrap();
        self.cursor = done.cursor;
    }

    fn todos(&self) -> Vec<protocol::db::Doc> {
        self.store.query(&Query::all("Todo")).unwrap()
    }
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

#[test]
fn the_mac_joins_the_devices_vault_and_todos_go_both_ways() {
    let dir = temp("both-ways");
    let server = BackupServer::start(dir.0.join("server"));
    let vault = server.vault();

    // The device sets up the vault, and shows its recovery code.
    let (keys, code) = set_up(&server.url, &server.invite(&vault), "pi", FAST_KDF, true).unwrap();
    let mut store = db::Store::open(&dir.0.join("pi.db")).unwrap();
    store.set_sync_types(&["Todo"]).unwrap();
    let mut pi = Device { store, keys, cursor: 0 };
    pi.store.create("Todo", &obj(json!({"title": "From the Pi", "order": 1})), "test").unwrap();
    pi.sync();

    // The Mac: not joined, so it can't sync; a wrong code doesn't join.
    let mac = Core::open(&dir.0.join("mac"), Box::new(MemorySecrets::default()), true).unwrap();
    assert!(!mac.status().joined);
    assert!(mac.sync().is_err());
    assert!(mac.join(&server.url, &server.invite(&vault), "not a recovery code", "mac").is_err());
    assert!(!mac.status().joined);

    // Joined, it gets the device's to-do.
    let status = mac.join(&server.url, &server.invite(&vault), &code.display(), "mac").unwrap();
    assert!(status.joined);
    let last = mac.sync().unwrap();
    assert_eq!(last.received, 1);
    let docs = mac.docs().unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].data["title"], "From the Pi");

    // A to-do made on the Mac reaches the device; the device completes it; the Mac sees it.
    let made = mac.create("Todo", &obj(json!({"title": "From the Mac", "order": 2}))).unwrap();
    assert_eq!(mac.sync().unwrap().sent, 1);
    pi.sync();
    assert!(pi.todos().iter().any(|d| d.id == made.id && d.data["title"] == "From the Mac"));
    pi.store.update(&made.id, &obj(json!({"completed": 1_765_000_000_000i64})), "test").unwrap();
    pi.sync();
    mac.sync().unwrap();
    let back = mac.docs().unwrap().into_iter().find(|d| d.id == made.id).unwrap();
    assert_eq!(back.data["completed"], 1_765_000_000_000i64);

    // Deleted on the Mac, it's gone from the device.
    mac.delete(&made.id).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert!(pi.todos().iter().all(|d| d.id != made.id));

    // Joining again is refused.
    assert!(mac.join(&server.url, &server.invite(&vault), &code.display(), "mac").is_err());
}

#[test]
fn it_keeps_only_todo_documents_and_refuses_damaged_keys() {
    let dir = temp("types");
    let secrets = MemorySecrets::default();
    let mac = Core::open(&dir.0.join("mac"), Box::new(MemorySecrets::default()), true).unwrap();
    assert!(mac.create("Email", &obj(json!({"subject": "no"}))).is_err());
    let p = mac.create("Project", &obj(json!({"title": "House", "order": 1}))).unwrap();
    mac.update(&p.id, &obj(json!({"title": "Home"}))).unwrap();
    assert_eq!(mac.docs().unwrap()[0].data["title"], "Home");
    drop(mac);

    // Keys in the Keychain are damaged: it says so rather than starting unjoined.
    secrets.save("{\"not\": \"keys\"}").unwrap();
    assert!(Core::open(&dir.0.join("mac"), Box::new(secrets), true).is_err());
}
