//! importd with dbd and secretsd on a real broker, a folder standing in for a
//! share: browse it, import text, a picture, music, PDFs and a file it doesn't
//! import, then import again and find nothing new.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bus_client::{CallError, Client};
use protocol::db::Doc;
use protocol::import::{BrowseResult, ImportStatus, Kind, code};
use serde_json::{Value, json};
use tokio::net::UnixListener;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A broker, dbd, secretsd, videod (its decoder a stand-in) and importd
/// allowing folders under `files`.
async fn start(dir: &Path, files: &Path) -> Client {
    start_with(dir, files, env!("CARGO_BIN_EXE_import-reader").into()).await
}

/// The same, with `reader` reading music and pictures.
async fn start_with(dir: &Path, files: &Path, reader: PathBuf) -> Client {
    start_full(dir, files, reader, None).await
}

/// The same, looking album covers up at `covers`.
async fn start_full(dir: &Path, files: &Path, reader: PathBuf, covers: Option<String>) -> Client {
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let path = dir.join("moxon.db");
    let db_bus = Client::connect(&socket).await.unwrap();
    db_bus.claim(protocol::db::SERVICE).await.unwrap();
    tokio::spawn(dbd::serve(db_bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
    let secrets_bus = Client::connect(&socket).await.unwrap();
    secrets_bus.claim(protocol::secrets::SERVICE).await.unwrap();
    tokio::spawn(secretsd::serve(secrets_bus, secretsd::Store::open_in_memory(&[7; 32]).unwrap()));
    let video_bus = Client::connect(&socket).await.unwrap();
    video_bus.claim(protocol::video::SERVICE).await.unwrap();
    let video = videod::Config {
        make_source: videod::source::fake::make(4),
        make_encoder: videod::recode::fake::make(),
        scratch: dir.join("video"),
        ..videod::Config::device()
    };
    tokio::spawn(videod::serve(video_bus, video));
    let import_bus = Client::connect(&socket).await.unwrap();
    import_bus.claim(protocol::import::SERVICE).await.unwrap();
    // The stand-in for iTunes stands in for the archive too.
    let archive = covers.as_ref().map(|c| {
        let base = c.trim_end_matches("/search");
        importd::covers::Archive { search: format!("{base}/archive"), art: format!("{base}/art") }
    });
    let config = importd::Config {
        archive,
        mounts: dir.join("mounts"),
        drives: drives::Drives::Dir(files.join("drive")),
        dir_root: Some(files.to_owned()),
        reader,
        // The device is in UTC-8, so a photo's time without an offset is read there.
        zone: importd::photo::Zone::Fixed(-480),
        covers,
        cover_pause: Duration::ZERO,
    };
    tokio::spawn(importd::serve(import_bus, config));
    Client::connect(&socket).await.unwrap()
}

async fn call(c: &Client, method: &str, params: Value) -> Result<Value, CallError> {
    c.request(protocol::import::SERVICE, method, params).await
}

async fn finished(c: &Client) -> ImportStatus {
    for _ in 0..500 {
        let s: ImportStatus = serde_json::from_value(call(c, "status", Value::Null).await.unwrap()).unwrap();
        if !s.running {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the import never finished");
}

async fn docs(c: &Client, doc_type: &str) -> Vec<Doc> {
    let v = c.request(protocol::db::SERVICE, "query", json!({"type": doc_type})).await.unwrap();
    serde_json::from_value(v["docs"].clone()).unwrap()
}

/// A 3 × 2 PNG.
fn png() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 3, 2);
        enc.set_color(png::ColorType::Rgb);
        enc.write_header().unwrap().write_image_data(&[200; 18]).unwrap();
    }
    out
}

/// A second of silent WAV at `path`, tagged (ID3v2) as track `n` of an album
/// whose cover is `cover`.
fn tagged_wav(path: &Path, title: &str, n: u32, cover: &[u8]) {
    wav_of(path, title, "Silence", n, Some(cover));
}

/// A second of silent WAV at `path`, tagged as track `n` of `album` by The
/// Testers, with `cover` in it if there is one.
fn wav_of(path: &Path, title: &str, album: &str, n: u32, cover: Option<&[u8]>) {
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::prelude::*;
    use lofty::tag::{Tag, TagType};
    let samples = 8000u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + samples * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    for v in [
        16u32.to_le_bytes().to_vec(),
        vec![1, 0, 1, 0],
        8000u32.to_le_bytes().to_vec(),
        16000u32.to_le_bytes().to_vec(),
        vec![2, 0, 16, 0],
    ] {
        wav.extend(v);
    }
    wav.extend(b"data");
    wav.extend((samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    std::fs::write(path, wav).unwrap();
    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title(title.into());
    tag.set_artist("The Testers".into());
    tag.set_album(album.into());
    tag.set_track(n);
    if let Some(cover) = cover {
        tag.push_picture(
            Picture::unchecked(cover.to_vec())
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Png)
                .build(),
        );
    }
    tag.save_to_path(path, WriteOptions::default()).unwrap();
}

#[tokio::test]
async fn files_come_in_once_as_documents_and_blobs() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-service-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(files.join("Notes")).unwrap();
    std::fs::write(files.join("Notes/Garden plan.md"), "# Garden\n\nBeans.").unwrap();
    std::fs::write(files.join("Notes/list.txt"), "milk").unwrap();
    std::fs::write(files.join("Notes/latin1.txt"), [0x63, 0x61, 0x66, 0xe9]).unwrap();
    std::fs::write(files.join("cat.png"), png()).unwrap();
    std::fs::write(files.join("song.mp3"), b"ID3").unwrap(); // no tags lofty can read
    std::fs::write(files.join("readme.pdf"), pdf::sample::pdf(&pdf::sample::Spec::default())).unwrap();
    std::fs::write(files.join("archive.zip"), b"PK\x03\x04").unwrap();
    std::fs::create_dir_all(files.join("Papers")).unwrap();
    std::fs::write(files.join("Papers/broken.pdf"), b"%PDF-1.4\nno objects here").unwrap();
    std::fs::write(files.join("Papers/renamed.pdf"), b"just text, named .pdf").unwrap();
    let locked = pdf::sample::pdf(&pdf::sample::Spec { encrypted: true, ..pdf::sample::Spec::default() });
    std::fs::write(files.join("Papers/locked.pdf"), locked).unwrap();
    std::fs::create_dir_all(files.join("Album")).unwrap();
    tagged_wav(&files.join("Album/1.wav"), "First", 1, &png());
    tagged_wav(&files.join("Album/2.wav"), "Second", 2, &png());
    let c = start(&dir.0, &files).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});

    let top: BrowseResult =
        serde_json::from_value(call(&c, "browse", json!({"source": source})).await.unwrap()).unwrap();
    let names: Vec<(&str, Kind)> = top.entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    assert_eq!(
        names,
        [
            ("Album", Kind::Folder),
            ("Notes", Kind::Folder),
            ("Papers", Kind::Folder),
            ("archive.zip", Kind::Other),
            ("cat.png", Kind::Image),
            ("readme.pdf", Kind::Pdf),
            ("song.mp3", Kind::Audio)
        ]
    );
    assert!(top.entries.iter().all(|e| e.modified.is_some_and(|t| t > 0)), "each entry says when it changed");
    let notes = call(&c, "browse", json!({"source": source, "path": "Notes"})).await.unwrap();
    assert_eq!(notes["entries"].as_array().unwrap().len(), 3);
    let outside = call(&c, "browse", json!({"source": source, "path": "../.."})).await.unwrap_err();
    assert_eq!(outside.code(), "bad_request");
    let elsewhere = call(&c, "browse", json!({"source": {"dir": {"path": "/"}}})).await.unwrap_err();
    assert_eq!(elsewhere.code(), code::NOT_FOUND, "only folders under importd's root");

    // A watch hears the import as it goes, in files, each with how much of it was read.
    let mut watch = c.request_stream(protocol::import::SERVICE, "watch", Value::Null).await.unwrap();
    let first: ImportStatus = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
    assert!(!first.running, "nothing running yet: {first:?}");
    let paths = ["Notes", "cat.png", "song.mp3", "readme.pdf", "archive.zip", "Album", "Papers"];
    let started = call(&c, "import", json!({"source": source, "paths": paths})).await;
    assert_eq!(started.unwrap()["total"], 12);
    let s = finished(&c).await;
    let last = loop {
        let part = tokio::time::timeout(Duration::from_secs(5), watch.next()).await.expect("a part").unwrap();
        let now: ImportStatus = serde_json::from_value(part.unwrap()).unwrap();
        if !now.running {
            break now;
        }
        let p = now.progress.expect("a running import says how far it's got");
        assert_eq!((p.unit, p.total), (protocol::progress::Unit::Items, Some(12)));
    };
    assert_eq!(last.progress.map(|p| (p.done, p.total)), Some((12, Some(12))));
    drop(watch);
    assert_eq!((s.imported, s.skipped, s.failed, s.ignored), (8, 0, 3, 1), "{s:?}");
    let failed = |what: &str| s.errors.iter().any(|e| e.contains(what));
    assert!(failed("latin1.txt: not UTF-8"), "{:?}", s.errors);
    assert!(failed("Papers/broken.pdf: not a PDF that can be read"), "{:?}", s.errors);
    assert!(failed("Papers/renamed.pdf: not a PDF (it doesn't start with %PDF-)"), "{:?}", s.errors);

    let texts = docs(&c, "TextDocument").await;
    let plan = texts.iter().find(|d| d.data["title"] == "Garden plan").expect("the Markdown file");
    assert_eq!(plan.data["format"], "markdown");
    assert_eq!(plan.data["body"], "# Garden\n\nBeans.");
    assert_eq!(plan.data["source"]["path"], "Notes/Garden plan.md");
    assert!(plan.data["source"]["from"].as_str().unwrap().starts_with("dir:"));
    let images = docs(&c, "Image").await;
    assert_eq!(images.len(), 1);
    let cat = &images[0].data;
    assert_eq!(
        (cat["width"].clone(), cat["height"].clone(), cat["type"].clone()),
        (json!(3), json!(2), json!("image/png"))
    );
    let hash = cat["blob"]["$blob"].as_str().unwrap();
    assert_eq!(cat["source"]["hash"], hash, "the blob is the file");
    let info = c.request(protocol::db::SERVICE, "blob_info", json!({"hash": hash})).await.unwrap();
    assert_eq!(info["size"], png().len());

    // Music: tags, length, its audio and its cover, the cover stored once for both.
    let tracks = docs(&c, "Track").await;
    assert_eq!(tracks.len(), 3);
    let first = &tracks.iter().find(|t| t.data["title"] == "First").expect("a tagged track").data;
    assert_eq!(
        (first["artist"].clone(), first["album"].clone(), first["trackNumber"].clone()),
        (json!("The Testers"), json!("Silence"), json!(1))
    );
    assert!((first["duration"].as_f64().unwrap() - 1.0).abs() < 0.01, "{first:?}");
    assert_eq!(first["audio"]["$blob"], first["source"]["hash"]);
    let second = &tracks.iter().find(|t| t.data["title"] == "Second").unwrap().data;
    assert_eq!(first["artwork"], second["artwork"], "one cover for the album");
    let cover = first["artwork"]["$blob"].as_str().unwrap();
    assert_eq!(cover, hash, "the cover is the same picture as cat.png, so the same blob");
    let untagged = &tracks.iter().find(|t| t.data["title"] == "song").expect("imported by its name").data;
    assert!(untagged.get("artist").is_none() && untagged.get("artwork").is_none(), "{untagged:?}");

    // A PDF: what it says about itself, its blob and thumbnail, and a
    // DocumentText for each page, which search finds.
    let documents = docs(&c, "Document").await;
    assert_eq!(documents.len(), 2, "readme.pdf, and locked.pdf by its name");
    let readme = documents.iter().find(|d| d.data["source"]["path"] == "readme.pdf").expect("readme.pdf");
    let r = &readme.data;
    assert_eq!(r["title"], "Garden Notes — Spring", "its own title, not its name");
    assert_eq!((r["author"].clone(), r["pages"].clone()), (json!("Ann Gärtner"), json!(3)));
    assert_eq!(r["pageSize"], json!({"width": 612.0, "height": 792.0}));
    assert_eq!((r["type"].clone(), r["textPages"].clone()), (json!("application/pdf"), json!(3)));
    assert_eq!(r["created"], 1_709_294_400_000i64);
    assert_eq!(r["blob"]["$blob"], r["source"]["hash"], "the blob is the file");
    let thumb = r["thumbnail"]["$blob"].as_str().expect("a thumbnail");
    let info = c.request(protocol::db::SERVICE, "blob_info", json!({"hash": thumb})).await.unwrap();
    assert!(info["size"].as_u64().unwrap() > 100, "{info}");
    let outline: Vec<(Value, Value)> =
        r["outline"].as_array().unwrap().iter().map(|o| (o["title"].clone(), o["page"].clone())).collect();
    assert_eq!(outline[1], (json!("Tomatoes"), json!(2)));
    assert_eq!(outline[3], (json!("Nowhere"), Value::Null), "an entry that goes nowhere has no page");
    let mut pages = docs(&c, "DocumentText").await;
    pages.sort_by_key(|p| p.data["page"].as_u64());
    let texts: Vec<(u64, &str)> =
        pages.iter().map(|p| (p.data["page"].as_u64().unwrap(), p.data["text"].as_str().unwrap())).collect();
    assert_eq!(texts, [(1, "Beans and peas\nSow in March"), (2, "Tomatoes"), (3, "Peppers")]);
    assert!(
        pages.iter().all(|p| p.data["document"]["$link"] == readme.id.as_str()),
        "each links to its Document"
    );
    let search = json!({"text": "tomatoes", "type": "DocumentText", "fields": ["page"]});
    let found = c.request(protocol::db::SERVICE, "search", search).await.unwrap();
    assert_eq!(found["docs"].as_array().unwrap().len(), 1);
    assert_eq!(found["docs"][0]["data"], json!({"page": 2}), "search finds the page");
    let locked = documents.iter().find(|d| d.data["source"]["path"] == "Papers/locked.pdf").unwrap();
    assert_eq!((locked.data["locked"].clone(), locked.data["title"].clone()), (json!(true), json!("locked")));
    assert!(
        locked.data.get("pages").is_none() && locked.data.get("thumbnail").is_none(),
        "{:?}",
        locked.data
    );

    // The import is one change set; undoing it takes every document back.
    let set = s.change_set.expect("the import's change set");
    for t in ["TextDocument", "Image", "Track", "Document", "DocumentText"] {
        for d in docs(&c, t).await {
            let h = c.request(protocol::db::SERVICE, "history", json!({"id": d.id})).await.unwrap();
            assert_eq!(h["versions"][0]["change_set"], set, "{} is in the import's change set", d.id);
        }
    }

    // Browsing marks what came in, by name and size; a folder, a file that
    // failed and one of another size aren't.
    let marked = async |path: &str| -> Vec<String> {
        let v = call(&c, "browse", json!({"source": source, "path": path})).await.unwrap();
        let r: BrowseResult = serde_json::from_value(v).unwrap();
        r.entries.into_iter().filter(|e| e.imported).map(|e| e.name).collect()
    };
    assert_eq!(marked("").await, ["cat.png", "readme.pdf", "song.mp3"]);
    assert_eq!(marked("Notes").await, ["Garden plan.md", "list.txt"]);
    std::fs::write(files.join("Notes/list.txt"), "milk, eggs").unwrap();
    assert_eq!(marked("Notes").await, ["Garden plan.md"]);
    std::fs::write(files.join("Notes/list.txt"), "milk").unwrap();
    // A document from before sizes were kept: its blob says.
    let cat = docs(&c, "Image").await.remove(0);
    let mut origin = cat.data["source"].clone();
    assert!(origin.as_object_mut().unwrap().remove("size").is_some());
    let patch = json!({"id": cat.id, "patch": {"source": origin}});
    c.request(protocol::db::SERVICE, "update", patch).await.unwrap();
    assert_eq!(marked("").await, ["cat.png", "readme.pdf", "song.mp3"]);
    // Again: everything's there already.
    call(&c, "import", json!({"source": source, "paths": [""]})).await.unwrap();
    let s = finished(&c).await;
    assert_eq!((s.imported, s.skipped, s.failed, s.ignored), (0, 8, 3, 1), "{s:?}");
    assert_eq!(s.change_set, None, "nothing new, no change set");
    assert_eq!(docs(&c, "TextDocument").await.len(), 2);
    assert_eq!(docs(&c, "DocumentText").await.len(), 3, "the pages weren't written twice");
    call(&c, "undo", json!({"change_set": set})).await.unwrap();
    for t in ["TextDocument", "Image", "Track", "Document", "DocumentText"] {
        assert!(docs(&c, t).await.is_empty(), "undoing the import took its {t}s back");
    }

    // A share needs its password first; then it's kept, and mounting is tried.
    let share = json!({"share": {"host": "127.0.0.1", "share": "Music", "user": "test", "port": 1}});
    let e = call(&c, "browse", json!({"source": share})).await.unwrap_err();
    assert_eq!(e.code(), code::UNREACHABLE);
    assert!(format!("{e:?}").contains("log in first"), "{e:?}");
    call(&c, "login", json!({"host": "127.0.0.1", "user": "test", "password": "not,real"})).await.unwrap();
    let e = call(&c, "browse", json!({"source": share})).await.unwrap_err();
    assert_eq!(e.code(), code::UNREACHABLE);
    assert!(!format!("{e:?}").contains("log in first"), "{e:?}");

    // The login is listed (who and where, never the password), and logging out
    // forgets it, so the share asks again.
    let logins = call(&c, "logins", Value::Null).await.unwrap();
    assert_eq!(logins, json!({"logins": [{"host": "127.0.0.1", "user": "test"}]}));
    call(&c, "logout", json!({"host": "127.0.0.1", "user": "test"})).await.unwrap();
    assert_eq!(call(&c, "logins", Value::Null).await.unwrap(), json!({"logins": []}));
    let e = call(&c, "browse", json!({"source": share})).await.unwrap_err();
    assert!(format!("{e:?}").contains("log in first"), "{e:?}");
    call(&c, "logout", json!({"host": "127.0.0.1", "user": "test"}))
        .await
        .expect("logging out twice is fine");
}

