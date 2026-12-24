//! The library against a real backup server: the device's photos, PDFs and songs sync,
//! and their files are downloaded when they're asked for.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use backup_server::server::Config;
use backupd::offsite::files;
use backupd::offsite::run::Source;
use backupd::offsite::state::State;
use common::{BackupServer, Device, TempDir, joined, obj, temp};
use serde_json::{Value, json};
use todo_mac::cache::{NoFile, Want};
use todo_mac::core::{Core, MemorySecrets, Secrets, VAULT_SECRET};
use todo_mac::library::{Kind, Next};

const LIBRARY: [&str; 5] = ["Todo", "Image", "Album", "Document", "Track"];

fn jpeg(n: u32, size: usize) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8, 0xff, n as u8];
    bytes.extend((0..size as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8));
    bytes
}

/// The device's files.
struct Shelf {
    blobs: db::Blobs,
    db: PathBuf,
    state: State,
}

impl Shelf {
    fn new(dir: &TempDir) -> Shelf {
        let blobs = db::Blobs::new(dir.0.join("pi-blobs")).unwrap();
        Shelf { blobs, db: dir.0.join("pi.db"), state: State::open(&dir.0.join("pi-offsite.db")).unwrap() }
    }

    fn add(&self, pi: &mut Device, bytes: &[u8]) -> String {
        let (hash, size) = self.blobs.write(&mut &bytes[..], u64::MAX).unwrap();
        pi.store.add_blob(&hash, size).unwrap();
        hash
    }

    /// Send the documents, and what they're made of.
    fn send(&mut self, pi: &mut Device) {
        pi.sync();
        let source = Source { db: &self.db, blobs: self.blobs.dir(), passwords: None };
        files::share(&source, &pi.keys.vault, &pi.keys.client(0), &mut self.state).unwrap();
    }
}

fn add(pi: &mut Device, doc_type: &str, data: Value) -> String {
    pi.store.create(doc_type, &obj(data), "test").unwrap().id
}

fn file(hash: &str) -> Value {
    json!({"$blob": hash})
}

fn quiet() -> impl FnMut(u64, u64) {
    |_, _| {}
}

fn titles(docs: &[protocol::db::Doc], field: &str) -> Vec<String> {
    docs.iter().map(|d| d.data[field].as_str().unwrap().to_owned()).collect()
}

/// Files in the cache.
fn cached(dir: &TempDir) -> usize {
    db::Blobs::new(dir.0.join("cache/blobs")).unwrap().files().unwrap().len()
}

#[test]
fn the_library_syncs_and_a_file_comes_when_its_asked_for() {
    let dir = temp("library");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let mut shelf = Shelf::new(&dir);
    let thumbs = [shelf.add(&mut pi, &jpeg(1, 900)), shelf.add(&mut pi, &jpeg(2, 900))];
    let photo = shelf.add(&mut pi, &jpeg(3, 5000));
    let pdf = shelf.add(&mut pi, b"%PDF-1.7 made up");
    let mut photos = Vec::new();
    for (n, thumb) in thumbs.iter().enumerate() {
        let image = json!({"blob": file(&photo), "type": "image/jpeg", "thumb": file(thumb), "taken": n, "caption": format!("Pier {n}")});
        photos.push(add(&mut pi, "Image", image));
    }
    let album =
        json!({"name": "Coast", "photos": photos.iter().map(|p| json!({"$link": p})).collect::<Vec<_>>()});
    let album = add(&mut pi, "Album", album);
    let lease = json!({"blob": file(&pdf), "type": "application/pdf", "title": "Lease/2026", "outline": []});
    let lease = add(&mut pi, "Document", lease);
    pi.sync();
    mac.sync().unwrap();

    // The newest photo first, but an album in its own order. No outline is sent.
    let all = mac.library(Kind::Photos, None, &Next::new()).unwrap();
    assert_eq!(titles(&all.docs, "caption"), ["Pier 1", "Pier 0"]);
    assert!(all.next.is_none());
    let within = mac.library(Kind::Photos, Some(&album), &Next::new()).unwrap();
    assert_eq!(titles(&within.docs, "caption"), ["Pier 0", "Pier 1"]);
    let every = mac.library(Kind::Everything, None, &Next::new()).unwrap().docs;
    assert_eq!(every.len(), 4);
    assert!(every.iter().all(|d| !d.data.contains_key("outline")));
    // Found by the start of a word; the to-dos aren't in it.
    add(&mut pi, "Todo", json!({"title": "Lease the car", "order": 1}));
    pi.sync();
    mac.sync().unwrap();
    let found = mac.search_library(Kind::Everything, "lea").unwrap();
    assert_eq!(titles(&found, "title"), ["Lease/2026"]);
    assert_eq!(mac.search_library(Kind::Photos, "pier").unwrap().len(), 2);
    assert!(mac.search_library(Kind::Photos, "lease").unwrap().is_empty());

    // The device hasn't sent the files: it says so. Then it has.
    assert_eq!(mac.picture(&thumbs[0], Want::Shown), Err(NoFile::NotSent));
    shelf.send(&mut pi);
    assert_eq!(mac.sync().unwrap().files, 4);
    assert_eq!(cached(&dir), 0, "nothing downloaded until it's asked for");
    let (mime, bytes) = mac.picture(&thumbs[0], Want::Shown).unwrap();
    assert_eq!((mime, bytes), ("image/jpeg", jpeg(1, 900)));
    assert_eq!(cached(&dir), 4, "the rest came in the same pack");
    mac.fetch_picture(&photos[0], &mut quiet()).unwrap();

    // Opened under its own name, which can't lead anywhere else, and read-only.
    let path = mac.file_to_open(&lease, &mut quiet()).unwrap();
    assert_eq!(path.file_name().unwrap(), "Lease 2026.pdf");
    assert!(path.starts_with(dir.0.join("cache/opened")));
    assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.7 made up");
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o444);
    assert!(mac.file_to_open(&album, &mut quiet()).is_err());
    // A PDF isn't served as a picture.
    assert!(mac.picture(&pdf, Want::Shown).is_err());
}

