//! Offsite backup end to end: a real backup server on a local port, and a device (a
//! broker, dbd, secretsd and backupd). Set up with an invite code, back up, back up
//! again (nothing new goes up), change a note (one small piece goes up), then do what a
//! fresh card would with only the recovery code: find the newest backup, and get every
//! document and blob back from it. And a backup cut short carries on where it stopped.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use backup_crypto::{KeyFile, ObjectKind, RecoveryCode, VaultKey, decrypt};
use backup_server::registry::{self, Invite, RegistryFile, Role, Vault};
use backup_server::server::{self, Config, Server};
use backupd::drives::Drives;
use backupd::offsite::client::Client as Http;
use backupd::offsite::format::{At, Manifest, Piece, pack_index};
use bus_client::{CallError, Client, Incoming};
use protocol::backup::{BackupStatus, OffsiteBackedUp, OffsiteSetUp, OffsiteTested, Place, code};
use serde_json::{Value, json};
use tokio::net::UnixListener;

const FAST_KDF: backup_crypto::KdfParams =
    backup_crypto::KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("backupd-offsite-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// A backup server on a free port, run on its own thread.
struct BackupServer {
    url: String,
    data: PathBuf,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl BackupServer {
    fn start(data: PathBuf) -> BackupServer {
        let mut config = Config::new(data.clone());
        config.max_object = 64 << 20;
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

    fn registry(&self) -> RegistryFile {
        RegistryFile::new(&self.data)
    }

    fn vault(&self, quota: u64) -> String {
        let id = registry::new_id();
        self.registry()
            .update(backup_server::now(), |r| {
                r.vaults.insert(id.clone(), Vault { name: "test".into(), quota, created: 0 });
                Ok(())
            })
            .unwrap();
        id
    }

    fn set_quota(&self, vault: &str, quota: u64) {
        self.registry()
            .update(backup_server::now(), |r| {
                r.vaults.get_mut(vault).unwrap().quota = quota;
                Ok(())
            })
            .unwrap();
    }

    fn invite(&self, vault: &str) -> String {
        let code = registry::new_code();
        self.registry()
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

/// A device's services on one broker; returns a client of it and its db directory.
async fn device(dir: &Path, before: impl FnOnce(&mut db::Store, &db::Blobs)) -> (Client, PathBuf) {
    let socket = dir.join("bus.sock");
    let db_dir = dir.join("db");
    std::fs::create_dir_all(&db_dir).unwrap();
    let path = db_dir.join("idealos.db");
    {
        let mut store = db::Store::open(&path).unwrap();
        before(&mut store, &db::Blobs::new(db_dir.join("blobs")).unwrap());
    }
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(protocol::db::SERVICE).await.unwrap();
    tokio::spawn(dbd::serve(bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(protocol::secrets::SERVICE).await.unwrap();
    tokio::spawn(secretsd::serve(bus, secretsd::Store::open_in_memory(&[7; 32]).unwrap()));
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(protocol::backup::SERVICE).await.unwrap();
    let config = backupd::Config {
        db_dir: db_dir.clone(),
        drives: Drives::Dir(dir.join("no-drive")),
        automatic: false,
        state_dir: dir.join("backup"),
        passwords_dir: dir.join("passwords"),
        kdf: FAST_KDF,
        allow_http: true,
    };
    tokio::spawn(backupd::serve(bus, config));
    (Client::connect(&socket).await.unwrap(), db_dir)
}

async fn call(c: &Client, method: &str, params: Value) -> Result<Value, CallError> {
    c.request_timeout(protocol::backup::SERVICE, method, params, std::time::Duration::from_secs(120)).await
}

async fn back_up(c: &Client) -> OffsiteBackedUp {
    serde_json::from_value(call(c, "offsite_back_up", Value::Null).await.unwrap()).unwrap()
}

fn obj(v: Value) -> serde_json::Map<String, Value> {
    v.as_object().unwrap().clone()
}

/// Bytes that don't compress or repeat, `n` of them (xorshift64*).
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(n + 8);
    while out.len() < n {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        out.extend_from_slice(&x.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes());
    }
    out.truncate(n);
    out
}

/// Put a blob in, referred to by a document of `doc_type`; returns its hash.
fn add_blob(store: &mut db::Store, blobs: &db::Blobs, doc_type: &str, data: Value, bytes: &[u8]) -> String {
    let (h, n) = blobs.write(&mut &bytes[..], db::blobs::MAX_BLOB_BYTES).unwrap();
    store.add_blob(&h, n).unwrap();
    let mut data = obj(data);
    data.insert("file".into(), json!({"$blob": h}));
    store.create(doc_type, &data, "test").unwrap();
    h
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn back_up_offsite_then_restore_with_only_the_recovery_code() {
    let tmp = temp("full");
    let server = BackupServer::start(tmp.0.join("server"));
    let vault = server.vault(1 << 30);
    let small = noise(5000, 1);
    let big = noise((16 << 20) + 300_000, 2);
    let attachment = noise(4000, 3);
    let mut hashes = (String::new(), String::new());
    let (c, db_dir) = device(&tmp.0.join("pi"), |store, blobs| {
        store.create("Note", &obj(json!({"title": "Shopping"})), "notes").unwrap();
        hashes.0 = add_blob(store, blobs, "Note", json!({"title": "Scan"}), &small);
        hashes.1 = add_blob(store, blobs, "Note", json!({"title": "Video"}), &big);
        let email = json!({"from": {"address": "a@example.com"}, "date": 1, "subject": "Hello"});
        add_blob(store, blobs, "Email", email, &attachment);
        store.create("ChatAccount", &obj(json!({"service": "imessage", "user": "Mac"})), "chat").unwrap();
    })
    .await;

    // Saved passwords.
    std::fs::create_dir_all(tmp.0.join("pi/passwords")).unwrap();
    let vault_file = tmp.0.join("pi/passwords/vault.db");
    let v = passwordsd::Vault::open(&vault_file, passwordsd::Kdf::TEST).unwrap();
    let bus = Client::connect(tmp.0.join("pi/bus.sock")).await.unwrap();
    bus.claim(protocol::passwords::SERVICE).await.unwrap();
    tokio::spawn(passwordsd::serve(bus, passwordsd::Service::new(v)));
    let passwords = async |method: &str, p: Value| {
        c.request(protocol::passwords::SERVICE, method, p).await.map_err(|e| e.code().to_owned())
    };

    // Not set up yet.
    assert_eq!(call(&c, "offsite_back_up", Value::Null).await.unwrap_err().code(), code::NOT_SET_UP);
    let bad = json!({"server": server.url, "invite": "WRONG-CODE"});
    assert_eq!(call(&c, "offsite_setup", bad).await.unwrap_err().code(), code::REFUSED);
    let setup = json!({"server": server.url, "invite": server.invite(&vault), "name": "pi"});
    let set_up: OffsiteSetUp =
        serde_json::from_value(call(&c, "offsite_setup", setup.clone()).await.unwrap()).unwrap();
    assert!(set_up.advice.contains("password manager"));
    let words = set_up.recovery_code.clone();
    assert_eq!(call(&c, "offsite_setup", setup).await.unwrap_err().code(), code::SET_UP);
    // From now on the recovery code can reset the passphrase of the password vault.
    assert_eq!(passwords("status", Value::Null).await.unwrap()["can_reset"], true);
    passwords("setup", json!({"passphrase": "a forgotten one"})).await.unwrap();
    let reset = json!({"recovery_code": words, "new": "correct horse"});
    passwords("reset_passphrase", reset).await.unwrap();
    // Checking the code: only this vault's passes.
    call(&c, "offsite_check_code", json!({"recovery_code": words})).await.unwrap();
    let other = backup_crypto::RecoveryCode::generate().words().join(" ");
    for wrong in [other.as_str(), "apple"] {
        let e = call(&c, "offsite_check_code", json!({"recovery_code": wrong})).await.unwrap_err();
        assert_eq!(e.code(), code::FAILED);
    }
    assert_eq!(passwords("set_reset_key", json!({"key": "00"})).await.unwrap_err(), "permission_denied");
    let status: BackupStatus =
        serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap();
    assert!(status.offsite.set_up && status.offsite.leave_out_mail);
    assert_eq!(status.offsite.server.as_deref(), Some(server.url.as_str()));

    // As fast as the test can go (the default is 1 MB/s).
    let settings: Value = call(&c, "offsite_settings", json!({"limit": 0})).await.unwrap();
    assert_eq!(settings["limit"], 0);

    // Nothing to test yet.
    assert!(call(&c, "offsite_test", json!({})).await.is_err());

    // The first backup: the notes and their blobs; the email and its attachment stay.
    let first = back_up(&c).await;
    assert_eq!((first.docs, first.blobs, first.left_out_docs), (3, 2, 2), "{first:?}");
    assert!(first.left_out_bytes > 0);
    // One pack (three notes' snapshots, the small blob), the big blob's two parts.
    assert_eq!(first.objects_uploaded, 3, "{first:?}");
    assert!(first.bytes_uploaded > big.len() as u64);
    assert!(first.bytes_total >= (big.len() + small.len()) as u64);

    // Nothing changed: only a manifest goes up.
    let again = back_up(&c).await;
    assert_eq!((again.pieces_uploaded, again.objects_uploaded), (0, 0), "{again:?}");
    assert!(again.bytes_uploaded < 10_000, "{again:?}");

    // An edit: one small piece, one small pack.
    let notes = c.request(protocol::db::SERVICE, "query", json!({"type": "Note"})).await.unwrap();
    let shopping =
        notes["docs"].as_array().unwrap().iter().find(|d| d["data"]["title"] == "Shopping").unwrap();
    let id = shopping["id"].as_str().unwrap().to_owned();
    c.request(protocol::db::SERVICE, "update", json!({"id": id, "patch": {"title": "Shopping: milk"}}))
        .await
        .unwrap();
    let edited = back_up(&c).await;
    assert_eq!((edited.pieces_uploaded, edited.objects_uploaded), (1, 1), "{edited:?}");
    assert!(edited.bytes_uploaded < 20_000, "{edited:?}");
    let status: BackupStatus =
        serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap();
    assert_eq!(status.offsite.last.as_ref(), Some(&edited));
    let place = &status.places[..];
    assert!(
        matches!(place, [p] if p.place == Place::Server && p.good == Some(edited.taken) && p.restored.is_none() && p.problem.is_none()),
        "{place:?}"
    );
    assert_eq!(status.offsite.error, None);

    // A test restores it all beside the live data and finds nothing amiss.
    let scratch = tmp.0.join("pi/backup/restore-test");
    let good: OffsiteTested =
        serde_json::from_value(call(&c, "offsite_test", json!({"keep": true})).await.unwrap()).unwrap();
    assert_eq!((good.name.as_str(), good.docs, good.blobs), (edited.name.as_str(), 3, 2), "{good:?}");
    assert_eq!((good.same, good.problem_count), (3, 0), "{good:?}");
    assert!(good.bytes_downloaded > big.len() as u64);
    let file = |dir: &Path, h: &str| std::fs::read(dir.join("blobs").join(&h[..2]).join(&h[2..])).unwrap();
    assert!(file(&scratch, &hashes.1) == file(&db_dir, &hashes.1), "the big blob, byte for byte");
    {
        let back = db::Store::open(&scratch.join("moxon.db")).unwrap();
        assert_eq!(back.get(&id).unwrap().data["title"], "Shopping: milk");
        assert!(back.query(&protocol::db::Query::all("Email")).unwrap().is_empty());
        let sealed = passwordsd::backup::from_file(&scratch.join("passwords.json")).unwrap();
        let mut vault = passwordsd::Vault::open_in_memory(passwordsd::Kdf::TEST).unwrap();
        vault.restore(&sealed).unwrap();
        vault.unlock("correct horse").unwrap();
    }
    // An edit since the backup isn't a fault, and the scratch copy goes after.
    c.request(protocol::db::SERVICE, "update", json!({"id": id, "patch": {"title": "Shopping: eggs"}}))
        .await
        .unwrap();
    let moved: OffsiteTested =
        serde_json::from_value(call(&c, "offsite_test", json!({})).await.unwrap()).unwrap();
    assert_eq!((moved.same, moved.changed_since, moved.problem_count), (2, 1, 0), "{moved:?}");
    assert!(!scratch.exists());
    let status: BackupStatus =
        serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap();
    assert_eq!(status.places[0].restored, Some(moved.tested));
    assert_eq!((status.offsite.last_test, status.offsite.testing), (Some(moved), None));

    // A fresh card: only the words (as typed) and the server's address.
    let restored = tokio::task::spawn_blocking({
        let url = server.url.clone();
        move || restore(&url, &words)
    })
    .await
    .unwrap();
    assert_eq!(restored.manifest.device.len(), 16);
    let titles: Vec<String> = restored.docs.iter().map(|(_, json)| json.clone()).collect();
    assert!(titles.iter().any(|t| t.contains("Shopping: milk")), "{titles:?}");
    assert!(!titles.iter().any(|t| t.contains("Hello")), "the email was left out");
    assert_eq!(restored.docs.len(), 3);
    assert!(restored.blobs.iter().any(|(h, b)| *h == hashes.0 && *b == small));
    assert!(restored.blobs.iter().any(|(h, b)| *h == hashes.1 && *b == big));
    assert_eq!(restored.blobs.len(), 2);

    // Mail in: the next backup takes the email and its attachment too, but never chat.
    call(&c, "offsite_settings", json!({"leave_out_mail": false})).await.unwrap();
    let with_mail = back_up(&c).await;
    assert_eq!((with_mail.docs, with_mail.blobs, with_mail.left_out_docs), (4, 3, 1), "{with_mail:?}");

    // A backup doesn't wait for a test under way: the test gives way to it.
    let once_testing = async {
        loop {
            let status = call(&c, "status", Value::Null).await.unwrap();
            if !status["offsite"]["testing"].is_null() {
                return call(&c, "offsite_back_up", Value::Null).await;
            }
            tokio::task::yield_now().await;
        }
    };
    let (tested, backed_up) = tokio::join!(call(&c, "offsite_test", json!({})), once_testing);
    backed_up.unwrap();
    let stopped = tested.unwrap_err().to_string();
    assert!(stopped.contains("stopped for a backup"), "{stopped}");
}

/// What a fresh card gets back: the newest manifest, each document's Loro state (as
/// JSON) and each blob.
struct Restored {
    manifest: Manifest,
    docs: Vec<(String, String)>,
    blobs: Vec<(String, Vec<u8>)>,
}

/// Restore as #146 will, with nothing but the recovery code and the server.
fn restore(url: &str, words: &str) -> Restored {
    let code = RecoveryCode::parse(words).unwrap();
    let http = Http::new(url, code.signing_key(), 0);
    let key_file = http.get("manifests", &code.key_file_name(), 1 << 20).unwrap().unwrap();
    let vault = KeyFile::from_json(&key_file).unwrap().open(&code).unwrap();
    let newest = http
        .list("manifests")
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .filter(|n| n.starts_with("snapshot-"))
        .max_by_key(|n| n.rsplit('-').next().unwrap().parse::<i64>().unwrap())
        .unwrap();
    let sealed = http.get("manifests", &newest, 64 << 20).unwrap().unwrap();
    let manifest: Manifest =
        serde_json::from_slice(&open(&vault, ObjectKind::Manifest, &newest, &sealed)).unwrap();
    let mut packs = std::collections::HashMap::new();
    let mut fetch = |piece: &Piece| -> Vec<u8> {
        let bytes = match &piece.at {
            At::Packed { pack, offset } => {
                let name = &manifest.packs[*pack as usize];
                let pack = packs.entry(name.clone()).or_insert_with(|| {
                    let sealed = http.get("objects", name, 64 << 20).unwrap().unwrap();
                    let plain = open(&vault, ObjectKind::Pack, name, &sealed);
                    pack_index(&plain).unwrap();
                    plain
                });
                pack[*offset as usize..(*offset + piece.len) as usize].to_vec()
            }
            At::Alone { object } => {
                let sealed = http.get("objects", object, 64 << 20).unwrap().unwrap();
                open(&vault, ObjectKind::Blob, object, &sealed)
            }
        };
        assert_eq!(protocol::sha256::hex(&bytes), piece.sha256, "a piece came back changed");
        bytes
    };
    let docs = manifest
        .docs
        .iter()
        .map(|d| {
            let parts: Vec<Vec<u8>> = d.pieces.iter().map(&mut fetch).collect();
            let doc = loro::LoroDoc::new();
            doc.import_batch(&parts).unwrap();
            (d.id.clone(), format!("{:?}", doc.get_deep_value()))
        })
        .collect();
    let blobs = manifest
        .blobs
        .iter()
        .map(|b| (b.hash.clone(), b.pieces.iter().flat_map(&mut fetch).collect::<Vec<u8>>()))
        .collect();
    Restored { manifest, docs, blobs }
}

fn open(vault: &VaultKey, kind: ObjectKind, name: &str, sealed: &[u8]) -> Vec<u8> {
    let mut plain = Vec::new();
    decrypt(vault, kind, name, sealed, &mut plain).unwrap();
    plain
}

#[test]
fn a_backup_cut_short_carries_on_where_it_stopped() {
    use backupd::offsite::run::{Source, Target, back_up};
    use backupd::offsite::{Error, set_up, state::State};

    let tmp = temp("resume");
    let server = BackupServer::start(tmp.0.join("server"));
    let db_dir = tmp.0.join("db");
    std::fs::create_dir_all(&db_dir).unwrap();
    let mut store = db::Store::open(&db_dir.join("idealos.db")).unwrap();
    let blobs = db::Blobs::new(db_dir.join("blobs")).unwrap();
    let video = noise((40 << 20) + 5, 9);
    add_blob(&mut store, &blobs, "Note", json!({"title": "Video"}), &video);
    // Room for the key file and two of the three parts, not the third or the manifest.
    let vault = server.vault(36 << 20);
    let (keys, _code) = set_up(&server.url, &server.invite(&vault), "pi", FAST_KDF, true).unwrap();
    let client = keys.client(0);
    let mut state = State::open(&tmp.0.join("offsite.db")).unwrap();
    let source = Source { db: &db_dir.join("idealos.db"), blobs: &db_dir.join("blobs"), passwords: None };
    let target = Target { vault: &keys.vault, client: &client, left_out: &[] };
    let spool = tmp.0.join("spool");

    let cut = back_up(&source, &target, &mut state, &spool, 1, &mut |_, _| {}).unwrap_err();
    assert!(matches!(cut, Error::Full(_)), "{cut:?}");
    // Sent straight to the server, the refusal comes before the body (Expect:
    // 100-continue), not as a connection cut off mid-upload.
    let over = client.put("objects", &"a".repeat(64), &vec![0u8; 20 << 20]);
    assert!(matches!(over, Err(Error::Full(_))), "{over:?}");
    assert!(
        Http::new(&server.url, keys.signing.clone(), 0).list("manifests").unwrap().len() == 1,
        "only the key file"
    );

    // More room: the next backup sends only what didn't get there.
    server.set_quota(&vault, 1 << 30);
    let report = back_up(&source, &target, &mut state, &spool, 2, &mut |_, _| {}).unwrap();
    assert_eq!(report.objects_uploaded, 1, "the last part: {report:?}");
    assert!(report.bytes_uploaded < (20 << 20), "{report:?}");
    assert!(!spool.exists());

    // The record lost (or the server pruned): a check against the server finds
    // what's gone, and it goes up again.
    let gone = std::fs::read_dir(server.data.join("vaults").join(&vault).join("objects"))
        .unwrap()
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
        .find(|f| std::fs::metadata(f.path()).unwrap().len() < (1 << 20))
        .unwrap();
    std::fs::remove_file(gone.path()).unwrap();
    assert_eq!(backupd::offsite::run::verify(&client, &mut state).unwrap(), 1, "the pack's one piece");
    let report = back_up(&source, &target, &mut state, &spool, 3, &mut |_, _| {}).unwrap();
    assert_eq!(report.objects_uploaded, 1, "{report:?}");
}

#[test]
fn a_test_checks_files_without_writing_them() {
    use backupd::offsite::restore::{Check, Files, newest, restore};
    use backupd::offsite::run::{Source, Target, back_up};
    use backupd::offsite::{Error, set_up, state::State};

    let tmp = temp("checked");
    let server = BackupServer::start(tmp.0.join("server"));
    let db_dir = tmp.0.join("db");
    std::fs::create_dir_all(&db_dir).unwrap();
    let mut store = db::Store::open(&db_dir.join("idealos.db")).unwrap();
    let blobs = db::Blobs::new(db_dir.join("blobs")).unwrap();
    // Several packs of small files, with documents among them, and one file in parts.
    let mut bytes = 0;
    for i in 0..24 {
        let photo = noise(900 << 10, 100 + i);
        bytes += photo.len() as u64;
        add_blob(&mut store, &blobs, "Note", json!({"title": format!("Photo {i}")}), &photo);
    }
    let film = noise((17 << 20) + 5, 9);
    bytes += film.len() as u64;
    add_blob(&mut store, &blobs, "Note", json!({"title": "Film"}), &film);
    let device = format!("{:016x}", store.peer());
    let vault = server.vault(1 << 30);
    let (keys, _code) = set_up(&server.url, &server.invite(&vault), "pi", FAST_KDF, true).unwrap();
    let client = keys.client(0);
    let mut state = State::open(&tmp.0.join("offsite.db")).unwrap();
    let live = Source { db: &db_dir.join("idealos.db"), blobs: &db_dir.join("blobs"), passwords: None };
    let target = Target { vault: &keys.vault, client: &client, left_out: &[] };
    back_up(&live, &target, &mut state, &tmp.0.join("spool"), 1000, &mut |_, _| {}).unwrap();
    let name = newest(&client, &device).unwrap().unwrap();

    let bring = |to: &str, mut files: Files, progress: &mut dyn FnMut(u64, u64)| {
        let dir = tmp.0.join(to);
        restore(&keys.vault, &client, &name, &dir, &mut files, progress).map(|r| (dir, r))
    };
    // Stopped halfway, then carried on: what was checked isn't downloaded again.
    let stop = AtomicBool::new(false);
    let mut record = State::open(&tmp.0.join("record.db")).unwrap();
    let cut = bring(
        "cut",
        Files::Check(Check { state: &mut record, now: 10, since: 0, stop: &stop }),
        &mut |done, _| stop.store(done > bytes / 2, Ordering::Relaxed),
    );
    assert!(matches!(&cut, Err(Error::Local(why)) if why.contains("stopped for a backup")));
    let halfway = record.tested(0).unwrap().len();
    assert!((1..25).contains(&halfway), "{halfway} of 25");
    let stop = AtomicBool::new(false);
    fn check_at_20<'a>(state: &'a mut State, stop: &'a AtomicBool) -> Files<'a> {
        Files::Check(Check { state, now: 20, since: 5, stop })
    }
    let (_, rest) = bring("rest", check_at_20(&mut record, &stop), &mut |_, _| {}).unwrap();
    assert_eq!((rest.manifest.blobs.len(), rest.refused.len()), (25, 0));
    assert_eq!(record.tested(0).unwrap().len(), 25);
    // Checked too long ago: all of it comes again.
    assert_eq!(record.tested(20).unwrap().len(), 0);
    let (dir, checked) = bring("checked", check_at_20(&mut record, &stop), &mut |_, _| {}).unwrap();
    assert!(
        rest.downloaded + (8 << 20) < checked.downloaded,
        "{} of {}",
        rest.downloaded,
        checked.downloaded
    );
    assert!(checked.manifest.packs.len() > 2, "{} packs", checked.manifest.packs.len());
    assert_eq!((checked.manifest.docs.len(), checked.refused.len()), (25, 0));
    assert!(checked.downloaded > bytes, "every file came");
    assert!(checked.downloaded < bytes + (4 << 20), "and once: {} of {bytes}", checked.downloaded);
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.file_name()).collect();
    assert!(left.iter().all(|f| f.to_string_lossy().starts_with("moxon.db")), "{left:?}");

    let (dir, kept) = bring("kept", Files::Keep, &mut |_, _| {}).unwrap();
    assert_eq!(kept.downloaded, checked.downloaded);
    let written = db::Blobs::new(dir.join("blobs")).unwrap();
    for b in &kept.manifest.blobs {
        assert_eq!(std::fs::metadata(written.path(&b.hash).unwrap()).unwrap().len(), b.size);
    }

    // A file that isn't on the server any more is found, though none are kept.
    let objects = server.data.join("vaults").join(&vault).join("objects");
    let part = std::fs::read_dir(objects)
        .unwrap()
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
        .max_by_key(|f| f.metadata().unwrap().len())
        .unwrap();
    std::fs::remove_file(part.path()).unwrap();
    record.forget_tested().unwrap();
    assert!(matches!(
        bring("gone", check_at_20(&mut record, &stop), &mut |_, _| {}),
        Err(Error::Damaged { .. })
    ));
}

#[test]
fn a_backup_damaged_on_the_server_fails_its_test() {
    use backupd::offsite::restore::{Check, Files, Scratch, newest, test};
    use backupd::offsite::run::{Source, Target, back_up};
    use backupd::offsite::{Error, set_up, state::State};

    let tmp = temp("damaged");
    let server = BackupServer::start(tmp.0.join("server"));
    let db_dir = tmp.0.join("db");
    std::fs::create_dir_all(&db_dir).unwrap();
    let mut store = db::Store::open(&db_dir.join("idealos.db")).unwrap();
    store.create("Note", &obj(json!({"title": "Shopping"})), "notes").unwrap();
    let device = format!("{:016x}", store.peer());
    let vault = server.vault(1 << 30);
    let (keys, _code) = set_up(&server.url, &server.invite(&vault), "pi", FAST_KDF, true).unwrap();
    let client = keys.client(0);
    let mut state = State::open(&tmp.0.join("offsite.db")).unwrap();
    let live = Source { db: &db_dir.join("idealos.db"), blobs: &db_dir.join("blobs"), passwords: None };
    let target = Target { vault: &keys.vault, client: &client, left_out: &[] };
    // Two backups: the newer one counts, and another device's never does.
    for taken in [999, 1000] {
        back_up(&live, &target, &mut state, &tmp.0.join("spool"), taken, &mut |_, _| {}).unwrap();
    }
    assert_eq!(newest(&client, &device).unwrap(), Some(format!("snapshot-{device}-1000")));
    assert_eq!(newest(&client, "0123456789abcdef").unwrap(), None);

    let dir = tmp.0.join("scratch");
    let stop = AtomicBool::new(false);
    let run = || {
        let mut record = State::open(&tmp.0.join("record.db")).unwrap();
        let files = Files::Check(Check { state: &mut record, now: 2000, since: 0, stop: &stop });
        let scratch = Scratch { dir: &dir, files };
        test(&keys.vault, &client, &device, &live, scratch, 2000, &mut |_, _| {})
    };
    assert_eq!(run().unwrap().0.problem_count, 0);

    // One byte of the pack changed on the server's disk, then the pack gone.
    let pack = std::fs::read_dir(server.data.join("vaults").join(&vault).join("objects"))
        .unwrap()
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
        .next()
        .unwrap()
        .path();
    let mut bytes = std::fs::read(&pack).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::remove_file(&pack).unwrap();
    std::fs::write(&pack, &bytes).unwrap();
    let bad = run().unwrap().0;
    assert_eq!((bad.problem_count, bad.taken), (1, 1000), "{bad:?}");
    assert!(bad.problems[0].contains("didn't decrypt"), "{bad:?}");
    // A backup reads some of what's there back, and finds it out too. The next sends
    // that again (in another pack, with the new note).
    store.create("Note", &obj(json!({"title": "Later"})), "notes").unwrap();
    let mut again = |now| back_up(&live, &target, &mut state, &tmp.0.join("spool"), now, &mut |_, _| {});
    let found = again(1500).unwrap_err();
    assert!(
        matches!(&found, Error::Damaged { why, .. } if why.contains("reading some of the backup back")),
        "{found:?}"
    );
    assert_eq!(again(1600).unwrap().pieces_uploaded, 1, "under another name: the server has the old one");
    assert_eq!(run().unwrap().0.problem_count, 0, "whole again");
    // Objects gone altogether.
    std::fs::remove_dir_all(server.data.join("vaults").join(&vault).join("objects")).unwrap();
    let bad = run().unwrap().0;
    assert!(bad.problem_count == 1 && bad.problems[0].contains("isn't on the server"), "{bad:?}");
    assert!(!dir.exists(), "a failed test leaves nothing behind");
}

/// How long the sync test waits for a round before calling it stuck.
const ROUND_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// A round of sync, waiting out one already running, up to [`ROUND_LIMIT`].
async fn sync_now(c: &Client) -> protocol::backup::SyncRun {
    let until = tokio::time::Instant::now() + ROUND_LIMIT;
    loop {
        match call(c, "sync_now", Value::Null).await {
            Ok(v) => return serde_json::from_value(v).unwrap(),
            Err(e) if e.code() == code::BUSY && tokio::time::Instant::now() < until => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await
            }
            Err(e) => panic!("sync_now: {e}"),
        }
    }
}

/// Wait for the round that turning sync on starts in the background, so it can't
/// run later and take a change the test's own round should have sent.
async fn first_round_done(c: &Client) {
    let until = tokio::time::Instant::now() + ROUND_LIMIT;
    loop {
        let status: BackupStatus =
            serde_json::from_value(call(c, "status", Value::Null).await.unwrap()).unwrap();
        let y = &status.sync;
        if !y.busy && (y.last.is_some() || y.error.is_some()) {
            assert!(y.error.is_none(), "the first round failed: {:?}", y.error);
            return;
        }
        assert!(tokio::time::Instant::now() < until, "the first round didn't finish: {y:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

async fn db_call(c: &Client, method: &str, params: Value) -> Value {
    c.request(protocol::db::SERVICE, method, params).await.unwrap()
}

/// Two devices in one vault: the Pi sets offsite backup up, the Mac joins with the
/// Pi's recovery code and an invite of its own, and then to-dos sync both ways.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_device_joins_with_the_recovery_code_and_todos_sync() {
    // A stuck round fails the test rather than hanging CI.
    tokio::time::timeout(std::time::Duration::from_secs(300), two_devices_sync())
        .await
        .expect("the two-device sync test took over 5 minutes");
}

async fn two_devices_sync() {
    let tmp = temp("sync");
    let server = BackupServer::start(tmp.0.join("server"));
    let vault = server.vault(1 << 30);
    let (pi, _) = device(&tmp.0.join("pi"), |_, _| {}).await;
    let (mac, _) = device(&tmp.0.join("mac"), |_, _| {}).await;

    // Sync needs offsite backup set up first.
    let on = json!({"on": true, "types": ["Todo"]});
    assert_eq!(call(&pi, "sync_settings", on.clone()).await.unwrap_err().code(), code::NOT_SET_UP);
    let setup = json!({"server": server.url, "invite": server.invite(&vault), "name": "pi"});
    let set_up: OffsiteSetUp =
        serde_json::from_value(call(&pi, "offsite_setup", setup).await.unwrap()).unwrap();

    // Another vault's code (or a mistyped one) doesn't open this vault's key.
    let wrong = RecoveryCode::generate().display();
    let join =
        json!({"server": server.url, "invite": server.invite(&vault), "name": "mac", "recovery_code": wrong});
    assert_eq!(call(&mac, "offsite_setup", join).await.unwrap_err().code(), code::FAILED);
    let join = json!({"server": server.url, "invite": server.invite(&vault), "name": "mac",
                      "recovery_code": set_up.recovery_code});
    call(&mac, "offsite_setup", join).await.unwrap();

    // Both know each other by the same key, which only computersd is given.
    let mut keys = Vec::new();
    for (dir, c) in [("pi", &pi), ("mac", &mac)] {
        assert_eq!(call(c, "computers_key", Value::Null).await.unwrap_err().code(), "permission_denied");
        let computers = Client::connect(tmp.0.join(dir).join("bus.sock")).await.unwrap();
        computers.claim(protocol::computers::SERVICE).await.unwrap();
        keys.push(call(&computers, "computers_key", Value::Null).await.unwrap());
    }
    assert_eq!(keys[0]["key"].as_str().unwrap().len(), 64);
    assert_eq!(keys[0], keys[1]);

    for c in [&pi, &mac] {
        let status = call(c, "sync_settings", on.clone()).await.unwrap();
        assert_eq!((status["on"].clone(), status["types"].clone()), (json!(true), json!(["Todo"])));
        first_round_done(c).await;
    }
    let todo = db_call(&pi, "create", json!({"type": "Todo", "data": {"title": "Buy milk"}})).await;
    db_call(&pi, "create", json!({"type": "Note", "data": {"title": "stays on the Pi"}})).await;
    assert_eq!(sync_now(&pi).await.sent, 1);
    let got = sync_now(&mac).await;
    assert_eq!((got.received, got.changed, got.skipped), (1, 1, 0));
    let there = db_call(&mac, "get", json!({"id": todo["id"]})).await;
    assert_eq!(there["data"], json!({"title": "Buy milk"}));
    let notes = db_call(&mac, "query", json!({"type": "Note"})).await;
    assert_eq!(notes["docs"], json!([]));

    // Done on the Mac: done on the Pi.
    db_call(&mac, "update", json!({"id": todo["id"], "patch": {"done": true}})).await;
    sync_now(&mac).await;
    assert_eq!(sync_now(&pi).await.changed, 1);
    let back = db_call(&pi, "get", json!({"id": todo["id"]})).await;
    assert_eq!(back["data"], json!({"title": "Buy milk", "done": true}));

    // The status shows the last round.
    let status: BackupStatus =
        serde_json::from_value(call(&pi, "status", Value::Null).await.unwrap()).unwrap();
    assert!(status.sync.on && status.sync.error.is_none(), "{:?}", status.sync);
    assert_eq!(status.sync.last.map(|r| r.changed), Some(1));

    // A type the Mac starts syncing later: what the Pi sent before comes too.
    let more = json!({"types": ["Todo", "TextDocument"]});
    call(&pi, "sync_settings", more.clone()).await.unwrap();
    let doc = json!({"type": "TextDocument", "data": {"title": "Trip", "body": "pack"}});
    let doc = db_call(&pi, "create", doc).await;
    sync_now(&pi).await;
    sync_now(&mac).await;
    let missing = json!({"type": "TextDocument"});
    assert_eq!(db_call(&mac, "query", missing).await["docs"], json!([]));
    call(&mac, "sync_settings", more).await.unwrap();
    sync_now(&mac).await;
    let there = db_call(&mac, "get", json!({"id": doc["id"]})).await;
    assert_eq!(there["data"], json!({"title": "Trip", "body": "pack"}));
}

/// A stand-in for importd on the broker in `dir`: it answers each `import_file` with
/// the next of `answers`, and keeps the names and contents of what it was sent.
async fn import_stand_in(dir: &Path, answers: Vec<Result<Value, &'static str>>) -> Arc<Mutex<Vec<Imported>>> {
    let c = Client::connect(dir.join("bus.sock")).await.unwrap();
    c.claim(protocol::import::SERVICE).await.unwrap();
    let mut requests = c.take_requests().unwrap();
    let imported = Arc::new(Mutex::new(Vec::new()));
    let heard = imported.clone();
    tokio::spawn(async move {
        let mut answers = answers.into_iter();
        while let Some(incoming) = requests.next().await {
            let Incoming::Request { id, method, params, fds, .. } = incoming else { continue };
            assert_eq!(method, "import_file");
            let mut bytes = Vec::new();
            let mut file = std::fs::File::from(fds.into_iter().next().unwrap());
            std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
            let name = params["name"].as_str().unwrap().to_owned();
            heard.lock().unwrap().push((name, params["from"].as_str().unwrap().to_owned(), bytes));
            let answer =
                answers.next().unwrap().map_err(|code| bus_client::service::error(code, "it said why"));
            c.respond(id, answer).await.unwrap();
        }
    });
    imported
}

type Imported = (String, String, Vec<u8>);

/// Files added on the Mac arrive on the Pi: it downloads and imports them, and the Mac
/// hears of it. One it can't import says why; one that comes while an import runs waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_sent_from_the_mac_are_imported_on_the_pi() {
    tokio::time::timeout(std::time::Duration::from_secs(300), files_are_sent())
        .await
        .expect("sending files took over 5 minutes");
}

async fn files_are_sent() {
    let tmp = temp("sent");
    let server = BackupServer::start(tmp.0.join("server"));
    let vault = server.vault(1 << 30);
    // More than one part (16 MiB), so it's put together again.
    let video = noise(17 << 20, 3);
    let sent = json!({"name": "trip.mov", "from": "Josh's Mac"});
    let (pi, _) = device(&tmp.0.join("pi"), |_, _| {}).await;
    let (mac, _) = device(&tmp.0.join("mac"), |store, blobs| {
        for (name, bytes) in [("a.pdf", &b"%PDF"[..]), ("trip.mov", &video), ("b.zip", b"PK")] {
            let (blob, size) = blobs.write(&mut &bytes[..], u64::MAX).unwrap();
            store.add_blob(&blob, size).unwrap();
            let mut data = obj(sent.clone());
            data.insert("name".into(), json!(name));
            data.insert("blob".into(), json!({"$blob": blob}));
            store.create("SentFile", &data, "companion").unwrap();
        }
    })
    .await;
    let done = || Ok(json!({"doc": "x"}));
    // Whichever file comes first is refused, and the next has to wait once.
    let answers = vec![Err("bad_request"), Err("busy"), done(), done()];
    let imported = import_stand_in(&tmp.0.join("pi"), answers).await;

    let setup = json!({"server": server.url, "invite": server.invite(&vault), "name": "pi"});
    let set_up: OffsiteSetUp =
        serde_json::from_value(call(&pi, "offsite_setup", setup).await.unwrap()).unwrap();
    let join = json!({"server": server.url, "invite": server.invite(&vault), "name": "mac",
                      "recovery_code": set_up.recovery_code});
    call(&mac, "offsite_setup", join).await.unwrap();
    call(&mac, "offsite_settings", json!({"limit": 0})).await.unwrap();
    for c in [&mac, &pi] {
        call(c, "sync_settings", json!({"on": true, "types": ["SentFile"]})).await.unwrap();
        first_round_done(c).await;
    }

    // Rounds go on, as they do each minute, until only the refused file is left.
    let left = async |c: &Client| {
        sync_now(c).await;
        let docs = db_call(c, "query", json!({"type": "SentFile"})).await["docs"].clone();
        docs.as_array().unwrap().iter().map(|d| d["data"].clone()).collect::<Vec<_>>()
    };
    let until = tokio::time::Instant::now() + 2 * ROUND_LIMIT;
    let on_the_mac = loop {
        left(&pi).await;
        let on_the_mac = left(&mac).await;
        if on_the_mac.len() == 1 {
            break on_the_mac;
        }
        assert!(tokio::time::Instant::now() < until, "still there: {on_the_mac:?}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    };
    let imported = imported.lock().unwrap().clone();
    let named: Vec<&str> = imported.iter().map(|i| &*i.0).collect();
    let refused = named[0];
    assert_eq!((&on_the_mac[0]["name"], &on_the_mac[0]["error"]), (&json!(refused), &json!("it said why")));
    // The one that found importd busy came again, and the refused one didn't.
    assert_eq!(named.len(), 4, "{named:?}");
    assert_eq!(named.iter().filter(|n| **n == refused).count(), 1);
    assert_eq!(named.iter().filter(|n| **n == named[1]).count(), 2);
    let (_, from, bytes) = imported.iter().find(|i| i.0 == "trip.mov").unwrap();
    assert_eq!(from, "Josh's Mac");
    assert!(*bytes == video, "the video came whole");

    // Nothing is left of the downloads once there's nothing to do.
    sync_now(&pi).await;
    let dir = tmp.0.join("pi/backup/incoming");
    let until = tokio::time::Instant::now() + ROUND_LIMIT;
    while dir.exists() {
        assert!(tokio::time::Instant::now() < until, "the downloads were kept");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// A stand-in for the service `name`, answering every request with `answer`.
async fn stand_in(socket: &Path, name: &str, answer: Value) {
    let c = Client::connect(socket).await.unwrap();
    c.claim(name).await.unwrap();
    let mut requests = c.take_requests().unwrap();
    tokio::spawn(async move {
        while let Some(incoming) = requests.next().await {
            if let Incoming::Request { id, .. } = incoming {
                c.respond(id, Ok(answer.clone())).await.unwrap();
            }
        }
    });
}

/// session starts every service at once, so backupd can be up before secretsd and dbd.
/// It once took that for offsite backup not being set up, and didn't sync until it was
/// restarted (#1563).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn started_before_secrets_and_db_it_finds_them_later() {
    let tmp = temp("early");
    let socket = tmp.0.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(protocol::backup::SERVICE).await.unwrap();
    let config = backupd::Config {
        db_dir: tmp.0.join("db"),
        drives: Drives::Dir(tmp.0.join("no-drive")),
        automatic: false,
        state_dir: tmp.0.join("backup"),
        passwords_dir: tmp.0.join("passwords"),
        kdf: FAST_KDF,
        allow_http: true,
    };
    tokio::spawn(backupd::serve(bus, config));
    let c = Client::connect(&socket).await.unwrap();
    let status = async || -> BackupStatus {
        serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap()
    };
    // It answers without them, and says what's wrong.
    let early = status().await;
    assert!(!early.offsite.set_up && early.offsite.error.is_some(), "{early:?}");

    let keys = json!({
        "server": "http://127.0.0.1:9",
        "signing_key": "07".repeat(32),
        "vault_key": "09".repeat(32),
    });
    stand_in(&socket, protocol::secrets::SERVICE, json!({"value": keys.to_string()})).await;
    stand_in(&socket, protocol::db::SERVICE, json!({"types": ["Todo"]})).await;
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let now = status().await;
        if now.offsite.set_up && now.sync.types == ["Todo"] {
            assert_eq!(now.offsite.error, None);
            break;
        }
        assert!(tokio::time::Instant::now() < until, "still not loaded: {now:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}