/// A song deleted from the library comes in again when its file is imported
/// again, with its audio and cover: after an erase, which takes them too, and
/// after a plain delete, which leaves them stored.
#[tokio::test]
async fn a_deleted_song_comes_in_again() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-again-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    tagged_wav(&files.join("song.wav"), "Song", 1, &png());
    let bytes = std::fs::read(files.join("song.wav")).unwrap();
    let c = start(&dir.0, &files).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    let import = async || {
        call(&c, "import", json!({"source": source, "paths": ["song.wav"]})).await.unwrap();
        let s = finished(&c).await;
        assert_eq!(s.failed, 0, "{:?}", s.errors);
        (s.imported, s.skipped)
    };
    assert_eq!(import().await, (1, 0));
    assert_eq!(import().await, (0, 1), "it's in the library, so it's skipped");

    // The erase first: after the delete, the deleted song's history (which can be
    // undone) needs the same audio, so erasing another copy wouldn't free it.
    for method in ["erase", "delete"] {
        let old = docs(&c, "Track").await.remove(0);
        let audio = old.data["audio"]["$blob"].as_str().unwrap();
        let params = if method == "delete" { json!({"id": old.id}) } else { json!({"ids": [old.id]}) };
        c.request(protocol::db::SERVICE, method, params).await.unwrap();
        assert!(docs(&c, "Track").await.is_empty());
        let stored = c.request(protocol::db::SERVICE, "blob_info", json!({"hash": audio})).await.is_ok();
        assert_eq!(stored, method == "delete", "only an erase takes the file");

        assert_eq!(import().await, (1, 0), "imported again after {method}");
        let tracks = docs(&c, "Track").await;
        assert_eq!(tracks.len(), 1);
        let new = &tracks[0];
        assert_ne!(new.id, old.id);
        assert_eq!(new.data["title"], "Song");
        assert_eq!(blob(&c, new.data["audio"]["$blob"].as_str().unwrap()).await, bytes);
        assert_eq!(blob(&c, new.data["artwork"]["$blob"].as_str().unwrap()).await, png());
    }
}