#[test]
fn the_library_is_only_for_looking_at() {
    let dir = temp("read-only");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let id = add(&mut pi, "Album", json!({"name": "Coast", "photos": []}));
    pi.sync();
    mac.sync().unwrap();
    assert!(mac.create("Album", &obj(json!({"name": "Mine", "photos": []}))).is_err());
    assert!(mac.update(&id, &obj(json!({"name": "Mine"}))).is_err());
    assert!(mac.delete(&id).is_err());
    assert_eq!(mac.sync().unwrap().sent, 0);
    // Nor is it among the to-dos and notes.
    assert!(mac.docs().unwrap().is_empty() && mac.notes().unwrap().is_empty());
}

#[test]
fn a_file_that_is_not_what_it_says_is_not_opened() {
    let dir = temp("not-media");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let mut shelf = Shelf::new(&dir);
    let program = shelf.add(&mut pi, b"\xcf\xfa\xed\xfe a program");
    let script = shelf.add(&mut pi, b"#!/bin/sh\necho no");
    let pdf = shelf.add(&mut pi, b"%PDF-1.7 fine");
    let photo = add(&mut pi, "Image", json!({"blob": file(&program), "type": "image/jpeg"}));
    let song = add(&mut pi, "Track", json!({"title": "run.command", "audio": file(&script)}));
    let odd = add(&mut pi, "Track", json!({"title": "Lease", "audio": file(&pdf)}));
    shelf.send(&mut pi);
    mac.sync().unwrap();
    for id in [&photo, &song, &odd] {
        assert!(mac.file_to_open(id, &mut quiet()).is_err());
    }
    assert!(mac.picture(&program, Want::Shown).is_err());
    assert!(mac.picture("../../todo.db", Want::Shown).is_err());
    assert!(!dir.0.join("cache/opened").exists());
}

#[test]
fn two_who_want_one_file_share_a_download_and_todos_sync_meanwhile() {
    let dir = temp("once");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let mut shelf = Shelf::new(&dir);
    // Two parts, of 16 MiB and a little.
    let song: Vec<u8> = [b"fLaC".to_vec(), jpeg(9, 17 << 20)].concat();
    let hash = shelf.add(&mut pi, &song);
    let id = add(&mut pi, "Track", json!({"title": "Long", "audio": file(&hash)}));
    shelf.send(&mut pi);
    mac.sync().unwrap();
    let (told, last) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                let mut progress = |done: u64, total: u64| {
                    assert_eq!(total, song.len() as u64);
                    told.fetch_add(1, Ordering::SeqCst);
                    last.store(done as usize, Ordering::SeqCst);
                    // A download underway doesn't hold up a sync or the lists.
                    mac.library(Kind::Music, None, &Next::new()).unwrap();
                    mac.create("Todo", &obj(json!({"title": "Meanwhile", "order": 1}))).unwrap();
                    assert_eq!(mac.sync().unwrap().sent, 1);
                };
                let path = mac.file_to_open(&id, &mut progress).unwrap();
                assert_eq!(path.file_name().unwrap(), "Long.flac");
            });
        }
    });
    assert_eq!(told.load(Ordering::SeqCst), 2, "each part came once");
    assert_eq!(last.load(Ordering::SeqCst), song.len());
}

