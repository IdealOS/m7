//! A real backup server on a local port, a device that set up a vault on it, and the
//! Mac's app joined to that.
#![allow(dead_code, reason = "each test file uses some of it")]

use std::path::PathBuf;
use std::sync::Arc;

use backup_crypto::sync::SyncKeys;
use backup_server::registry::{self, Invite, RegistryFile, Role, Vault};
use backup_server::server::{self, Config, Server};
use backupd::offsite::sync::sync_once;
use backupd::offsite::{Keys, set_up};
use serde_json::{Map, Value};
use todo_mac::core::{Core, MemorySecrets, Secrets};

pub const FAST_KDF: backup_crypto::KdfParams =
    backup_crypto::KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

pub struct TempDir(pub PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("todo-mac-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// A backup server on a free port, on its own thread.
pub struct BackupServer {
    pub url: String,
    data: PathBuf,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl BackupServer {
    pub fn start(data: PathBuf) -> BackupServer {
        BackupServer::start_with(Config::new(data))
    }

    pub fn start_with(config: Config) -> BackupServer {
        let data = config.data.clone();
        let server = Arc::new(Server::open(config).unwrap());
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

    pub fn vault(&self) -> String {
        let id = registry::new_id();
        RegistryFile::new(&self.data)
            .update(backup_server::now(), |r| {
                r.vaults.insert(id.clone(), Vault { name: "test".into(), quota: 1 << 30, created: 0 });
                Ok(())
            })
            .unwrap();
        id
    }

    pub fn invite(&self, vault: &str) -> String {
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

/// The IdealOS device: its database, syncing with backupd's round.
pub struct Device {
    pub store: db::Store,
    pub keys: Keys,
    pub cursor: u64,
}

impl Device {
    pub fn sync(&mut self) {
        let done =
            sync_once(&self.keys.client(0), &SyncKeys::new(&self.keys.vault), &mut self.store, self.cursor)
                .unwrap();
        self.cursor = done.cursor;
    }
}

pub fn open_mac(dir: &TempDir, secrets: Box<dyn Secrets>) -> Result<Core, String> {
    Core::open(&dir.0.join("mac"), (&dir.0.join("cache"), 1 << 30), secrets, true)
}

/// A vault the device set up, syncing `types`, and the Mac's app joined to it.
pub fn joined(dir: &TempDir, server: &BackupServer, types: &[&str]) -> (Device, Core) {
    joined_with(dir, server, types, Box::new(MemorySecrets::default()))
}

/// [`joined`], with the app's keys kept in `secrets`.
pub fn joined_with(
    dir: &TempDir,
    server: &BackupServer,
    types: &[&str],
    secrets: Box<dyn Secrets>,
) -> (Device, Core) {
    let vault = server.vault();
    let (keys, code) = set_up(&server.url, &server.invite(&vault), "pi", FAST_KDF, true).unwrap();
    let mut store = db::Store::open(&dir.0.join("pi.db")).unwrap();
    store.set_sync_types(types).unwrap();
    let mac = open_mac(dir, secrets).unwrap();
    mac.join(&server.url, &server.invite(&vault), &code.display(), "mac").unwrap();
    (Device { store, keys, cursor: 0 }, mac)
}

pub fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}