/// A reader that dies on every file fails just the music and pictures; text,
/// which importd reads itself, still comes in, and the import finishes.
#[tokio::test]
async fn a_reader_that_dies_fails_only_what_it_reads() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir(std::env::temp_dir().join(format!("importd-crash-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("note.txt"), "still here").unwrap();
    std::fs::write(files.join("cat.png"), png()).unwrap();
    tagged_wav(&files.join("song.wav"), "Song", 1, &png());
    let crash = dir.0.join("crash");
    std::fs::write(&crash, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&crash, std::fs::Permissions::from_mode(0o755)).unwrap();
    let c = start_with(&dir.0, &files, crash).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    call(&c, "import", json!({"source": source, "paths": [""]})).await.unwrap();
    let s = finished(&c).await;
    assert_eq!((s.imported, s.failed), (1, 2), "{s:?}");
    assert!(s.errors.iter().all(|e| e.contains("reading it failed")), "{:?}", s.errors);
    assert_eq!(docs(&c, "TextDocument").await.len(), 1);
    assert!(docs(&c, "Image").await.is_empty() && docs(&c, "Track").await.is_empty());
}

#[tokio::test]
async fn a_drive_is_listed_browsed_and_imported_from_by_its_serial() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-drive-{}", std::process::id())));
    let files = dir.0.join("files");
    // The folder standing in for a USB drive (see `start_with`).
    std::fs::create_dir_all(files.join("drive/DCIM")).unwrap();
    std::fs::write(files.join("drive/notes.txt"), "from the stick").unwrap();
    std::fs::write(files.join("drive/DCIM/cat.png"), png()).unwrap();
    let c = start(&dir.0, &files).await;

    let listed = call(&c, "drives", Value::Null).await.unwrap();
    assert_eq!(listed["drives"][0]["serial"], "0000-0000");
    assert_eq!(listed["drives"].as_array().unwrap().len(), 1);

    let source = json!({"drive": {"serial": "0000-0000"}});
    let top: BrowseResult =
        serde_json::from_value(call(&c, "browse", json!({"source": source})).await.unwrap()).unwrap();
    let names: Vec<&str> = top.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["DCIM", "notes.txt"]);

    call(&c, "import", json!({"source": source, "paths": [""]})).await.unwrap();
    let done = finished(&c).await;
    assert_eq!((done.imported, done.failed), (2, 0), "{:?}", done.errors);
    assert_eq!(done.source.as_deref(), Some("usb:0000-0000"));
    let text = docs(&c, "TextDocument").await;
    assert_eq!(text[0].data["body"], "from the stick");
    assert_eq!(text[0].data["source"]["from"], "usb:0000-0000");
    assert_eq!(text[0].data["source"]["path"], "notes.txt");
    assert_eq!(docs(&c, "Image").await.len(), 1);

    // A drive that isn't plugged in.
    let missing = json!({"source": {"drive": {"serial": "DEAD-BEEF"}}});
    let e = call(&c, "browse", missing).await.unwrap_err();
    assert_eq!(e.code(), code::NOT_FOUND, "{e:?}");
}

/// The bytes of blob `hash`.
async fn blob(c: &Client, hash: &str) -> Vec<u8> {
    use std::io::Read;
    let reply =
        c.request_with(protocol::db::SERVICE, "get_blob", json!({"hash": hash}), vec![], None).await.unwrap();
    let mut bytes = Vec::new();
    std::fs::File::from(reply.fds.into_iter().next().unwrap()).read_to_end(&mut bytes).unwrap();
    bytes
}