/// Another Mac in the vault, whose cache keeps `limit` bytes.
fn small_cache(dir: &Path, limit: u64, pi: &Device) -> Core {
    let secrets = MemorySecrets::default();
    secrets.save(VAULT_SECRET, &pi.keys.to_secret().to_string()).unwrap();
    Core::open(dir, (&dir.join("cache"), limit), Box::new(secrets), true).unwrap()
}

#[test]
fn the_cache_keeps_to_its_size_and_never_drops_what_was_just_asked_for() {
    let dir = temp("limit");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, _mac) = joined(&dir, &server, &LIBRARY);
    let mut shelf = Shelf::new(&dir);
    // Sent one at a time, so each is in a pack of its own.
    let mut photos = Vec::new();
    for n in 0..4 {
        let hash = shelf.add(&mut pi, &jpeg(n, 100_000));
        let id = add(&mut pi, "Image", json!({"blob": file(&hash), "caption": format!("Photo {n}")}));
        shelf.send(&mut pi);
        photos.push((id, hash));
    }
    let home = dir.0.join("small");
    let small = small_cache(&home, 250_000, &pi);
    small.sync().unwrap();
    let blobs = db::Blobs::new(home.join("cache/blobs")).unwrap();
    let here = |n: usize| blobs.path(&photos[n].1).unwrap().exists();
    let get = |n: usize| small.picture(&photos[n].1, Want::Shown).unwrap();
    let opened = small.file_to_open(&photos[1].0, &mut quiet()).unwrap();
    get(0);
    std::thread::sleep(std::time::Duration::from_millis(20));
    get(1);
    std::thread::sleep(std::time::Duration::from_millis(20));
    get(0);
    // 1 was used longest ago, though it came after 0. Its named copy goes too.
    get(2);
    assert_eq!([here(0), here(1), here(2)], [true, false, true]);
    assert!(!opened.exists());
    get(1);
    assert_eq!([here(0), here(1), here(2)], [false, true, true]);

    // One bigger than the whole cache is still there to be used.
    let tiny = small_cache(&dir.0.join("tiny"), 10, &pi);
    tiny.sync().unwrap();
    assert_eq!(tiny.picture(&photos[3].1, Want::Shown).unwrap().1.len(), 100_004);
}

#[test]
fn a_small_file_damaged_by_a_power_cut_is_got_again() {
    let dir = temp("damaged");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let mut shelf = Shelf::new(&dir);
    let hash = shelf.add(&mut pi, &jpeg(1, 500));
    add(&mut pi, "Image", json!({"blob": file(&hash)}));
    shelf.send(&mut pi);
    mac.sync().unwrap();
    mac.picture(&hash, Want::Shown).unwrap();
    let path = db::Blobs::new(dir.0.join("cache/blobs")).unwrap().path(&hash).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, vec![0; 504]).unwrap();
    assert_eq!(mac.picture(&hash, Want::Shown).unwrap().1, jpeg(1, 500));
}

#[test]
fn offline_it_says_so_and_what_was_downloaded_still_opens() {
    let dir = temp("offline");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let mut shelf = Shelf::new(&dir);
    let had = shelf.add(&mut pi, &jpeg(1, 100));
    let had = add(&mut pi, "Image", json!({"blob": file(&had)}));
    shelf.send(&mut pi);
    let not = shelf.add(&mut pi, &jpeg(2, 100));
    let not = add(&mut pi, "Image", json!({"blob": file(&not)}));
    shelf.send(&mut pi);
    mac.sync().unwrap();
    mac.fetch_picture(&had, &mut quiet()).unwrap();
    drop(server);
    assert!(mac.sync().is_err());
    assert_eq!(mac.file_to_open(&had, &mut quiet()).unwrap().file_name().unwrap(), "Photo.jpg");
    let said = mac.fetch_picture(&not, &mut quiet()).unwrap_err();
    assert_eq!(said, NoFile::Offline.to_string());
    // The lists are all there.
    assert_eq!(mac.library(Kind::Photos, None, &Next::new()).unwrap().docs.len(), 2);
}

