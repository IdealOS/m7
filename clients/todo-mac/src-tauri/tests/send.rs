//! Files sent to the device, against a real backup server: the Mac puts a file in its
//! outbox and on the server, and the device finds it, takes it, and says so.

mod common;

use backupd::offsite::files;
use backupd::offsite::state::State;
use backupd::offsite::sync::sync_once;
use common::{BackupServer, TempDir, joined, obj, temp};
use protocol::db::Query;
use serde_json::json;
use todo_mac::core::Core;

fn outbox(dir: &TempDir) -> usize {
    db::Blobs::new(dir.0.join("mac/outbox")).unwrap().files().unwrap().len()
}

fn names(mac: &Core) -> Vec<(String, bool, Option<String>)> {
    mac.sending().unwrap().files.into_iter().map(|f| (f.name, f.uploaded, f.error)).collect()
}

#[test]
fn a_file_goes_to_the_device_which_says_what_became_of_it() {
    let dir = temp("send");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &["SentFile"]);
    let pdf = b"%PDF-1.7 a boarding pass".to_vec();
    // In more than one part, so it's sent and put together as a video is.
    let video: Vec<u8> = (0..17u32 << 20).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let here = |name: &str, bytes: &[u8]| {
        let path = dir.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let paths = [here("Boarding pass.pdf", &pdf), here("Pier.MOV", &video)];

    mac.send_files(&paths, Vec::new());
    assert!(mac.sending().unwrap().refused.is_empty());
    // The Mac's own copies: the files can be moved or changed now.
    for path in &paths {
        std::fs::remove_file(path).unwrap();
    }
    assert_eq!(outbox(&dir), 2);
    assert!(names(&mac).iter().all(|f| !f.1), "not uploaded yet");
    mac.sync().unwrap();
    assert!(mac.upload().unwrap());
    assert_eq!(names(&mac).len(), 2);
    assert!(names(&mac).iter().all(|f| f.1));
    assert!(!mac.upload().unwrap(), "sent once");

    // The device: a round, then the files, as backupd does it.
    let keys = backup_crypto::sync::SyncKeys::new(&pi.keys.vault);
    let got = sync_once(&pi.keys.client(0), &keys, &mut pi.store, 0).unwrap();
    pi.cursor = got.cursor;
    let mut state = State::open(&dir.0.join("pi-offsite.db")).unwrap();
    state.add_files(&got.files).unwrap();
    let taken = db::Blobs::new(dir.0.join("pi-incoming")).unwrap();
    let docs = pi.store.query(&Query::all("SentFile")).unwrap();
    assert_eq!(docs.len(), 2);
    for d in &docs {
        let hash = d.data["blob"]["$blob"].as_str().unwrap();
        assert!(files::fetch(&pi.keys.vault, &pi.keys.client(0), &state, &taken, hash).unwrap());
        let bytes = std::fs::read(taken.path(hash).unwrap()).unwrap();
        assert!(!d.data["from"].as_str().unwrap().is_empty());
        if d.data["name"] == "Pier.MOV" {
            assert!(bytes == video);
            pi.store.update(&d.id, &obj(json!({"error": "It can't be played."})), "backup").unwrap();
        } else {
            assert_eq!(bytes, pdf);
            pi.store.delete(&d.id, "backup").unwrap();
        }
    }
    pi.sync();
    mac.sync().unwrap();
    assert!(mac.upload().unwrap(), "the outbox is tidied");
    assert_eq!(names(&mac), [("Pier.MOV".into(), true, Some("It can't be played.".into()))]);
    assert_eq!(outbox(&dir), 1);

    // Put away here, it goes from the device too.
    let id = mac.sending().unwrap().files[0].id.clone();
    mac.stop_sending(&id).unwrap();
    mac.sync().unwrap();
    mac.upload().unwrap();
    pi.sync();
    assert!(pi.store.query(&Query::all("SentFile")).unwrap().is_empty());
    assert_eq!(outbox(&dir), 0);
}

#[test]
fn only_what_the_device_imports_is_sent() {
    let dir = temp("refused");
    let server = BackupServer::start(dir.0.join("server"));
    let (_, mac) = joined(&dir, &server, &["SentFile"]);
    std::fs::create_dir(dir.0.join("Photos.pdf")).unwrap();
    std::fs::write(dir.0.join("tool.zip"), b"PK").unwrap();
    std::fs::write(dir.0.join("empty.txt"), b"").unwrap();
    std::fs::write(dir.0.join("notes.txt"), b"hello").unwrap();
    let paths = ["Photos.pdf", "tool.zip", "empty.txt", "gone.pdf", "notes.txt"].map(|n| dir.0.join(n));
    mac.send_files(&paths, vec!["Couldn't get IMG_1.".into()]);
    let out = mac.sending().unwrap();
    assert_eq!(out.files.len(), 1, "the one that can be is");
    let said =
        ["Couldn't get IMG_1.", "is a folder", "isn't a kind of file", "is empty", "Couldn't read gone.pdf"];
    assert_eq!(out.refused.len(), said.len());
    for (why, want) in out.refused.iter().zip(said) {
        assert!(why.contains(want), "{why}");
    }
    mac.clear_refused();
    assert!(mac.sending().unwrap().refused.is_empty());

    // Only files being sent can be stopped.
    let todo = mac.create("Todo", &obj(json!({"title": "x", "order": 1}))).unwrap();
    assert!(mac.stop_sending(&todo.id).is_err());
}

/// The Dock icon takes what the device imports. macOS goes by a kind's content type where
/// it has one, and Tauri doesn't know them all, so the config has the rest. Those macOS has
/// none for go by their extension, which works only apart from any that have one.
#[test]
fn the_dock_takes_the_same_kinds() {
    let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let kinds = conf["bundle"]["fileAssociations"].as_array().unwrap();
    let mut listed: Vec<&str> =
        kinds.iter().flat_map(|k| k["ext"].as_array().unwrap()).map(|e| e.as_str().unwrap()).collect();
    let mut every: Vec<&str> =
        protocol::import::EXTENSIONS.iter().flat_map(|(_, all)| *all).copied().collect();
    listed.sort_unstable();
    every.sort_unstable();
    assert_eq!(listed, every);
    // Never what opens them unless it's asked to.
    assert!(kinds.iter().all(|k| k["rank"] == "None"));
}