/// Photos come in with when they were taken (from EXIF, a file's name or its
/// modification time), their camera, position, orientation and a thumbnail.
/// Pictures imported before that existed get them from `refresh`, as one change
/// set, and a second refresh finds nothing new. A picture no bigger than a
/// thumbnail is its own.
#[tokio::test]
async fn photos_get_their_metadata_and_thumbnails_and_a_refresh_fills_in_old_ones() {
    use importd::photo::sample::{self, Spec};
    let dir = TempDir(std::env::temp_dir().join(format!("importd-photos-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let full = Spec {
        taken: Some("2024:06:01 18:30:05"),
        offset: Some("+02:00"),
        make: Some("Canon"),
        model: Some("Canon EOS R5"),
        location: Some((48.8584, 2.2945)),
        orientation: Some(6),
    };
    std::fs::write(files.join("holiday.jpg"), sample::jpeg(1200, 800, &full)).unwrap();
    let local = Spec { taken: Some("2024:06:01 18:30:05"), ..Spec::default() };
    std::fs::write(files.join("local.jpg"), sample::jpeg(800, 600, &local)).unwrap();
    std::fs::write(files.join("IMG_20240101_120000.jpg"), sample::jpeg(640, 480, &Spec::default())).unwrap();
    std::fs::write(files.join("cat.png"), sample::png(1200, 600, &Spec::default())).unwrap();
    // A small tile, dated by its name so that a refresh can date it again.
    std::fs::write(files.join("IMG_20240102_120000.png"), sample::png(240, 240, &Spec::default())).unwrap();
    let modified = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    std::fs::File::options().write(true).open(files.join("cat.png")).unwrap().set_modified(modified).unwrap();
    let c = start(&dir.0, &files).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    call(&c, "import", json!({"source": source, "paths": [""]})).await.unwrap();
    let s = finished(&c).await;
    assert_eq!((s.imported, s.failed), (5, 0), "{:?}", s.errors);

    let images = docs(&c, "Image").await;
    let image = |name: &str| images.iter().find(|d| d.data["source"]["path"] == name).unwrap().data.clone();
    let holiday = image("holiday.jpg");
    assert_eq!(holiday["taken"], 1_717_259_405_000i64, "18:30:05 at UTC+2 is 16:30:05 UTC");
    assert_eq!(
        (holiday["camera"].clone(), holiday["orientation"].clone()),
        (json!("Canon EOS R5"), json!(6))
    );
    let (lat, lon) =
        (holiday["location"]["lat"].as_f64().unwrap(), holiday["location"]["lon"].as_f64().unwrap());
    assert!((lat - 48.8584).abs() < 1e-5 && (lon - 2.2945).abs() < 1e-5, "{lat} {lon}");
    assert_eq!((holiday["width"].clone(), holiday["height"].clone()), (json!(1200), json!(800)), "as stored");
    let thumb = blob(&c, holiday["thumb"]["$blob"].as_str().expect("a thumbnail")).await;
    let t = importd::thumb::decode_jpeg(&thumb, 1).unwrap();
    assert_eq!((t.width, t.height), (256, 384), "upright: turned a quarter, so taller than wide");
    assert_eq!(image("local.jpg")["taken"], 1_717_295_405_000i64, "no offset: the device's UTC-8");
    assert_eq!(image("IMG_20240101_120000.jpg")["taken"], 1_704_139_200_000i64, "noon in UTC-8, by its name");
    let cat = image("cat.png");
    assert_eq!(cat["taken"], 1_600_000_000_000i64, "the file's modification time");
    assert!(cat.get("camera").is_none() && cat.get("location").is_none() && cat.get("orientation").is_none());
    let t = importd::thumb::decode_jpeg(&blob(&c, cat["thumb"]["$blob"].as_str().unwrap()).await, 1).unwrap();
    assert_eq!((t.width, t.height), (512, 256), "a PNG gets a thumbnail too");
    let tile = image("IMG_20240102_120000.png");
    assert_eq!(tile["thumb"], tile["blob"], "a tile is its own thumbnail, not a copy re-encoded");

    // As if they'd been imported before importd read photos: no photo fields.
    let strip = json!({"taken": null, "thumb": null, "camera": null, "location": null, "orientation": null});
    for d in &images {
        c.request(protocol::db::SERVICE, "update", json!({"id": d.id, "patch": strip})).await.unwrap();
    }
    let started = call(&c, "refresh", Value::Null).await.unwrap();
    assert_eq!(started["total"], 5);
    let s = finished(&c).await;
    assert_eq!((s.imported, s.skipped, s.failed), (5, 0, 0), "{:?}", s.errors);
    let set = s.change_set.expect("the refresh's change set");
    let refreshed = docs(&c, "Image").await;
    let image =
        |name: &str| refreshed.iter().find(|d| d.data["source"]["path"] == name).unwrap().data.clone();
    let again = image("holiday.jpg");
    for key in ["taken", "camera", "location", "orientation", "thumb"] {
        assert_eq!(again[key], holiday[key], "{key} is filled in again");
    }
    assert_eq!(image("IMG_20240101_120000.jpg")["taken"], 1_704_139_200_000i64);
    let cat = image("cat.png");
    assert!(cat["thumb"]["$blob"].is_string(), "a thumbnail from its stored blob");
    assert!(cat.get("taken").is_none(), "a stored blob has no modification time, and its name no date");
    let tile = image("IMG_20240102_120000.png");
    assert_eq!(tile["thumb"], tile["blob"], "its own thumbnail again, so a refresh won't read it again");
    for d in &refreshed {
        let h = c.request(protocol::db::SERVICE, "history", json!({"id": d.id})).await.unwrap();
        let last = h["versions"].as_array().unwrap().last().unwrap()["change_set"].clone();
        assert_eq!(last, set, "{} was filled in in the refresh's change set", d.id);
    }

    // Again: only cat.png still lacks a date, and reading it finds none.
    call(&c, "refresh", Value::Null).await.unwrap();
    let s = finished(&c).await;
    assert_eq!((s.total, s.imported, s.skipped, s.change_set), (1, 0, 1, None), "{s:?}");

    // Undoing the refresh takes it all back at once.
    call(&c, "undo", json!({"change_set": set})).await.unwrap();
    for d in docs(&c, "Image").await {
        assert!(d.data.get("thumb").is_none() && d.data.get("taken").is_none(), "{:?}", d.data);
    }
}

/// A WebP or GIF comes in with a JPEG or PNG copy to show (the compositor
/// decodes neither) and a thumbnail; the original stays its blob. A broken one is
/// still imported, without a copy, and doesn't stop the rest. Ones imported
/// before get their copy from `refresh`.
#[tokio::test]
async fn webps_and_gifs_get_a_copy_to_show_and_a_refresh_makes_old_ones_one() {
    use importd::convert::sample;
    let dir = TempDir(std::env::temp_dir().join(format!("importd-webp-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("beach.webp"), sample::webp(900, 600, |_, _| [20, 120, 220, 255])).unwrap();
    std::fs::write(files.join("sticker.gif"), sample::gif(40, 40, &[(0, 0, 20, 40, [200, 0, 0])])).unwrap();
    let mut broken = sample::webp(64, 64, |_, _| [1, 1, 1, 255]);
    broken.truncate(40);
    std::fs::write(files.join("broken.webp"), broken).unwrap();
    let c = start(&dir.0, &files).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    call(&c, "import", json!({"source": source, "paths": [""]})).await.unwrap();
    let s = finished(&c).await;
    assert_eq!((s.imported, s.failed), (3, 0), "{:?}", s.errors);

    let images = docs(&c, "Image").await;
    let image = |name: &str| images.iter().find(|d| d.data["source"]["path"] == name).unwrap().data.clone();
    let beach = image("beach.webp");
    assert_eq!(
        (beach["type"].clone(), beach["displayType"].clone()),
        (json!("image/webp"), json!("image/jpeg"))
    );
    assert_eq!((beach["width"].clone(), beach["height"].clone()), (json!(900), json!(600)));
    assert!(
        blob(&c, beach["blob"]["$blob"].as_str().unwrap()).await.starts_with(b"RIFF"),
        "the original kept"
    );
    let shown = blob(&c, beach["display"]["$blob"].as_str().expect("a copy")).await;
    let shown = importd::thumb::decode_jpeg(&shown, 1).unwrap();
    assert_eq!((shown.width, shown.height), (900, 600));
    let t =
        importd::thumb::decode_jpeg(&blob(&c, beach["thumb"]["$blob"].as_str().unwrap()).await, 1).unwrap();
    assert_eq!((t.width, t.height), (384, 256));
    let sticker = image("sticker.gif");
    assert_eq!(sticker["displayType"], "image/png", "see-through pixels stay see-through");
    assert_eq!(sticker["thumb"], sticker["display"], "a small copy is its own thumbnail");
    let broken = image("broken.webp");
    assert!(broken.get("display").is_none() && broken.get("thumb").is_none());

    // As if they'd been imported before importd made copies.
    let strip = json!({"display": null, "displayType": null, "thumb": null});
    for d in &images {
        c.request(protocol::db::SERVICE, "update", json!({"id": d.id, "patch": strip})).await.unwrap();
    }
    call(&c, "refresh", Value::Null).await.unwrap();
    let s = finished(&c).await;
    assert_eq!((s.total, s.imported), (3, 2), "{s:?}");
    let refreshed = docs(&c, "Image").await;
    let image =
        |name: &str| refreshed.iter().find(|d| d.data["source"]["path"] == name).unwrap().data.clone();
    for (name, before) in [("beach.webp", &beach), ("sticker.gif", &sticker)] {
        let again = image(name);
        for key in ["display", "displayType", "thumb"] {
            assert_eq!(again[key], before[key], "{name}: {key} is filled in again");
        }
    }
}

#[tokio::test]
async fn a_video_comes_in_with_its_size_length_and_a_poster_and_junk_fails() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-videos-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let clips = Path::new(env!("CARGO_MANIFEST_DIR")).join("../videod/testdata");
    std::fs::copy(clips.join("clip.mp4"), files.join("Beach day.mp4")).unwrap();
    std::fs::copy(clips.join("clip.mkv"), files.join("Garden.mkv")).unwrap();
    std::fs::write(files.join("not really.mov"), b"just text, named .mov").unwrap();
    let c = start(&dir.0, &files).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    let top: BrowseResult =
        serde_json::from_value(call(&c, "browse", json!({"source": source})).await.unwrap()).unwrap();
    assert!(top.entries.iter().all(|e| e.kind == Kind::Video), "{:?}", top.entries);

    let paths = json!(["Beach day.mp4", "Garden.mkv", "not really.mov"]);
    call(&c, "import", json!({"source": source, "paths": paths})).await.unwrap();
    let s = finished(&c).await;
    assert_eq!((s.imported, s.failed), (2, 1), "{s:?}");
    assert!(s.errors.iter().any(|e| e.contains("not really.mov")), "{:?}", s.errors);

    let mut videos = docs(&c, "Video").await;
    videos.sort_by_key(|d| d.data["title"].as_str().unwrap().to_owned());
    let [beach, garden] = &videos[..] else { panic!("{videos:?}") };
    assert_eq!(beach.data["title"], "Beach day");
    assert_eq!(beach.data["type"], "video/mp4");
    assert_eq!(garden.data["type"], "video/x-matroska");
    for v in [beach, garden] {
        assert_eq!((v.data["width"].as_u64(), v.data["height"].as_u64()), (Some(64), Some(32)));
        assert_eq!(v.data["frameRate"], 30.0);
        assert!(v.data["duration"].as_f64().is_some_and(|d| (1.0..1.1).contains(&d)), "{:?}", v.data);
        let poster = v.data["poster"]["$blob"].as_str().expect("a poster");
        assert!(blob(&c, poster).await.starts_with(&[0xff, 0xd8]), "a JPEG");
        assert!(v.data["video"]["$blob"].is_string());
    }

    // Again: nothing new.
    call(&c, "import", json!({"source": source, "paths": paths})).await.unwrap();
    let s = finished(&c).await;
    assert_eq!((s.imported, s.skipped), (0, 2), "{s:?}");
}

/// A small JPEG, a cover.
fn jpeg() -> Vec<u8> {
    importd::photo::sample::jpeg(16, 16, &importd::photo::sample::Spec::default())
}

/// A stand-in for the iTunes Search API on 127.0.0.1: a search for "Found"
/// answers with that album (and others that aren't it), any other search with
/// nothing, and `/cover/600x600bb.jpg` is a JPEG. Returns its address and the
/// paths asked for.
fn cover_server() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (b, a) = (base.clone(), asked.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).unwrap();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
            }
            let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
            a.lock().unwrap().push(path.clone());
            let (kind, body): (&str, Vec<u8>) = if path.starts_with("/cover/") {
                ("image/jpeg", jpeg())
            } else if path.starts_with("/art/release-group/has-art/") {
                ("image/png", png())
            } else if path.starts_with("/archive") {
                let release = |title: &str, group: &str| json!({"title": title, "artist-credit": [{"name": "Dean"}], "release-group": {"id": group}});
                let answer = json!({"releases": [release("Spirits", "has-art"), release("Plain", "no-art")]});
                ("application/json", answer.to_string().into_bytes())
            } else if path.contains("term=The+Testers+Found") || path.contains("term=spirits") {
                let answer = json!({"results": [
                    {"collectionName": "Found Again", "artistName": "The Testers", "artworkUrl100": format!("{b}/wrong/100x100bb.jpg")},
                    {"collectionName": "Found (Deluxe)", "artistName": "The Testers", "artworkUrl100": format!("{b}/cover/100x100bb.jpg")},
                ]});
                ("application/json", answer.to_string().into_bytes())
            } else {
                ("application/json", br#"{"resultCount":0,"results":[]}"#.to_vec())
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    (format!("{base}/search"), asked)
}

#[tokio::test]
async fn albums_without_covers_get_one_found_online_or_from_a_sibling() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-covers-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    wav_of(&files.join("f1.wav"), "F1", "Found", 1, None);
    wav_of(&files.join("f2.wav"), "F2", "Found", 2, None);
    wav_of(&files.join("s1.wav"), "S1", "Shared", 1, Some(&png()));
    wav_of(&files.join("s2.wav"), "S2", "Shared", 2, None);
    wav_of(&files.join("n1.wav"), "N1", "Nowhere", 1, None);
    let (search, asked) = cover_server();
    let c = start_full(&dir.0, &files, env!("CARGO_BIN_EXE_import-reader").into(), Some(search)).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    call(&c, "import", json!({"source": source, "paths": [""]})).await.unwrap();
    let status = finished(&c).await;
    assert_eq!(status.imported, 5, "{status:?}");

    let tracks = docs(&c, "Track").await;
    let by = |t: &str| tracks.iter().find(|d| d.data["title"] == t).unwrap().data.clone();
    let found = by("F1")["artwork"]["$blob"].as_str().expect("a cover found online").to_owned();
    assert_eq!(by("F2")["artwork"]["$blob"], json!(found), "one cover for the album");
    assert_eq!(blob(&c, &found).await, jpeg(), "the 600-pixel cover, not the wrong album's");
    assert_eq!(by("S2")["artwork"], by("S1")["artwork"], "a sibling's picture, with no lookup");
    assert!(by("N1").get("artwork").is_none());
    assert!(by("N1")["coverChecked"].as_i64().is_some(), "marked as looked up");
    let paths = asked.lock().unwrap().clone();
    assert_eq!(paths.len(), 3, "a search each for Found and Nowhere, and one cover: {paths:?}");
    assert!(!paths.iter().any(|p| p.contains("Shared")), "{paths:?}");

    // A refresh asks nothing again: Nowhere was looked up lately.
    call(&c, "refresh", Value::Null).await.unwrap();
    finished(&c).await;
    assert_eq!(asked.lock().unwrap().len(), 3);

    // Undoing the import takes its tracks away, covers and all.
    let set = status.change_set.expect("a change set");
    call(&c, "undo", json!({"change_set": set})).await.unwrap();
    assert!(docs(&c, "Track").await.is_empty());
}

#[tokio::test]
async fn covers_asked_for_come_from_both_places_and_change_nothing() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-find-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let (search, _) = cover_server();
    let c = start_full(&dir.0, &files, env!("CARGO_BIN_EXE_import-reader").into(), Some(search)).await;
    wav_of(&files.join("t.wav"), "T", "Bare", 1, None);
    std::fs::write(files.join("n.txt"), "not music").unwrap();
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    call(&c, "import", json!({"source": source, "paths": [""]})).await.unwrap();
    assert_eq!(finished(&c).await.imported, 2);
    let track = docs(&c, "Track").await[0].id.clone();
    let other = docs(&c, "TextDocument").await[0].id.clone();

    let find = |params: Value| c.request_stream(protocol::import::SERVICE, "find_covers", params);
    let mut covers = find(json!({"text": " spirits ", "track": track})).await.unwrap();
    let mut found = Vec::new();
    while let Some(part) = covers.next().await {
        let cover: protocol::import::FoundCover = serde_json::from_value(part.unwrap()).unwrap();
        found.push((cover.title, cover.artist, blob(&c, &cover.blob).await));
    }
    assert_eq!(covers.result(), Some(&json!({})), "both places answered");
    found.sort();
    // The one with no picture is left out; so is one whose picture was sent already.
    let expect = [("Found (Deluxe)", "The Testers", jpeg()), ("Spirits", "Dean", png())];
    assert_eq!(found, expect.map(|(t, a, b)| (t.to_owned(), a.to_owned(), b)));
    assert!(docs(&c, "Track").await[0].data.get("artwork").is_none());

    for bad in [json!({"text": "  ", "track": track}), json!({"text": "x", "track": other})] {
        let mut s = find(bad).await.unwrap();
        assert!(matches!(s.next().await, Some(Err(_))));
    }
}

/// A stand-in for session on `c`'s broker: the documents it's asked to open.
async fn session_stand_in(dir: &Path) -> std::sync::Arc<std::sync::Mutex<Vec<Value>>> {
    let s = Client::connect(&dir.join("bus.sock")).await.unwrap();
    s.claim(protocol::session::SERVICE).await.unwrap();
    let mut requests = s.take_requests().unwrap();
    let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let heard = opened.clone();
    tokio::spawn(async move {
        while let Some(incoming) = requests.next().await {
            if let bus_client::Incoming::Request { id, method, params, .. } = incoming {
                assert_eq!(method, "open");
                heard.lock().unwrap().push(params);
                s.respond(id, Ok(Value::Null)).await.unwrap();
            }
        }
    });
    opened
}

#[tokio::test]
async fn a_pdf_opened_is_imported_once_and_session_opens_its_document() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-open-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(files.join("Papers")).unwrap();
    let readme = pdf::sample::pdf(&pdf::sample::Spec::default());
    std::fs::write(files.join("Papers/readme.pdf"), &readme).unwrap();
    std::fs::write(files.join("archive.zip"), b"PK\x03\x04").unwrap();
    let c = start(&dir.0, &files).await;
    let opened = session_stand_in(&dir.0).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});

    // Opened from a folder: imported, with its pages' text, and opened.
    let r = call(&c, "open", json!({"source": source, "path": "Papers/readme.pdf"})).await.unwrap();
    let doc = r["doc"].as_str().unwrap().to_owned();
    let pdfs = docs(&c, "Document").await;
    assert_eq!(pdfs.len(), 1);
    assert_eq!(pdfs[0].id, doc);
    assert!(!docs(&c, "DocumentText").await.is_empty(), "its pages' text, for search");
    assert_eq!(*opened.lock().unwrap(), [json!({"doc": doc})]);
    let s = finished(&c).await;
    assert_eq!((s.imported, s.total), (1, 1));

    // Again: the same document, not another.
    let r = call(&c, "open", json!({"source": source, "path": "Papers/readme.pdf"})).await.unwrap();
    assert_eq!(r["doc"], doc.as_str());
    assert_eq!(docs(&c, "Document").await.len(), 1);
    assert_eq!(finished(&c).await.skipped, 1);

    // The same bytes sent by another service (maild, an attachment): the same
    // document again; new bytes, a new one, called by their name.
    let send = |bytes: Vec<u8>, name: &str| {
        let fd = bus_client::service::memory_file(&bytes).unwrap();
        c.request_with(
            protocol::import::SERVICE,
            "open_file",
            json!({"name": name, "from": "Mail"}),
            vec![fd],
            None,
        )
    };
    let r = send(readme.clone(), "readme.pdf").await.unwrap();
    assert_eq!(r.result["doc"], doc.as_str());
    let other = pdf::sample::pdf(&pdf::sample::Spec { looped_outline: true, ..pdf::sample::Spec::default() });
    let r = send(other, "../../trail map.pdf").await.unwrap();
    let new = r.result["doc"].as_str().unwrap().to_owned();
    assert_ne!(new, doc);
    let made = docs(&c, "Document").await.into_iter().find(|d| d.id == new).unwrap();
    assert_eq!(
        (made.data["source"]["from"].as_str(), made.data["source"]["path"].as_str()),
        (Some("Mail"), Some("trail map.pdf"))
    );
    assert_eq!(opened.lock().unwrap().len(), 4);
    let left = std::fs::read_dir(dir.0.join("mounts")).map(|d| d.count()).unwrap_or(0);
    assert_eq!(left, 0, "nothing left of the copies");

    // Not a file that's opened this way, or not there: refused, nothing opened.
    for path in ["archive.zip", "Papers", "gone.pdf"] {
        assert!(call(&c, "open", json!({"source": source, "path": path})).await.is_err(), "{path}");
    }
    let e = send(b"not a pdf".to_vec(), "fake.pdf").await.unwrap_err();
    assert!(e.to_string().contains("not a PDF"), "{e}");
    assert_eq!(opened.lock().unwrap().len(), 4);
}

