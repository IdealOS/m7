//! A throwaway vault to try the app against: a real backup server on a local port,
//! and a pretend IdealOS device that set the vault up and syncs every two seconds.
//! It prints what the app's join form asks for, then the device's to-dos and notes
//! whenever they change. Each line typed here becomes a to-do on the device, or, if
//! it starts with "note ", the new first line of its note.
//!
//! ```sh
//! cargo run --example test-vault -- DIR
//! ```
//!
//! `DIR` must not exist yet: the server's files and the device's database go there.
//! The server speaks plain http, so the app must be a debug build started with
//! `IDEALOS_TODO_ALLOW_HTTP=1`.

use std::io::BufRead;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use backup_crypto::KdfParams;
use backup_crypto::sync::SyncKeys;
use backup_server::registry::{self, Invite, RegistryFile, Role, Vault};
use backup_server::server::{self, Config, Server};
use backupd::offsite::set_up;
use backupd::offsite::sync::sync_once;
use protocol::db::Query;
use serde_json::{Map, Value, json};

/// Weak on purpose: the vault holds made-up to-dos and notes.
const FAST_KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
const EVERY: Duration = Duration::from_secs(2);
const DAY_SECS: u64 = 24 * 3600;

fn invite(registry: &RegistryFile, vault: &str) -> String {
    let code = registry::new_code();
    let now = backup_server::now();
    registry
        .update(now, |r| {
            r.invites.push(Invite {
                code_sha256: registry::code_sha256(&code),
                vault: vault.into(),
                role: Role::Device,
                name: "device".into(),
                expires: now + DAY_SECS,
            });
            Ok(())
        })
        .expect("an invite");
    code
}

fn todo(title: &str, order: usize) -> Map<String, Value> {
    json!({"title": title, "order": order}).as_object().expect("an object").clone()
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("usage: test-vault DIR"));
    std::fs::create_dir(&dir).expect("DIR must be a new folder");

    let data = dir.join("server");
    let backup = Arc::new(Server::open(Config::new(data.clone())).expect("the server's folder"));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    listener.set_nonblocking(true).expect("a nonblocking listener");
    let url = format!("http://{}", listener.local_addr().expect("an address"));
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime");
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).expect("a listener");
            server::run(listener, backup, std::future::pending::<()>()).await;
        });
    });

    let registry = RegistryFile::new(&data);
    let vault = registry::new_id();
    registry
        .update(backup_server::now(), |r| {
            r.vaults.insert(vault.clone(), Vault { name: "test".into(), quota: 1 << 30, created: 0 });
            Ok(())
        })
        .expect("a vault");

    let (keys, code) =
        set_up(&url, &invite(&registry, &vault), "pretend-device", FAST_KDF, true).expect("the vault set up");
    let mut store = db::Store::open(&dir.join("device.db")).expect("the device's database");
    store.set_sync_types(&["Todo", "Project", "Area", "TextDocument"]).expect("the synced types");
    let mut made = 0;
    for title in ["Water the test plants", "Buy pretend milk", "Call nobody"] {
        made += 1;
        store.create("Todo", &todo(title, made), "test").expect("a to-do");
    }

    let note = json!({"title": "A pretend trip", "body": "Pack 🧦 socks\nBook a train", "format": "plain"});
    let note = store.create("TextDocument", note.as_object().expect("an object"), "test").expect("a note").id;

    println!("Server:        {url}");
    println!("Invite:        {}", invite(&registry, &vault));
    println!("Recovery code: {}", code.display());

    let (tx, typed) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });

    let sync_keys = SyncKeys::new(&keys.vault);
    let (mut cursor, mut shown) = (0, Vec::new());
    loop {
        for line in typed.try_iter().filter(|l| !l.trim().is_empty()) {
            if let Some(text) = line.strip_prefix("note ") {
                store.splice(&note, "body", 0, 0, &format!("{text}\n"), "test").expect("an edit");
                continue;
            }
            made += 1;
            store.create("Todo", &todo(line.trim(), made), "test").expect("a to-do");
        }
        match sync_once(&keys.client(0), &sync_keys, &mut store, cursor) {
            Ok(done) => cursor = done.cursor,
            Err(e) => eprintln!("sync: {e}"),
        }
        let mut todos: Vec<String> = store
            .query(&Query::all("Todo"))
            .expect("the device's to-dos")
            .iter()
            .map(|d| {
                let done = d.data.get("completed").is_some_and(Value::is_number);
                format!("[{}] {}", if done { "x" } else { " " }, d.data["title"].as_str().unwrap_or(""))
            })
            .collect();
        todos.sort();
        for d in store.query(&Query::all("TextDocument")).expect("the device's notes") {
            let text = |field: &str| d.data.get(field).and_then(Value::as_str).unwrap_or("").to_owned();
            todos.push(format!("{}: {:?}", text("title"), text("body")));
        }
        if todos != shown {
            println!("On the device:\n  {}", todos.join("\n  "));
            shown = todos;
        }
        std::thread::sleep(EVERY);
    }
}
