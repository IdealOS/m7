//! backupd with dbd on a real broker, a directory standing in for the USB drive:
//! back up, back up again (nothing new is copied), then restore onto a new device
//! whose database is empty, and find every document and blob there.

use std::path::{Path, PathBuf};

use backupd::drives::Drives;
use bus_client::{CallError, Client};
use protocol::backup::{BackedUp, BackupStatus, BackupsResult, Place, code};
use protocol::db::Doc;
use serde_json::{Value, json};
use tokio::net::UnixListener;

/// One device: a broker, dbd and backupd, with the database in `dir/db`.
struct Device {
    socket: PathBuf,
    db_dir: PathBuf,
}

impl Device {
    /// Start a device in `dir`, backing up to `drive`. `before` runs on the store
    /// before dbd opens it (to put blobs in, which the bus would need fds for).
    async fn start(dir: &Path, drive: &Path, before: impl FnOnce(&mut db::Store, &db::Blobs)) -> Device {
        std::fs::create_dir_all(dir).unwrap();
        let socket = dir.join("bus.sock");
        let db_dir = dir.join("db");
        std::fs::create_dir_all(&db_dir).unwrap();
        let path = db_dir.join("idealos.db");
        {
            let mut store = db::Store::open(&path).unwrap();
            before(&mut store, &db::Blobs::new(db_dir.join("blobs")).unwrap());
        }
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        let dbd_bus = Client::connect(&socket).await.unwrap();
        dbd_bus.claim(protocol::db::SERVICE).await.unwrap();
        tokio::spawn(dbd::serve(dbd_bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
        let backup_bus = Client::connect(&socket).await.unwrap();
        backup_bus.claim(protocol::backup::SERVICE).await.unwrap();
        let config = backupd::Config {
            db_dir: db_dir.clone(),
            drives: Drives::Dir(drive.to_owned()),
            automatic: false,
            state_dir: dir.join("backup"),
            passwords_dir: dir.join("passwords"),
            kdf: backup_crypto::KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 },
            allow_http: true,
        };
        tokio::spawn(backupd::serve(backup_bus, config));
        let vault_dir = dir.join("passwords");
        std::fs::create_dir_all(&vault_dir).unwrap();
        let vault = passwordsd::Vault::open(&vault_dir.join("vault.db"), passwordsd::Kdf::TEST).unwrap();
        let bus = Client::connect(&socket).await.unwrap();
        bus.claim(protocol::passwords::SERVICE).await.unwrap();
        tokio::spawn(passwordsd::serve(bus, passwordsd::Service::new(vault).in_dir(&vault_dir)));
        Device { socket, db_dir }
    }

    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

async fn call(c: &Client, method: &str, params: Value) -> Result<Value, CallError> {
    c.request(protocol::backup::SERVICE, method, params).await
}

async fn passwords(c: &Client, method: &str, params: Value) -> Result<Value, CallError> {
    c.request(protocol::passwords::SERVICE, method, params).await
}

async fn db(c: &Client, method: &str, params: Value) -> Value {
    c.request(protocol::db::SERVICE, method, params).await.unwrap()
}

/// Wait until backupd has looked for drives and found the stand-in.
async fn found_drive(c: &Client) -> BackupStatus {
    for _ in 0..100 {
        let s: BackupStatus = serde_json::from_value(call(c, "status", Value::Null).await.unwrap()).unwrap();
        if !s.drives.is_empty() {
            return s;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("backupd never found the drive");
}

/// The same, for a drive that comes back: backupd looks every 5 s.
async fn found_drive_slowly(c: &Client) {
    for _ in 0..300 {
        let s: BackupStatus = serde_json::from_value(call(c, "status", Value::Null).await.unwrap()).unwrap();
        if !s.drives.is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("backupd never found the drive again");
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn back_up_then_restore_onto_a_new_device() {
    let tmp = TempDir(std::env::temp_dir().join(format!("backupd-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&tmp.0);
    let drive = tmp.0.join("drive");
    std::fs::create_dir_all(&drive).unwrap();
    let photo = b"pretend this is a photo".repeat(1000);
    let mut hash = String::new();
    let old = Device::start(&tmp.0.join("old"), &drive, |store, blobs| {
        let (h, n) = blobs.write(&mut &photo[..], db::blobs::MAX_BLOB_BYTES).unwrap();
        store.add_blob(&h, n).unwrap();
        let data = json!({"title": "Holiday", "photo": {"$blob": h}});
        store.create("Note", data.as_object().unwrap(), "test").unwrap();
        hash = h;
    })
    .await;
    let c = old.client().await;
    let status = found_drive(&c).await;
    assert_eq!(status.drives[0].id, "dir");
    assert!(!status.drives[0].set_up);

    // Not a backup drive until set up.
    let err = call(&c, "back_up", json!({"drive": "dir"})).await.unwrap_err();
    assert_eq!(err.code(), code::NOT_SET_UP);
    call(&c, "setup", json!({"drive": "dir"})).await.unwrap();
    assert!(drive.join("idealos-backup/README.txt").exists());

    let first: BackedUp =
        serde_json::from_value(call(&c, "back_up", json!({"drive": "dir"})).await.unwrap()).unwrap();
    assert_eq!(first.blobs_copied, 1);
    assert!(first.bytes_copied > photo.len() as u64);
    assert!(drive.join("idealos-backup/blobs").join(&hash[..2]).join(&hash[2..]).exists());
    // Nothing changed but mail: the same backup, nothing copied.
    db(&c, "create", json!({"type": "Thread", "data": {"threadId": "1", "date": 1}})).await;
    let again: BackedUp =
        serde_json::from_value(call(&c, "back_up", json!({"drive": "dir"})).await.unwrap()).unwrap();
    assert_eq!((again.backup.name.as_str(), again.bytes_copied), (first.backup.name.as_str(), 0));
    // Saved passwords go too.
    passwords(&c, "setup", json!({"passphrase": "correct horse"})).await.unwrap();
    // A change: a new backup, but the photo isn't copied again.
    db(&c, "create", json!({"type": "Note", "data": {"title": "Later"}})).await;
    let second: BackedUp =
        serde_json::from_value(call(&c, "back_up", json!({"drive": "dir"})).await.unwrap()).unwrap();
    assert_ne!(second.backup.name, first.backup.name);
    assert_eq!(second.blobs_copied, 0);
    let status: BackupStatus =
        serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap();
    assert_eq!(status.drives[0].last.as_ref().unwrap().name, second.backup.name);
    let good = |s: &BackupStatus| s.places.iter().map(|p| (p.place, p.good)).collect::<Vec<_>>();
    assert_eq!(good(&status), [(Place::Drive, Some(second.backup.taken))]);
    // Unplugged, it's still known when the last one was; told to, it's forgotten.
    let aside = tmp.0.join("aside");
    std::fs::rename(&drive, &aside).unwrap();
    for wait in 0.. {
        let s: BackupStatus = serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap();
        assert_eq!(good(&s), [(Place::Drive, Some(second.backup.taken))]);
        if s.drives.is_empty() {
            break;
        }
        assert!(wait < 600, "never noticed the drive go");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    call(&c, "forget_drives", Value::Null).await.unwrap();
    let s: BackupStatus = serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap();
    assert!(s.places.is_empty(), "{:?}", s.places);
    std::fs::rename(&aside, &drive).unwrap();
    found_drive_slowly(&c).await;
    assert_eq!(status.error, None);

    // Back on the same device: what changed goes back, and what's new since stays.
    let holiday = db(&c, "query", json!({"type": "Note", "where": {"title": "Holiday"}})).await;
    db(&c, "delete", json!({"id": holiday["docs"][0]["id"]})).await;
    db(&c, "create", json!({"type": "Note", "data": {"title": "Newest"}})).await;
    let went = call(&c, "restore", json!({"drive": "dir", "name": second.backup.name})).await.unwrap();
    assert_eq!(
        (&went["changed"], &went["brought_back"], &went["deleted"]),
        (&json!(0), &json!(1), &json!(0))
    );

    // The SD card dies. A new device, with a document of its own and no blobs.
    let new = Device::start(&tmp.0.join("new"), &drive, |_, _| {}).await;
    let n = new.client().await;
    db(&n, "create", json!({"type": "Note", "data": {"title": "Its own"}})).await;
    found_drive(&n).await;
    let list: BackupsResult =
        serde_json::from_value(call(&n, "backups", json!({"drive": "dir"})).await.unwrap()).unwrap();
    assert_eq!(list.backups.len(), 2);
    assert_eq!(list.backups[0].name, second.backup.name, "newest first");
    assert!(!list.backups[0].this_device, "the backups are of the old device");
    let bad = call(&n, "restore", json!({"drive": "dir", "name": "../../etc/passwd"})).await.unwrap_err();
    assert_eq!(bad.code(), code::NOT_FOUND);
    let went = call(&n, "restore", json!({"drive": "dir", "name": second.backup.name})).await.unwrap();
    // The vault is here too, locked, and opens with the old device's passphrase.
    assert_eq!(went["passwords"], json!({"brought_back": 0}));
    let vault = passwords(&n, "status", Value::Null).await.unwrap();
    assert_eq!(vault, json!({"set_up": true, "locked": true, "can_reset": false}));
    assert!(passwords(&n, "unlock", json!({"passphrase": "wrong horse"})).await.is_err());
    passwords(&n, "unlock", json!({"passphrase": "correct horse"})).await.unwrap();
    let left = std::fs::read_dir(tmp.0.join("new/passwords")).unwrap().count();
    assert_eq!(left, 1, "only the vault");

    let docs = db(&n, "query", json!({"type": "Note", "order_by": [["title", "asc"]]})).await;
    let docs: Vec<Doc> = serde_json::from_value(docs["docs"].clone()).unwrap();
    let titles: Vec<&Value> = docs.iter().map(|d| &d.data["title"]).collect();
    assert_eq!(titles, [&json!("Holiday"), &json!("Later")]);
    let blob = new.db_dir.join("blobs").join(&hash[..2]).join(&hash[2..]);
    assert_eq!(std::fs::read(&blob).unwrap(), photo);
    assert_eq!(db(&n, "blob_info", json!({"hash": hash})).await["refs"], 1);
    assert!(
        std::fs::read_dir(new.db_dir.join("points"))
            .unwrap()
            .flatten()
            .all(|f| { f.file_name().to_string_lossy().starts_with("points.db") })
    );
    // All of it can be undone.
    call(&n, "undo_go_back", Value::Null).await.unwrap();
    let docs = db(&n, "query", json!({"type": "Note"})).await;
    assert_eq!(docs["docs"].as_array().unwrap().len(), 1);
    assert_eq!(docs["docs"][0]["data"]["title"], "Its own");
}

#[tokio::test]
async fn going_back_to_a_restore_point_and_undoing_it() {
    let dir = std::env::temp_dir().join(format!("backupd-go-back-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let tmp = TempDir(dir);
    let drive = tmp.0.join("drive");
    std::fs::create_dir_all(&drive).unwrap();
    let d = Device::start(&tmp.0.join("device"), &drive, |_, _| {}).await;
    let c = d.client().await;
    let n = async || db(&c, "query", json!({"type": "Note"})).await["docs"][0]["data"]["n"].clone();
    let status = async || -> BackupStatus {
        serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap()
    };

    assert_eq!(call(&c, "undo_go_back", Value::Null).await.unwrap_err().code(), code::NOT_FOUND);
    let note = db(&c, "create", json!({"type": "Note", "data": {"n": 1}})).await;
    let taken = db(&c, "take_restore_point", Value::Null).await["taken"]["taken"].clone();
    db(&c, "update", json!({"id": note["id"], "patch": {"n": 2}})).await;

    let went = call(&c, "go_back", json!({"taken": taken})).await.unwrap();
    assert_eq!(went, json!({"taken": taken, "changed": 1, "brought_back": 0, "deleted": 0}));
    assert_eq!(n().await, 1);
    // Going back again changes nothing, and leaves the first to undo.
    assert_eq!(call(&c, "go_back", json!({"taken": taken})).await.unwrap()["changed"], 0);
    assert_eq!(status().await.went_back.unwrap().changed, 1);

    call(&c, "undo_go_back", Value::Null).await.unwrap();
    assert_eq!(n().await, 2);
    assert_eq!(status().await.went_back, None);
    assert!(call(&c, "undo_go_back", Value::Null).await.is_err(), "once");
}
