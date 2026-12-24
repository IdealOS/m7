//! A throwaway vault to try the app against: a real backup server on a local port,
//! and a pretend IdealOS device that set the vault up and syncs every two seconds.
//! It prints what the app's join form asks for, then the device's to-dos and notes
//! whenever they change. It has a few made-up photos in an album, a PDF and a sound too,
//! with their files in the vault, and sends one more photo a while later. Each line typed
//! here becomes a to-do on the device, or, if it starts with "note ", the new first line
//! of its note.
//!
//! On a Mac there's a pretend device to lend the mouse and keyboard to as well, called
//! "Pretend device", which the app finds on the network. It says what it's given. Type
//! "allow" to allow the Mac there once it asks, "end" to take control back, and "remove"
//! to forget the Mac.
//!
//! ```sh
//! cargo run --example test-vault -- DIR
//! ```
//!
//! `DIR` must not exist yet: the server's files and the device's database go there.
//! The server speaks plain http, so the app must be a debug build started with
//! `IDEALOS_TODO_ALLOW_HTTP=1`.

#[cfg(target_os = "macos")]
#[path = "support/device.rs"]
mod device;

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use backup_crypto::KdfParams;
use backup_crypto::sync::SyncKeys;
use backup_server::registry::{self, Invite, RegistryFile, Role, Vault};
use backup_server::server::{self, Config, Server};
use backupd::offsite::files;
use backupd::offsite::run::Source;
use backupd::offsite::set_up;
use backupd::offsite::state::State;
use backupd::offsite::sync::sync_once;
use protocol::db::Query;
use serde_json::{Map, Value, json};

/// Weak on purpose: the vault holds only made-up things.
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

/// A blob reference to `bytes`, which it stores.
fn file(store: &mut db::Store, blobs: &db::Blobs, bytes: &[u8]) -> Value {
    let (hash, size) = blobs.write(&mut &bytes[..], u64::MAX).expect("a blob");
    store.add_blob(&hash, size).expect("a blob");
    json!({"$blob": hash})
}

/// A made-up picture, a PNG: a sun over the sea, in colours of its own.
fn picture(n: u32, width: u32, height: u32) -> Vec<u8> {
    let colour = |k: u32| ((n * 67 + k * 91) % 160) as f32;
    let (sun_x, sun_y) = (width as f32 * (0.2 + 0.1 * (n % 7) as f32), height as f32 * 0.35);
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let down = y as f32 / height as f32;
            let far = ((x as f32 - sun_x).powi(2) + (y as f32 - sun_y).powi(2)).sqrt() / height as f32;
            for k in 0..3 {
                let light = if far < 0.1 {
                    250.0
                } else if down > 0.65 {
                    colour(k) * (1.3 - down)
                } else {
                    colour(k) + 90.0 * down
                };
                pixels.push(light as u8);
            }
        }
    }
    let mut out = Vec::new();
    let mut png = png::Encoder::new(&mut out, width, height);
    png.set_color(png::ColorType::Rgb);
    png.write_header().and_then(|mut w| w.write_image_data(&pixels)).expect("a picture");
    out
}

/// A PDF of one page that says `text`.
fn pdf(text: &str) -> Vec<u8> {
    let words = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{words}\nendstream", words.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut out = "%PDF-1.4\n".to_owned();
    let mut starts = Vec::new();
    for (n, object) in objects.iter().enumerate() {
        starts.push(out.len());
        out += &format!("{} 0 obj\n{object}\nendobj\n", n + 1);
    }
    let table = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for start in starts {
        out += &format!("{start:010} 00000 n \n");
    }
    out += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", objects.len() + 1);
    out.into_bytes()
}

/// Two seconds of a falling note, as a WAV.
fn sound() -> Vec<u8> {
    const RATE: u32 = 22_050;
    let samples: Vec<u8> = (0..2 * RATE)
        .flat_map(|n| {
            let t = n as f32 / RATE as f32;
            let wave = (t * (440.0 - 60.0 * t) * std::f32::consts::TAU).sin() * (1.0 - t / 2.0);
            ((wave * 9000.0) as i16).to_le_bytes()
        })
        .collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + samples.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    // PCM, one channel, 16 bits.
    out.extend([1, 0, 1, 0]);
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend((samples.len() as u32).to_le_bytes());
    out.extend(samples);
    out
}

/// Made-up photo `n`, taken `n` days ago; every fourth is turned.
fn photo(store: &mut db::Store, blobs: &db::Blobs, n: u32) -> String {
    let (width, height) = if n.is_multiple_of(3) { (900, 1200) } else { (1200, 800) };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("a time").as_millis();
    let mut image = json!({
        "caption": format!("Made-up view {}", n + 1),
        "blob": file(store, blobs, &picture(n, width, height)),
        "thumb": file(store, blobs, &picture(n, width / 4, height / 4)),
        "type": "image/png", "width": width, "height": height,
        "taken": now as i64 - i64::from(n) * 86_400_000,
    });
    if n % 4 == 1 {
        image["turn"] = json!(1);
    }
    store.create("Image", image.as_object().expect("an object"), "test").expect("a photo").id
}