#[test]
fn an_app_from_before_the_library_gets_what_was_sent_earlier() {
    let dir = temp("before-library");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let mut shelf = Shelf::new(&dir);
    let hash = shelf.add(&mut pi, &jpeg(1, 100));
    add(&mut pi, "Image", json!({"blob": file(&hash)}));
    shelf.send(&mut pi);
    pi.sync();
    let before = json!({"cursor": pi.cursor, "types": ["Todo", "Project", "Area", "TextDocument"]});
    std::fs::write(dir.0.join("mac/sync.json"), before.to_string()).unwrap();
    let last = mac.sync().unwrap();
    assert_eq!((last.changed, last.files), (1, 1));
    assert!(mac.picture(&hash, Want::Shown).is_ok());
    assert_eq!(mac.sync().unwrap().received, 0);
}

#[test]
fn pages_follow_on_without_gaps_or_repeats() {
    let dir = temp("pages");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let hash = "ab".repeat(32);
    pi.store.add_blob(&hash, 9).unwrap();
    for n in 0..150 {
        add(&mut pi, "Image", json!({"blob": file(&hash), "taken": n / 2}));
        add(&mut pi, "Album", json!({"name": format!("Album {n}"), "photos": []}));
    }
    pi.sync();
    mac.sync().unwrap();
    for (kind, n) in [(Kind::Everything, 300), (Kind::Photos, 150)] {
        let (mut ids, mut next) = (Vec::new(), Some(Next::new()));
        while let Some(from) = next {
            let page = mac.library(kind, None, &from).unwrap();
            ids.extend(page.docs.into_iter().map(|d| d.id));
            next = page.next;
        }
        assert_eq!(ids.len(), n);
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }
}

#[test]
fn a_query_reads_the_views_and_nothing_else() {
    let dir = temp("query");
    let server = BackupServer::start(dir.0.join("server"));
    let (mut pi, mac) = joined(&dir, &server, &LIBRARY);
    let hash = "ab".repeat(32);
    pi.store.add_blob(&hash, 9).unwrap();
    for (title, secs) in [("Short", 60), ("Long", 600)] {
        add(&mut pi, "Track", json!({"title": title, "audio": file(&hash), "duration": secs}));
    }
    pi.sync();
    mac.sync().unwrap();
    mac.create("Todo", &obj(json!({"title": "Milk", "order": 1}))).unwrap();

    let found = mac.query("SELECT id, title FROM tracks ORDER BY duration_seconds DESC").unwrap();
    assert_eq!(found.columns, ["id", "title"]);
    assert_eq!(found.rows[0][1], "Long");
    let doc = mac.library_doc(found.rows[0][0].as_str().unwrap()).unwrap().unwrap();
    assert_eq!(doc.data["title"], "Long");
    assert!(mac.library_doc("nothing").unwrap().is_none());
    assert_eq!(mac.query("SELECT title FROM todos").unwrap().rows, [[json!("Milk")]]);

    let views = mac.views().unwrap();
    let names: Vec<&str> = views.iter().map(|v| &*v.name).collect();
    assert_eq!(names, ["tracks", "photos", "albums", "pdfs", "videos", "playlists", "todos", "notes"]);
    assert_eq!(views[2].columns, ["id", "name", "photo_count"]);

    let refused = |sql: &str| mac.query(sql).unwrap_err();
    assert!(refused("SELECT * FROM doc_json").starts_with("There's no view called doc_json."));
    assert!(refused("WITH todos AS (SELECT * FROM documents) SELECT * FROM todos").contains("documents"));
    assert!(refused("SELECT * FROM emails").starts_with("There's no view called emails."));
    assert!(refused("DELETE FROM tracks").contains("only read"));
    assert!(refused("SELECT titel FROM tracks").starts_with("There's no column called titel."));
    assert!(refused("SELECT 1; SELECT 2").contains("One query at a time"));
    assert!(refused("SELECT title FORM tracks WHERE").contains("goes wrong"));
    assert_eq!(refused("-- nothing"), "There's no query there.");
}

