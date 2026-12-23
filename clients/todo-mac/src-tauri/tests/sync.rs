//! The app's core against a real backup server: it joins the vault an IdealOS
//! device set up, and to-dos and notes go both ways, as they do between the Pi and this Mac.

use std::path::PathBuf;
use std::sync::Arc;

use backup_crypto::sync::SyncKeys;
use backup_server::registry::{self, Invite, RegistryFile, Role, Vault};
use backup_server::server::{self, Config, Server};
use backupd::offsite::sync::sync_once;
use backupd::offsite::{Keys, set_up};
use protocol::db::Query;
use serde_json::{Map, Value, json};
use todo_mac::core::{Core, MemorySecrets, Secrets, Splice, Spliced};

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

/// The IdealOS device: its database, syncing with backupd's round.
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

    /// Edit note `id`'s body, as the Editor does.
    fn splice(&mut self, id: &str, at: usize, delete: usize, insert: &str) {
        self.store.splice(id, "body", at, delete, insert, "test").unwrap();
    }

    fn body(&self, id: &str) -> Value {
        self.store.get(id).unwrap().data["body"].clone()
    }
}

/// A vault the device set up, syncing `types`, and the Mac's app joined to it.
fn joined(dir: &TempDir, server: &BackupServer, types: &[&str]) -> (Device, Core) {
    let vault = server.vault();
    let (keys, code) = set_up(&server.url, &server.invite(&vault), "pi", FAST_KDF, true).unwrap();
    let mut store = db::Store::open(&dir.0.join("pi.db")).unwrap();
    store.set_sync_types(types).unwrap();
    let mac = Core::open(&dir.0.join("mac"), Box::new(MemorySecrets::default()), true).unwrap();
    mac.join(&server.url, &server.invite(&vault), &code.display(), "mac").unwrap();
    (Device { store, keys, cursor: 0 }, mac)
}

/// Edit note `id` on the Mac, where its `field` is `base`.
fn splice(
    mac: &Core,
    (id, field): (&str, &str),
    base: &str,
    (at, delete): (usize, usize),
    insert: &str,
) -> Result<Spliced, String> {
    let [id, field, base, insert] = [id, field, base, insert].map(String::from);
    mac.splice(&Splice { id, field, base, at, delete, insert })
}

fn mac_body(mac: &Core) -> Value {
    mac.notes().unwrap()[0].data["body"].clone()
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

#[test]
fn a_note_edited_on_both_sides_while_apart_keeps_both_edits() {
    let dir = temp("notes");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["Todo", "TextDocument"]);
    let note = obj(json!({"title": "Trip", "body": "Pack 🧦 socks\nBook a train"}));
    let id = pi.store.create("TextDocument", &note, "test").unwrap().id;
    pi.sync();
    mac.sync().unwrap();
    assert_eq!(mac_body(&mac), "Pack 🧦 socks\nBook a train");

    // Apart: the Mac adds after the emoji (one character, two UTF-16 units), and
    // the device changes the last line.
    let done = splice(&mac, (&id, "body"), "Pack 🧦 socks\nBook a train", (7, 0), "warm ").unwrap();
    assert!(done.applied);
    assert_eq!(done.doc.data["body"], "Pack 🧦 warm socks\nBook a train");
    pi.splice(&id, 20, 5, "ferry");
    assert_eq!(pi.body(&id), "Pack 🧦 socks\nBook a ferry");
    splice(&mac, (&id, "title"), "Trip", (4, 0), " north").unwrap();

    mac.sync().unwrap();
    pi.sync();
    mac.sync().unwrap();
    let both = "Pack 🧦 warm socks\nBook a ferry";
    assert_eq!(pi.body(&id), both);
    assert_eq!(mac_body(&mac), both);
    assert_eq!(pi.store.get(&id).unwrap().data["title"], "Trip north");

    // Deleted on the Mac, it's gone from the device.
    mac.delete(&id).unwrap();
    mac.sync().unwrap();
    pi.sync();
    assert!(pi.store.query(&Query::all("TextDocument")).unwrap().is_empty());
}