/// The device's made-up library.
fn fill_library(store: &mut db::Store, blobs: &db::Blobs) {
    let photos: Vec<Value> = (0..12).map(|n| json!({"$link": photo(store, blobs, n)})).collect();
    let about = "A made-up document";
    let docs = [
        ("Album", json!({"name": "Pretend places", "photos": photos[..5]})),
        (
            "Document",
            json!({"title": about, "author": "Nobody", "pages": 1, "type": "application/pdf", "blob": file(store, blobs, &pdf(about))}),
        ),
        (
            "Track",
            json!({"title": "A falling note", "artist": "Nobody", "album": "Pretend music", "duration": 2, "audio": file(store, blobs, &sound())}),
        ),
        // It says it's a photo: the app must refuse to open it.
        (
            "Image",
            json!({"caption": "A script, not a photo", "blob": file(store, blobs, b"#!/bin/sh\necho no\n")}),
        ),
    ];
    for (doc_type, data) in docs {
        store.create(doc_type, data.as_object().expect("an object"), "test").expect("a document");
    }
}

/// Tell the vault where the files are, sending what it hasn't got.
fn share(dir: &Path, blobs: &db::Blobs, keys: &backupd::offsite::Keys) {
    let mut state = State::open(&dir.join("device-offsite.db")).expect("the device's record");
    let source = Source { db: &dir.join("device.db"), blobs: blobs.dir(), passwords: None };
    match files::share(&source, &keys.vault, &keys.client(0), &mut state) {
        Ok(0) => {}
        Ok(n) => println!("Sent {n} files."),
        Err(e) => eprintln!("sharing files: {e}"),
    }
}

/// A device to lend the mouse and keyboard to, on any free port, saying what happens there.
#[cfg(target_os = "macos")]
fn lend_to(dir: &Path, keys: &backupd::offsite::Keys) -> device::Device {
    use device::{Device, Does, Seen};
    use protocol::scene::ControlEvent;
    let (tell, seen) = mpsc::channel();
    let free = std::net::TcpListener::bind("0.0.0.0:0").and_then(|l| l.local_addr()).expect("a free port");
    let shared = *keys.vault.computers_key();
    let device = Device::start(dir.join("control"), free, "Pretend device", shared, true, tell);
    device.does(Does::TurnOn(true));
    std::thread::spawn(move || {
        // Movement comes a hundred times a second.
        let mut told = Instant::now();
        for s in seen {
            match s {
                Seen::Computers(list) => {
                    for (name, _) in list.iter().filter(|(_, allowed)| !allowed) {
                        println!("{name} asks for control: type \"allow\"");
                    }
                }
                Seen::Started => println!("The mouse and keyboard are here."),
                Seen::Ended => println!("They're gone again."),
                Seen::Given(ControlEvent::Motion { .. } | ControlEvent::Scroll { .. }, (x, y)) => {
                    if told.elapsed() > Duration::from_millis(300) {
                        told = Instant::now();
                        println!("  pointer at {x:.0}, {y:.0}");
                    }
                }
                Seen::Given(e, _) => println!("  {e:?}"),
            }
        }
    });
    device
}

/// How long until the device takes another photo.
const ONE_MORE: Duration = Duration::from_secs(30);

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
    store
        .set_sync_types(&["Todo", "Project", "Area", "TextDocument", "Document", "Image", "Album", "Track"])
        .expect("the synced types");
    let mut made = 0;
    for title in ["Water the test plants", "Buy pretend milk", "Call nobody"] {
        made += 1;
        store.create("Todo", &todo(title, made), "test").expect("a to-do");
    }

    let note = json!({"title": "A pretend trip", "body": "Pack 🧦 socks\nBook a train", "format": "plain"});
    let note = store.create("TextDocument", note.as_object().expect("an object"), "test").expect("a note").id;

    let blobs = db::Blobs::new(dir.join("blobs")).expect("the device's files");
    fill_library(&mut store, &blobs);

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

    #[cfg(target_os = "macos")]
    let lent = lend_to(&dir, &keys);

    let sync_keys = SyncKeys::new(&keys.vault);
    let (mut cursor, mut shown) = (0, Vec::new());
    let (started, mut one_more) = (Instant::now(), true);
    loop {
        for line in typed.try_iter().filter(|l| !l.trim().is_empty()) {
            #[cfg(target_os = "macos")]
            if let Some(does) = match line.trim() {
                "allow" => Some(device::Does::Allow),
                "end" => Some(device::Does::TakeBack),
                "remove" => Some(device::Does::Remove),
                _ => None,
            } {
                lent.does(does);
                continue;
            }
            if let Some(text) = line.strip_prefix("note ") {
                store.splice(&note, "body", 0, 0, &format!("{text}\n"), "test").expect("an edit");
                continue;
            }
            made += 1;
            store.create("Todo", &todo(line.trim(), made), "test").expect("a to-do");
        }
        if one_more && started.elapsed() > ONE_MORE {
            photo(&mut store, &blobs, 12);
            one_more = false;
        }
        match sync_once(&keys.client(0), &sync_keys, &mut store, cursor) {
            Ok(done) => cursor = done.cursor,
            Err(e) => eprintln!("sync: {e}"),
        }
        share(&dir, &blobs, &keys);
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