/// A Word file opened is one of Writer's documents, with its pictures as blobs, and one that
/// can't be read says why.
#[tokio::test]
async fn a_word_file_opened_is_a_writing() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-word-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("My boat.docx"), include_bytes!("../../docx/tests/files/boat.docx")).unwrap();
    std::fs::write(files.join("old.doc"), [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]).unwrap();
    std::fs::write(files.join("fake.docx"), b"PK\x03\x04").unwrap();
    let c = start(&dir.0, &files).await;
    let opened = session_stand_in(&dir.0).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    let open = |path: &str| call(&c, "open", json!({"source": source, "path": path}));

    let doc = open("My boat.docx").await.unwrap()["doc"].as_str().unwrap().to_owned();
    assert_eq!(*opened.lock().unwrap(), [json!({"doc": doc})]);
    let made = docs(&c, "Writing").await.remove(0);
    let d = Value::Object(made.data);
    assert_eq!((&made.id, &d["title"], &d["opening"]), (&doc, &json!("My boat"), &json!("The boat")));
    assert_eq!(d["source"]["path"], "My boat.docx");
    assert_eq!(d["page"]["paper"], "a4");
    assert_eq!(d["imported"], json!({"leftOut": {"footnote": 1}, "fonts": {"Aptos": "Liberation Sans"}}));
    let picture = &d["blocks"]["w2"]["picture"];
    assert_eq!((&picture["w"], &picture["h"]), (&json!(180.0), &json!(120.0)));
    assert!(blob(&c, picture["blob"]["$blob"].as_str().unwrap()).await.starts_with(b"\x89PNG"));
    // Again, and it's the same one, with what's been written in it since.
    assert_eq!(open("My boat.docx").await.unwrap()["doc"], doc.as_str());

    let e = open("old.doc").await.unwrap_err().to_string();
    assert!(e.contains("Save it as .docx in Word"), "{e}");
    let e = open("fake.docx").await.unwrap_err().to_string();
    assert!(e.contains("isn't a Word file"), "{e}");
    assert_eq!(docs(&c, "Writing").await.len(), 1);
}