#[test]
fn a_splice_made_to_text_that_has_changed_since_does_nothing() {
    let dir = temp("stale");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let made = mac.create("TextDocument", &obj(json!({"title": "", "body": "one two"}))).unwrap();
    mac.sync().unwrap();
    pi.sync();
    pi.splice(&made.id, 0, 0, "zero ");
    pi.sync();
    mac.sync().unwrap();

    let stale = splice(&mac, (&made.id, "body"), "one two", (7, 0), " three").unwrap();
    assert!(!stale.applied);
    assert_eq!(stale.doc.data["body"], "zero one two");
    assert_eq!(mac_body(&mac), "zero one two");
    assert!(splice(&mac, (&made.id, "body"), "zero one two", (12, 0), " three").unwrap().applied);
    assert_eq!(mac_body(&mac), "zero one two three");
}

#[test]
fn an_app_from_before_notes_gets_the_notes_sent_earlier() {
    let dir = temp("upgrade");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["Todo", "TextDocument"]);
    let sync_json = dir.0.join("mac/sync.json");
    let note = obj(json!({"title": "Old note", "body": "from before"}));
    pi.store.create("TextDocument", &note, "test").unwrap();
    pi.store.create("Todo", &obj(json!({"title": "A to-do", "order": 1})), "test").unwrap();
    pi.sync();

    // The app from before notes, all caught up: its cursor is past the note, and its
    // file doesn't say which types it synced.
    std::fs::write(&sync_json, json!({"cursor": pi.cursor}).to_string()).unwrap();
    mac.sync().unwrap();
    assert_eq!(mac.notes().unwrap().len(), 1);
    assert_eq!(mac_body(&mac), "from before");
    assert_eq!(mac.docs().unwrap().len(), 1);

    // Now the file does, so the next round doesn't start again.
    let saved: Value = serde_json::from_slice(&std::fs::read(&sync_json).unwrap()).unwrap();
    assert_eq!(saved["types"], json!(["Todo", "Project", "Area", "TextDocument"]));
    assert!(saved["cursor"].as_u64().unwrap() > 0);
    assert_eq!(mac.sync().unwrap().received, 0);
}

#[test]
fn a_note_whose_picture_is_on_another_device_can_be_edited() {
    let dir = temp("picture");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let hash = "ab".repeat(32);
    pi.store.add_blob(&hash, 9).unwrap();
    let body = format!("![A cat](blob:{hash})");
    let note = obj(json!({"title": "Cat", "body": body, "images": [{"$blob": hash}]}));
    let id = pi.store.create("TextDocument", &note, "test").unwrap().id;
    pi.sync();
    mac.sync().unwrap();

    assert!(splice(&mac, (&id, "body"), &body, (0, 0), "Look: ").unwrap().applied);
    mac.sync().unwrap();
    pi.sync();
    assert_eq!(pi.body(&id), format!("Look: {body}"));
    assert_eq!(pi.store.get(&id).unwrap().data["images"], json!([{"$blob": hash}]));
}

#[test]
fn a_file_from_a_server_is_not_a_note() {
    let dir = temp("server-file");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["TextDocument"]);
    let remote = json!({"server": "s1", "path": "/etc/hosts", "hash": "ab".repeat(32)});
    let file = obj(json!({"title": "hosts", "body": "127.0.0.1", "remote": remote}));
    let id = pi.store.create("TextDocument", &file, "test").unwrap().id;
    pi.sync();
    assert_eq!(mac.sync().unwrap().changed, 1);
    assert!(mac.notes().unwrap().is_empty());
    assert!(splice(&mac, (&id, "body"), "127.0.0.1", (0, 0), "x").is_err());
}

#[test]
fn only_a_notes_title_and_body_are_edited_as_text() {
    let dir = temp("fields");
    let mac = Core::open(&dir.0.join("mac"), Box::new(MemorySecrets::default()), true).unwrap();
    let note = mac.create("TextDocument", &obj(json!({"title": "", "body": ""}))).unwrap().id;
    let todo = mac.create("Todo", &obj(json!({"title": "Milk", "order": 1}))).unwrap().id;
    assert!(splice(&mac, (&note, "format"), "", (0, 0), "x").is_err());
    assert!(splice(&mac, (&todo, "title"), "Milk", (0, 0), "x").is_err());
    assert!(splice(&mac, (&note, "body"), "", (1, 0), "x").is_err(), "past the end");
    // Setting a note's text whole isn't offered.
    assert!(mac.update(&note, &obj(json!({"body": "x"}))).is_err());
    // Notes stay out of the to-dos.
    assert!(mac.docs().unwrap().iter().all(|d| d.doc_type == "Todo"));
}
