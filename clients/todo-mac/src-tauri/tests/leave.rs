//! Leaving the vault, against a real backup server: what's only here is sent first, then
//! nothing of the vault is left and the server refuses the key.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use backupd::offsite::Keys;
use common::{BackupServer, TempDir, joined, joined_with, obj, open_mac, temp};
use protocol::db::Query;
use serde_json::json;
use todo_mac::core::{Core, MemorySecrets, Secrets, VAULT_SECRET};

/// Secrets a test can look at while the app has them.
#[derive(Clone, Default)]
struct Shared(Arc<MemorySecrets>);

impl Secrets for Shared {
    fn load(&self, name: &str) -> Result<Option<String>, String> {
        self.0.load(name)
    }
    fn save(&self, name: &str, value: &str) -> Result<(), String> {
        self.0.save(name, value)
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.delete(name)
    }
}

fn add(mac: &Core, title: &str) {
    mac.create("Todo", &obj(json!({"title": title, "order": 1}))).unwrap();
}

/// The files in the app's folders that have `text` in them.
fn holding(dir: &TempDir, text: &str) -> Vec<PathBuf> {
    let (mut found, mut dirs) = (Vec::new(), vec![dir.0.join("mac"), dir.0.join("cache")]);
    while let Some(d) = dirs.pop() {
        for entry in std::fs::read_dir(d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if std::fs::read(&path).unwrap().windows(text.len()).any(|w| w == text.as_bytes()) {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn it_sends_what_is_only_here_then_keeps_nothing() {
    let dir = temp("leave");
    let server = BackupServer::start(dir.0.join("server"));
    let secrets = Shared::default();
    let (mut pi, mac) = joined_with(&dir, &server, &["Todo", "SentFile"], Box::new(secrets.clone()));
    add(&mac, "Xylophone lesson");
    std::fs::write(dir.0.join("Pass.txt"), "Xylophone ticket").unwrap();
    mac.send_files(&[dir.0.join("Pass.txt")], Vec::new());
    assert!(!holding(&dir, "Xylophone").is_empty());
    let keys = serde_json::from_str(&secrets.load(VAULT_SECRET).unwrap().unwrap()).unwrap();
    let key = Keys::from_secret(&keys).unwrap().client(0);
    assert!(key.vault().is_ok());

    // Not while a file is still to go.
    assert_eq!(mac.leave(false).unwrap_err(), "1 file is still uploading.");
    assert!(mac.status().joined);
    mac.upload().unwrap();
    add(&mac, "Xylophone tuning");
    assert!(!mac.leave(false).unwrap().joined);

    assert_eq!(holding(&dir, "Xylophone"), Vec::<PathBuf>::new());
    assert!(mac.docs().unwrap().is_empty() && mac.sending().unwrap().files.is_empty());
    assert!(mac.sync().is_err() && mac.leave(false).is_err());
    assert!(key.vault().is_err(), "the server refuses its key");
    assert_eq!(secrets.load(VAULT_SECRET).unwrap(), None);
    pi.sync();
    assert_eq!(pi.store.query(&Query::all("Todo")).unwrap().len(), 2, "the device has both");

    // It works as a new app does, and what's added now stays.
    add(&mac, "Afterwards");
    drop(mac);
    let mac = open_mac(&dir, Box::new(MemorySecrets::default())).unwrap();
    assert_eq!(mac.docs().unwrap().len(), 1);
}

#[test]
fn offline_it_leaves_only_if_told_to_anyway() {
    let dir = temp("leave-offline");
    let server = BackupServer::start(dir.0.join("server"));
    let (_, mac) = joined(&dir, &server, &["Todo"]);
    add(&mac, "Only here");
    drop(server);
    assert!(mac.leave(false).unwrap_err().starts_with("Can't reach the backup server."));
    assert!(mac.status().joined);
    assert_eq!(mac.docs().unwrap().len(), 1);
    assert!(!mac.leave(true).unwrap().joined);
    assert!(mac.docs().unwrap().is_empty());
}

#[test]
fn stopped_partway_it_finishes_at_the_next_start() {
    let dir = temp("leave-stopped");
    let server = BackupServer::start(dir.0.join("server"));
    let (_, mac) = joined(&dir, &server, &["Todo"]);
    add(&mac, "Xylophone lesson");
    drop(mac);
    let secrets = Shared::default();
    secrets.save(VAULT_SECRET, "keys").unwrap();
    std::fs::write(dir.0.join("mac/leaving"), b"").unwrap();
    let mac = open_mac(&dir, Box::new(secrets.clone())).unwrap();
    assert!(!mac.status().joined && mac.docs().unwrap().is_empty());
    assert_eq!(secrets.load(VAULT_SECRET).unwrap(), None);
    assert!(!dir.0.join("mac/leaving").exists());
    assert_eq!(holding(&dir, "Xylophone"), Vec::<PathBuf>::new());
}