/// `save_word` makes a Word file of a Writing, and saving again replaces it.
#[tokio::test]
async fn a_writing_is_saved_as_a_word_file() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-saveword-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("boat.docx"), include_bytes!("../../docx/tests/files/boat.docx")).unwrap();
    std::fs::write(files.join("note.txt"), "no picture").unwrap();
    let c = start(&dir.0, &files).await;
    let _opened = session_stand_in(&dir.0).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    let writing =
        call(&c, "open", json!({"source": source, "path": "boat.docx"})).await.unwrap()["doc"].clone();
    let save = || call(&c, "save_word", json!({"doc": writing}));

    let first = save().await.unwrap();
    assert_eq!(first["left_out"], json!({}));
    let made = docs(&c, "WordFile").await.pop().unwrap();
    assert_eq!((json!(made.id), &made.data["title"]), (first["doc"].clone(), &json!("boat")));
    assert_eq!(made.data["writing"]["$link"], writing);
    let bytes = blob(&c, made.data["blob"]["$blob"].as_str().unwrap()).await;
    assert_eq!(made.data["size"], bytes.len());
    let back = docx::read(&bytes).unwrap();
    let text: Vec<String> = back.paras.iter().map(|p| p.text()).collect();
    assert!(text.contains(&"The boat".to_owned()) && text.contains(&"Four".to_owned()), "{text:?}");
    assert_eq!((back.images.len(), &*back.page.paper), (1, "a4"));

    // Changed: a new title, a picture Word can't show, and a shape on the page.
    let old = call(&c, "copy_file", json!({"source": source, "path": "note.txt"})).await.unwrap();
    let patch = json!({
        "title": "Ship",
        "blocks": {"w2": {"picture": {"blob": {"$blob": old["blob"]}}}},
        "placed": {"a": {"kind": "rect"}},
    });
    c.request(protocol::db::SERVICE, "update", json!({"id": writing, "patch": patch})).await.unwrap();
    let again = save().await.unwrap();
    assert_eq!((&again["doc"], &again["left_out"]), (&first["doc"], &json!({"picture": 1, "placed": 1})));
    let made = docs(&c, "WordFile").await;
    assert_eq!((made.len(), &made[0].data["title"]), (1, &json!("Ship")));

    let not_one = json!({"doc": made[0].id});
    assert!(call(&c, "save_word", not_one).await.unwrap_err().to_string().contains("written in Writer"));
    let gone = json!({"doc": "019f0000-0000-7000-8000-000000000000"});
    assert!(call(&c, "save_word", gone).await.is_err());
}

/// An Excel file opened is a `Spreadsheet` with what's in it, and one that can't be read says why.
#[tokio::test]
async fn an_excel_file_opened_is_a_spreadsheet() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-excel-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let sheet = json!({
        "name": "Sheet1", "cells": {"A1": {"v": 2.5}, "B1": {"v": 5.0, "f": "=A1*2"}},
        "looks": {"A1": {"format": "money", "symbol": "£", "places": 2}}, "widths": {"A": 145},
    });
    let other =
        json!({"name": "Notes", "cells": {"A1": {"v": 5.0, "f": "=Sheet1!B1"}}, "looks": {}, "widths": {}});
    let book = json!({"sheets": [sheet, other], "left_out": {}});
    std::fs::write(files.join("Budget.xlsx"), xlsx::write(&serde_json::from_value(book.clone()).unwrap()))
        .unwrap();
    std::fs::write(files.join("old.xls"), [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]).unwrap();
    std::fs::write(files.join("fake.xlsx"), include_bytes!("../../docx/tests/files/trip.docx")).unwrap();
    let c = start(&dir.0, &files).await;
    let opened = session_stand_in(&dir.0).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    let open = |path: &str| call(&c, "open", json!({"source": source, "path": path}));

    let doc = open("Budget.xlsx").await.unwrap()["doc"].as_str().unwrap().to_owned();
    assert_eq!(*opened.lock().unwrap(), [json!({"doc": doc})]);
    let made = docs(&c, "Spreadsheet").await.remove(0);
    assert_eq!((&made.id, &made.data["title"], &made.data["excel"]), (&doc, &json!("Budget"), &book));
    assert_eq!(made.data["source"]["path"], "Budget.xlsx");
    assert_eq!(open("Budget.xlsx").await.unwrap()["doc"], doc.as_str(), "once");

    let e = open("old.xls").await.unwrap_err().to_string();
    assert!(e.contains("Save it as .xlsx in Excel"), "{e}");
    let e = open("fake.xlsx").await.unwrap_err().to_string();
    assert!(e.contains("isn't an Excel file"), "{e}");
    assert_eq!(docs(&c, "Spreadsheet").await.len(), 1);
}