/// The query box's examples (src/examples.json) all run.
#[test]
fn the_examples_run() {
    let dir = temp("examples");
    let server = BackupServer::start(dir.0.join("server"));
    let (_pi, mac) = joined(&dir, &server, &LIBRARY);
    mac.create("Todo", &obj(json!({"title": "Done", "order": 1, "completed": now_ms()}))).unwrap();
    let examples: Vec<Value> = serde_json::from_str(include_str!("../../src/examples.json")).unwrap();
    for e in &examples {
        let found =
            mac.query(e["sql"].as_str().unwrap()).unwrap_or_else(|why| panic!("{}: {why}", e["name"]));
        assert_eq!(found.rows.len(), usize::from(e["name"] == "To-dos done this week"));
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// How long the first sync of a full library takes, and what it uses. Not a check:
/// `cargo test --release --test library first_sync -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn first_sync_of_a_full_library() {
    use std::time::Instant;
    let dir = temp("first-sync");
    // The device sends its documents faster than a real server lets one device ask.
    let mut config = Config::new(dir.0.join("server"));
    config.burst = 10_000.0;
    let server = BackupServer::start_with(config);
    let (mut pi, mac) = joined(&dir, &server, &["Image", "Track", "Document"]);
    let mut shelf = Shelf::new(&dir);
    // Thumbnails are about 12 KB each, as JPEGs of 256 pixels are. The photos, songs
    // and PDFs themselves are few, as they'd only show how fast the disk is.
    let whole = [shelf.add(&mut pi, &jpeg(1, 200_000)), shelf.add(&mut pi, b"%PDF-1.7 made up")];
    let mut thumbs = Vec::new();
    for n in 0..3000u32 {
        let mut bytes = jpeg(2, 12_000);
        bytes[8..12].copy_from_slice(&n.to_le_bytes());
        let small = file(&shelf.add(&mut pi, &bytes));
        let (doc_type, data) = match n % 10 {
            0..7 => (
                "Image",
                json!({"blob": file(&whole[0]), "thumb": small, "type": "image/jpeg", "taken": i64::from(n) * 86_400_000, "caption": format!("Photo {n}"), "camera": "Made Up 100", "width": 4032, "height": 3024, "location": {"lat": 1.5, "lon": 2.5}}),
            ),
            7 | 8 => (
                "Track",
                json!({"title": format!("Song {n}"), "artist": format!("Artist {}", n % 90), "album": format!("Album {}", n % 200), "duration": 200, "audio": file(&whole[0]), "artwork": small}),
            ),
            _ => (
                "Document",
                json!({"title": format!("Paper {n}"), "author": "Nobody", "pages": 12, "type": "application/pdf", "blob": file(&whole[1]), "thumbnail": small}),
            ),
        };
        if doc_type == "Image" {
            thumbs.push(data["thumb"]["$blob"].as_str().unwrap().to_owned());
        }
        add(&mut pi, doc_type, data);
    }
    let size = |what: &str| {
        let used = vault_bytes(&dir);
        println!("{what}: {:.1} MB on the server", used as f64 / 1e6);
    };
    let t = Instant::now();
    pi.sync();
    println!("device: documents sent in {:.1?}", t.elapsed());
    size("documents alone");
    let t = Instant::now();
    shelf.send(&mut pi);
    println!("device: files sent in {:.1?}", t.elapsed());
    size("with thumbnails");

    let t = Instant::now();
    let last = mac.sync().unwrap();
    println!("Mac: first sync in {:.1?}: {last:?}", t.elapsed());
    let t = Instant::now();
    mac.sync().unwrap();
    println!("Mac: next sync in {:.1?}", t.elapsed());
    let t = Instant::now();
    let page = mac.library(Kind::Photos, None, &Next::new()).unwrap();
    println!("Mac: first page of photos in {:.1?}", t.elapsed());
    let t = Instant::now();
    mac.library(Kind::Everything, None, &Next::new()).unwrap();
    println!("Mac: first page of everything in {:.1?}", t.elapsed());
    let t = Instant::now();
    std::thread::scope(|s| {
        for d in &page.docs[..60] {
            s.spawn(|| mac.picture(d.data["thumb"]["$blob"].as_str().unwrap(), Want::Shown).unwrap());
        }
    });
    println!("Mac: a screenful (60) of thumbnails in {:.1?}, {} files cached", t.elapsed(), cached(&dir));
    let t = Instant::now();
    for hash in &thumbs {
        mac.picture(hash, Want::Shown).unwrap();
    }
    println!("Mac: every photo's thumbnail in {:.1?}, {} files cached", t.elapsed(), cached(&dir));
    let t = Instant::now();
    mac.search_library(Kind::Everything, "song 1").unwrap();
    println!("Mac: a search in {:.1?}", t.elapsed());
    let database = dir.0.join("mac/todo.db").metadata().unwrap().len();
    println!("Mac: database {:.1} MB", database as f64 / 1e6);
}

/// Bytes the backup server keeps.
fn vault_bytes(dir: &TempDir) -> u64 {
    fn size(dir: &Path) -> u64 {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| if e.path().is_dir() { size(&e.path()) } else { e.metadata().map_or(0, |m| m.len()) })
            .sum()
    }
    size(&dir.0.join("server"))
}