/// A CSV file opened is a `Spreadsheet` with its text; importing the folder it's in leaves it.
#[tokio::test]
async fn a_csv_file_opened_is_a_spreadsheet_and_no_import_takes_one() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-csv-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("Budget.csv"), b"Item,Cost\r\nCaf\xe9,\xa34.50\r\n").unwrap();
    std::fs::write(files.join("photo.csv"), b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(files.join("long.csv"), vec![b'a'; protocol::import::MAX_TEXT_BYTES as usize + 1])
        .unwrap();
    std::fs::write(files.join("note.txt"), "hello").unwrap();
    let c = start(&dir.0, &files).await;
    let opened = session_stand_in(&dir.0).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});

    // Named or in a folder, an import passes it by.
    for paths in [json!([""]), json!(["Budget.csv", "note.txt"])] {
        call(&c, "import", json!({"source": source, "paths": paths})).await.unwrap();
        let s = finished(&c).await;
        assert_eq!((s.failed, s.ignored), (0, if paths[0] == "" { 3 } else { 1 }), "{:?}", s.errors);
    }
    assert!(docs(&c, "Spreadsheet").await.is_empty());

    let open = async |path: &str| call(&c, "open", json!({"source": source, "path": path})).await;
    let doc = open("Budget.csv").await.unwrap()["doc"].clone();
    let made = docs(&c, "Spreadsheet").await.pop().unwrap();
    assert_eq!(doc, made.id.as_str());
    assert_eq!(
        (&made.data["title"], &made.data["csv"]),
        (&json!("Budget"), &json!("Item,Cost\r\nCafé,£4.50\r\n"))
    );
    assert_eq!(made.data["source"]["path"], "Budget.csv");
    assert_eq!(open("Budget.csv").await.unwrap()["doc"], doc, "once");
    assert_eq!(opened.lock().unwrap().len(), 2);

    // Saved, it's a file in the database, which saving again replaces.
    let save = async |doc: &Value, text: &str| call(&c, "save_csv", json!({"doc": doc, "text": text})).await;
    let file = save(&doc, "Item,Cost\r\n").await.unwrap()["doc"].clone();
    assert_eq!(save(&doc, "Item\r\n").await.unwrap()["doc"], file);
    let kept = docs(&c, "SheetFile").await;
    assert_eq!((kept.len(), json!(kept[0].id)), (1, file.clone()));
    assert_eq!((&kept[0].data["title"], &kept[0].data["size"]), (&json!("Budget"), &json!(6)));
    assert_eq!(kept[0].data["spreadsheet"]["$link"], doc);
    assert_eq!(blob(&c, kept[0].data["blob"]["$blob"].as_str().unwrap()).await, b"Item\r\n");
    assert!(save(&file, "x").await.unwrap_err().to_string().contains("isn't a spreadsheet"));

    // As an Excel file it's another, named after it.
    let save =
        async |sheet: Value| call(&c, "save_excel", json!({"doc": doc, "book": {"sheets": [sheet]}})).await;
    let sheet = |v: f64| json!({"name": "Costs", "cells": {"A1": {"v": v}, "B1": {"v": v * 2.0, "f": "=A1*2"}}, "looks": {}, "widths": {}});
    let excel = save(sheet(1.0)).await.unwrap()["doc"].clone();
    assert_eq!(save(sheet(2.0)).await.unwrap()["doc"], excel);
    let kept = docs(&c, "SheetFile").await;
    assert_eq!(kept.len(), 2);
    let kept = kept.iter().find(|d| excel == d.id.as_str()).unwrap();
    assert_eq!((&kept.data["title"], &kept.data["type"]), (&json!("Budget"), &json!(protocol::import::XLSX)));
    let made =
        xlsx::read(&blob(&c, kept.data["blob"]["$blob"].as_str().unwrap()).await).unwrap().sheets.remove(0);
    assert_eq!((&*made.name, made.cells["B1"].formula.as_deref()), ("Costs", Some("=A1*2")));
    assert_eq!(made.cells["B1"].value, Some(xlsx::Value::Number(4.0)));
    assert!(save(json!({"cells": 1})).await.is_err());

    for (path, why) in [("photo.csv", "isn't a text file"), ("long.csv", "too long")] {
        let e = open(path).await.unwrap_err();
        assert!(e.to_string().contains(why), "{path}: {e}");
    }
}

/// `import_file` imports a file backupd sends, and opens nothing.
#[tokio::test]
async fn a_file_sent_from_another_computer_is_imported_and_not_opened() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-sent-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let c = start(&dir.0, &files).await;
    let backup = Client::connect(&dir.0.join("bus.sock")).await.unwrap();
    backup.claim(protocol::backup::SERVICE).await.unwrap();
    let send = async |who: &Client, bytes: &[u8], name: &str| {
        let fd = bus_client::service::memory_file(bytes).unwrap();
        let params = json!({"name": name, "from": "Josh's Mac"});
        who.request_with(protocol::import::SERVICE, "import_file", params, vec![fd], None).await
    };
    let readme = pdf::sample::pdf(&pdf::sample::Spec::default());
    assert_eq!(send(&c, &readme, "readme.pdf").await.unwrap_err().code(), "permission_denied");

    // Session isn't running: opening it would fail.
    let doc = send(&backup, &readme, "readme.pdf").await.unwrap().result["doc"].clone();
    let made = docs(&c, "Document").await.pop().unwrap();
    assert_eq!(doc, made.id.as_str());
    assert_eq!(made.data["source"]["from"], "Josh's Mac");
    assert_eq!(send(&backup, &readme, "again.pdf").await.unwrap().result["doc"], doc);

    // Refused for good, and another can be sent after it.
    let e = send(&backup, b"PK", "archive.zip").await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
    assert!(e.to_string().contains("isn't a kind of file"), "{e}");
    send(&backup, &readme, "readme.pdf").await.unwrap();
}

/// `save_pdf` makes the same document of a PDF as importing its file does, for printd
/// alone; again, it's the same one; and one that can't be read or stored leaves nothing.
#[tokio::test]
async fn a_pdf_is_saved_as_an_imported_one_is() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-savepdf-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let c = start(&dir.0, &files).await;
    let print = Client::connect(&dir.0.join("bus.sock")).await.unwrap();
    print.claim(protocol::print::SERVICE).await.unwrap();
    let save = async |who: &Client, bytes: &[u8], title: &str| {
        let fd = bus_client::service::memory_file(bytes).unwrap();
        let params = json!({"title": title, "from": "Mail"});
        let r = who.request_with(protocol::import::SERVICE, "save_pdf", params, vec![fd], None).await;
        r.map(|r| r.result["doc"].as_str().unwrap().to_owned())
    };
    let bytes = pdf::sample::pdf(&pdf::sample::Spec::default());
    assert_eq!(save(&c, &bytes, "x").await.unwrap_err().code(), "permission_denied");
    assert!(docs(&c, "Document").await.is_empty());

    let doc = save(&print, &bytes, "Re: 1/2 of ../it").await.unwrap();
    let made = docs(&c, "Document").await.pop().unwrap();
    assert_eq!(
        (made.id.as_str(), &made.data["pages"], &made.data["textPages"]),
        (&*doc, &json!(3), &json!(3))
    );
    assert!(made.data["thumbnail"]["$blob"].is_string());
    assert_eq!(blob(&c, made.data["blob"]["$blob"].as_str().unwrap()).await, bytes);
    let source = &made.data["source"];
    assert_eq!((&source["from"], &source["path"]), (&json!("Mail"), &json!("Re: 1-2 of ..-it.pdf")));
    let texts = docs(&c, "DocumentText").await;
    assert!(!texts.is_empty() && texts.iter().all(|t| t.data["document"]["$link"] == *doc));
    assert_eq!(finished(&c).await.total, 0, "it isn't an import");

    // Imported as a file, its document has the same fields and page texts.
    std::fs::write(files.join("it.pdf"), &bytes).unwrap();
    c.request(protocol::db::SERVICE, "delete", json!({"id": doc})).await.unwrap();
    for t in &texts {
        c.request(protocol::db::SERVICE, "delete", json!({"id": t.id})).await.unwrap();
    }
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    call(&c, "import", json!({"source": source, "paths": ["it.pdf"]})).await.unwrap();
    assert_eq!(finished(&c).await.imported, 1);
    let mut imported = docs(&c, "Document").await.pop().unwrap();
    imported.data["source"] = made.data["source"].clone();
    assert_eq!(imported.data, made.data);
    assert_eq!(docs(&c, "DocumentText").await.len(), texts.len());
    assert_eq!(save(&print, &bytes, "again").await.unwrap(), imported.id, "there already");
    assert_eq!(docs(&c, "Document").await.len(), 1);

    for bad in [&b"not a pdf"[..], b"%PDF-1.4\nno objects here"] {
        save(&print, bad, "bad").await.unwrap_err();
    }
    let none = print.request(protocol::import::SERVICE, "save_pdf", json!({"title": "x", "from": "y"})).await;
    assert_eq!(none.unwrap_err().code(), "bad_request");
    assert_eq!(docs(&c, "Document").await.len(), 1);
}

/// `save_capture` makes a photo of a picture of the screen, for the compositor alone;
/// the same picture again is the same photo.
#[tokio::test]
async fn a_picture_of_the_screen_is_saved_as_a_photo() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-capture-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let c = start(&dir.0, &files).await;
    let screen = Client::connect(&dir.0.join("bus.sock")).await.unwrap();
    screen.claim(protocol::scene::SERVICE).await.unwrap();
    let save = async |who: &Client, bytes: &[u8], name: &str| {
        let fd = bus_client::service::memory_file(bytes).unwrap();
        let params = json!({"name": name, "from": "Screenshot"});
        let r = who.request_with(protocol::import::SERVICE, "save_capture", params, vec![fd], None).await;
        r.map(|r| serde_json::from_value::<protocol::import::SavedCapture>(r.result).unwrap())
    };
    let name = "Screenshot 2026-12-31 at 16.10.05.png";
    assert_eq!(save(&c, &png(), name).await.unwrap_err().code(), "permission_denied");
    assert!(docs(&c, "Image").await.is_empty());

    let saved = save(&screen, &png(), name).await.unwrap();
    let made = docs(&c, "Image").await.pop().unwrap();
    assert_eq!(made.id, saved.doc);
    assert_eq!(made.data["blob"]["$blob"], json!(saved.blob));
    assert_eq!((&made.data["width"], &made.data["height"]), (&json!(3), &json!(2)));
    let source = &made.data["source"];
    assert_eq!((&source["from"], &source["path"]), (&json!("Screenshot"), &json!(name)));
    assert_eq!(blob(&c, &saved.blob).await, png());
    assert_eq!(finished(&c).await.total, 0, "it isn't an import");
    assert_eq!(save(&screen, &png(), "again.png").await.unwrap().doc, saved.doc, "there already");
    assert_eq!(docs(&c, "Image").await.len(), 1);

    save(&screen, b"plain text", "notes.txt").await.unwrap_err();
    assert_eq!(docs(&c, "Image").await.len(), 1);
}

/// `save_capture` makes a video of a recording, whose file it reads where it is.
#[tokio::test]
async fn a_recording_of_the_screen_is_saved_as_a_video() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-film-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let c = start(&dir.0, &files).await;
    let screen = Client::connect(&dir.0.join("bus.sock")).await.unwrap();
    screen.claim(protocol::scene::SERVICE).await.unwrap();
    let save = async |bytes: &[u8]| {
        let fd = bus_client::service::memory_file(bytes).unwrap();
        let params = json!({"name": "Screen Recording 2026-12-31.mp4", "from": "Screen Recording"});
        screen.request_with(protocol::import::SERVICE, "save_capture", params, vec![fd], None).await
    };
    save(b"not a film").await.unwrap_err();
    assert!(docs(&c, "Video").await.is_empty());

    let film = include_bytes!("../../videod/testdata/clip.mp4");
    let saved: protocol::import::SavedCapture =
        serde_json::from_value(save(film).await.unwrap().result).unwrap();
    let made = docs(&c, "Video").await.pop().unwrap();
    assert_eq!(made.id, saved.doc);
    assert_eq!(made.data["title"], json!("Screen Recording 2026-12-31"));
    assert_eq!(made.data["type"], json!("video/mp4"));
    assert_eq!(made.data["video"]["$blob"], json!(saved.blob));
    assert_eq!(made.data["source"]["from"], json!("Screen Recording"));
    assert_eq!(made.data["source"]["size"], json!(film.len()));
    assert!(made.data["duration"].as_f64().unwrap() > 0.0, "{:?}", made.data);
    assert_eq!(blob(&c, &saved.blob).await, film);
}

/// `copy_file` reads one file into a blob for the clipboard and imports
/// nothing; a folder, a path out of the source and a missing file are refused.
#[tokio::test]
async fn a_file_is_copied_in_as_a_blob_without_importing_it() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-copy-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(files.join("Trips")).unwrap();
    std::fs::write(files.join("Trips/plan.pdf"), b"%PDF-1.4 plan").unwrap();
    let c = start(&dir.0, &files).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    let got = call(&c, "copy_file", json!({"source": source, "path": "Trips/plan.pdf"})).await.unwrap();
    let got: protocol::import::CopiedFile = serde_json::from_value(got).unwrap();
    assert_eq!((got.name.as_str(), got.mime.as_str(), got.size), ("plan.pdf", "application/pdf", 13));
    assert_eq!(blob(&c, &got.blob).await, b"%PDF-1.4 plan");
    assert!(docs(&c, "PdfDocument").await.is_empty(), "nothing imported");
    for bad in ["Trips", "../files/Trips/plan.pdf", "Trips/gone.pdf"] {
        assert!(call(&c, "copy_file", json!({"source": source, "path": bad})).await.is_err(), "{bad}");
    }
}

/// `read_text` gives a file's text back and leaves nothing in the database; other
/// files, and files out of the source, are refused.
#[tokio::test]
async fn a_text_file_is_read_without_keeping_it() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-text-{}", std::process::id())));
    let files = dir.0.join("files");
    std::fs::create_dir_all(files.join("Exports")).unwrap();
    let csv = "Title,URL\nCaf\u{e9},https://cafe.example\n";
    std::fs::write(files.join("Exports/Passwords.csv"), csv).unwrap();
    std::fs::write(files.join("Exports/photo.csv"), [0xff, 0xd8, 0xff]).unwrap();
    let too_big = protocol::import::MAX_READ_TEXT_BYTES as usize + 1;
    std::fs::write(files.join("Exports/big.csv"), vec![b'a'; too_big]).unwrap();
    let c = start(&dir.0, &files).await;
    let source = json!({"dir": {"path": files.to_str().unwrap()}});
    let read = async |path: &str| call(&c, "read_text", json!({"source": source, "path": path})).await;
    assert_eq!(read("Exports/Passwords.csv").await.unwrap(), json!({"text": csv}));
    let blobs = std::fs::read_dir(dir.0.join("blobs")).map_or(0, |d| d.count());
    assert_eq!(blobs, 0, "no copy is kept");
    for bad in [
        "Exports",
        "../files/Exports/Passwords.csv",
        "Exports/gone.csv",
        "Exports/photo.csv",
        "Exports/big.csv",
    ] {
        assert!(read(bad).await.is_err(), "{bad}");
    }
}

/// `save_text` makes a new file on a USB drive and never replaces one, and
/// `delete_text` deletes an export and nothing else.
#[tokio::test]
async fn an_export_is_saved_to_a_drive_and_deleted() {
    let dir = TempDir(std::env::temp_dir().join(format!("importd-save-{}", std::process::id())));
    let drive = dir.0.join("files/drive");
    std::fs::create_dir_all(drive.join("Old")).unwrap();
    std::fs::write(drive.join("Old/Passwords.CSV"), "x").unwrap();
    std::fs::write(drive.join("photo.jpg"), "x").unwrap();
    let c = start(&dir.0, &dir.0.join("files")).await;
    let serial = call(&c, "drives", Value::Null).await.unwrap()["drives"][0]["serial"].clone();
    let save = async |name: &str, text: &str| {
        call(&c, "save_text", json!({"serial": serial, "name": name, "text": text})).await
    };
    save("Passwords.csv", "name,url\n").await.unwrap();
    assert_eq!(std::fs::read_to_string(drive.join("Passwords.csv")).unwrap(), "name,url\n");
    let e = save("Passwords.csv", "other").await.unwrap_err();
    assert!(e.to_string().contains("on the drive already"), "{e}");
    assert_eq!(std::fs::read_to_string(drive.join("Passwords.csv")).unwrap(), "name,url\n");
    for bad in ["", "..", "../out.csv", "Old/new.csv", "/x.csv", ".hidden.csv"] {
        assert!(save(bad, "x").await.is_err(), "{bad:?}");
    }

    let delete = async |path: &str| call(&c, "delete_text", json!({"serial": serial, "path": path})).await;
    delete("Old/Passwords.CSV").await.unwrap();
    assert!(!drive.join("Old/Passwords.CSV").exists());
    for bad in ["photo.jpg", "Old", "gone.csv", "../drive/Passwords.csv"] {
        assert!(delete(bad).await.is_err(), "{bad:?}");
    }
    assert!(drive.join("photo.jpg").exists() && drive.join("Passwords.csv").exists());
    let gone = json!({"serial": "1A2B-3C4D", "name": "a.csv", "text": ""});
    assert_eq!(call(&c, "save_text", gone).await.unwrap_err().code(), code::NOT_FOUND);
}
