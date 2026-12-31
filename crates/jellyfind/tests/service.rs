//! jellyfind with dbd and secretsd on a real broker, talking to the pretend
//! server: sign in, sync the library into documents with their posters, sync
//! again and fetch nothing new, notice an item the server dropped, and sign out.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bus_client::{CallError, Client, Incoming};
use jellyfind::api::Report;
use jellyfind::fake::Fake;
use protocol::db::Doc;
use protocol::jellyfin::{ITEM_TYPE, SERVER_TYPE, SERVICE, Status};
use protocol::video::Decodes;
use serde_json::{Value, json};
use tokio::net::UnixListener;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir() -> TempDir {
    let dir = std::env::temp_dir().join(format!(
        "jellyfind-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// A broker, dbd, secretsd and jellyfind with `fake`; a client of them.
async fn start(dir: &std::path::Path, fake: Arc<Fake>) -> Client {
    start_with_socket(dir, fake).await.0
}

async fn start_with_socket(dir: &std::path::Path, fake: Arc<Fake>) -> (Client, PathBuf) {
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let path = dir.join("moxon.db");
    let db_bus = Client::connect(&socket).await.unwrap();
    db_bus.claim(protocol::db::SERVICE).await.unwrap();
    tokio::spawn(dbd::serve(db_bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
    let secrets_bus = Client::connect(&socket).await.unwrap();
    secrets_bus.claim(protocol::secrets::SERVICE).await.unwrap();
    tokio::spawn(secretsd::serve(secrets_bus, secretsd::Store::open_in_memory(&[7; 32]).unwrap()));
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(SERVICE).await.unwrap();
    tokio::task::spawn_local(jellyfind::serve(bus, fake));
    (Client::connect(&socket).await.unwrap(), socket)
}

async fn call(c: &Client, method: &str, params: Value) -> Result<Value, CallError> {
    c.request(SERVICE, method, params).await
}

async fn docs(c: &Client, doc_type: &str) -> Vec<Doc> {
    let v =
        c.request(protocol::db::SERVICE, "query", json!({"type": doc_type, "limit": 1000})).await.unwrap();
    serde_json::from_value(v["docs"].clone()).unwrap()
}

/// The server document once a sync has finished after `after` (ms).
async fn synced(c: &Client, after: i64) -> Doc {
    for _ in 0..500 {
        if let Some(d) = docs(c, SERVER_TYPE).await.into_iter().next()
            && d.data.get("lastSync").and_then(Value::as_i64).is_some_and(|t| t >= after)
            && d.data.get("syncing").is_none()
        {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the sync never finished");
}

fn by_jid<'a>(items: &'a [Doc], jid: &str) -> &'a Doc {
    items.iter().find(|d| d.data["jid"] == jid).unwrap_or_else(|| panic!("no {jid}"))
}

#[tokio::test]
async fn a_library_is_synced_and_forgotten() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = temp_dir();
            let fake = Arc::new(Fake::sample());
            let c = start(&dir.0, fake.clone()).await;

            let s: Status = serde_json::from_value(call(&c, "status", Value::Null).await.unwrap()).unwrap();
            assert!(!s.signed_in);
            assert_eq!(call(&c, "sync", Value::Null).await.unwrap_err().code(), "signed_out");

            let wrong = json!({"address": "tv.local:8096", "user": "demo", "password": "nope"});
            assert_eq!(call(&c, "login", wrong).await.unwrap_err().code(), "denied");
            let bad = json!({"address": "ftp://tv", "user": "demo", "password": "demo"});
            assert_eq!(call(&c, "login", bad).await.unwrap_err().code(), "bad_request");

            let before = jellyfind::now_ms();
            let login = json!({"address": "tv.local:8096/web/", "user": "demo", "password": "demo"});
            let s: Status = serde_json::from_value(call(&c, "login", login).await.unwrap()).unwrap();
            assert!(s.signed_in);
            assert_eq!(s.address.as_deref(), Some("http://tv.local:8096"));
            assert_eq!(s.server_name.as_deref(), Some("Living room"));

            let server = synced(&c, before).await;
            assert_eq!(server.data["address"], "http://tv.local:8096");
            assert_eq!(server.data["user"], "demo");
            assert!(server.data.get("error").is_none());

            let items = docs(&c, ITEM_TYPE).await;
            // Two libraries (not the music one), four films, a series, two seasons and four episodes.
            assert_eq!(items.len(), 13, "{:?}", items.iter().map(|d| &d.data["jid"]).collect::<Vec<_>>());
            assert!(items.iter().all(|d| d.data["jid"] != "lib-music"));
            let started = by_jid(&items, "m2");
            assert_eq!(started.data["kind"], "movie");
            assert_eq!(started.data["library"], "lib-movies");
            assert_eq!(started.data["position"], 1860.0);
            assert_eq!(started.data["runtime"], 5760.0);
            let ep = by_jid(&items, "e12");
            assert_eq!(
                (&ep.data["series"], &ep.data["season"], &ep.data["index"]),
                (&json!("show"), &json!("s1"), &json!(2))
            );
            assert_eq!(by_jid(&items, "lib-shows").data["collection"], "tvshows");
            assert_eq!(by_jid(&items, "e11").data["nextUp"], 0);
            assert!(ep.data.get("nextUp").is_none());
            // Every item has its poster, a blob the database holds.
            assert_eq!(fake.posters.load(Ordering::Relaxed), 13);
            for d in &items {
                let hash = d.data["poster"].as_str().unwrap();
                let info =
                    c.request(protocol::db::SERVICE, "blob_info", json!({"hash": hash})).await.unwrap();
                assert!(info["size"].as_u64().unwrap() > 0);
            }

            // Again: nothing changed, so nothing is fetched or written. A watch
            // hears it go, in libraries; the document never holds progress.
            let mut watch =
                c.request_stream(protocol::jellyfin::SERVICE, "watch", Value::Null).await.unwrap();
            let first: protocol::jellyfin::Status =
                serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
            assert!(first.signed_in && first.progress.is_none(), "{first:?}");
            let before = jellyfind::now_ms();
            call(&c, "sync", Value::Null).await.unwrap();
            let server = synced(&c, before).await;
            assert!(server.data.get("progress").is_none(), "{:?}", server.data);
            // (A quick sync's parts run together: the last says it's done.)
            loop {
                let part = tokio::time::timeout(Duration::from_secs(5), watch.next()).await.expect("a part");
                let now: protocol::jellyfin::Status = serde_json::from_value(part.unwrap().unwrap()).unwrap();
                if let Some(p) = &now.progress {
                    assert!(now.syncing && p.unit == protocol::progress::Unit::Items, "{now:?}");
                }
                if !now.syncing && now.last_sync.is_some_and(|t| t >= before) {
                    assert!(now.progress.is_none(), "done: {now:?}");
                    break;
                }
            }
            drop(watch);
            assert_eq!(fake.posters.load(Ordering::Relaxed), 13);
            let again = docs(&c, ITEM_TYPE).await;
            assert_eq!(
                again.iter().map(|d| d.updated).collect::<Vec<_>>(),
                items.iter().map(|d| d.updated).collect::<Vec<_>>()
            );

            // The server drops a film and the user finishes another.
            {
                let mut lib = fake.library.lock().unwrap();
                lib[0].1.retain(|i| i.id != "m4");
                lib[0].1.iter_mut().find(|i| i.id == "m2").unwrap().user_data =
                    Some(jellyfind::api::UserData { played: true, playback_position_ticks: 0 });
            }
            let before = jellyfind::now_ms();
            call(&c, "sync", Value::Null).await.unwrap();
            synced(&c, before).await;
            let items = docs(&c, ITEM_TYPE).await;
            assert_eq!(items.len(), 12);
            let m2 = by_jid(&items, "m2");
            assert_eq!(m2.data["played"], true);
            assert!(m2.data.get("position").is_none(), "finished: no place to resume from");

            // Signing out tells the server and forgets everything.
            let s: Status = serde_json::from_value(call(&c, "logout", Value::Null).await.unwrap()).unwrap();
            assert!(!s.signed_in);
            assert_eq!(fake.logouts.load(Ordering::Relaxed), 1);
            assert!(docs(&c, ITEM_TYPE).await.is_empty());
            assert!(docs(&c, SERVER_TYPE).await.is_empty());
        })
        .await;
}

#[tokio::test]
async fn an_items_file_is_described_without_the_server() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = temp_dir();
            let c = start(&dir.0, Arc::new(Fake::sample())).await;
            let out = call(&c, "describe", json!({"item": "m1"})).await.unwrap_err();
            assert_eq!(out.code(), "signed_out");
            let before = jellyfind::now_ms();
            let login = json!({"address": "tv.local:8096", "user": "demo", "password": "demo"});
            call(&c, "login", login).await.unwrap();
            synced(&c, before).await;

            let d = call(&c, "describe", json!({"item": "m4"})).await.unwrap();
            assert_eq!((&d["container"], &d["bitrate"]), (&json!("mkv"), &json!(2_000_000)));
            assert_eq!((&d["picture"]["codec"], &d["picture"]["width"]), (&json!("hevc"), &json!(3840)));
            assert_eq!(d["sound"], json!([{"codec": "eac3"}]));
            let all = d.to_string();
            assert!(!all.contains("tv.local") && !all.contains("fake-token"), "{all}");
            assert!(call(&c, "describe", json!({"item": "none"})).await.is_err());
        })
        .await;
}

#[tokio::test]
async fn an_item_is_played_and_the_server_told() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = temp_dir();
            let fake = Arc::new(Fake::sample());
            let (c, socket) = start_with_socket(&dir.0, fake.clone()).await;
            let video = Client::connect(&socket).await.unwrap();
            video.claim(protocol::video::SERVICE).await.unwrap();
            // What the device's decoder takes, as videod says it.
            let decodes = Rc::new(Cell::new(Decodes::PI_4));
            let (says, mut asked, answers) = (decodes.clone(), video.take_requests().unwrap(), video.clone());
            tokio::task::spawn_local(async move {
                while let Some(asked) = asked.next().await {
                    let Incoming::Request { id, method, .. } = asked else { continue };
                    assert_eq!(method, "decodes");
                    let _ = answers.respond(id, Ok(serde_json::to_value(says.get()).unwrap())).await;
                }
            });

            assert_eq!(call(&c, "play", json!({"item": "m1"})).await.unwrap_err().code(), "signed_out");
            let before = jellyfind::now_ms();
            let login = json!({"address": "tv.local:8096", "user": "demo", "password": "demo"});
            call(&c, "login", login).await.unwrap();
            synced(&c, before).await;

            // A film half watched: a ticket, and where to carry on from.
            let p = call(&c, "play", json!({"item": "m2"})).await.unwrap();
            assert_eq!(p["position"], 1860.0);
            assert!(p.get("warning").is_none());
            let ticket = p["ticket"].as_str().unwrap().to_string();
            // Only videod may redeem it, and only once.
            let other = c.request(SERVICE, "redeem", json!({"ticket": ticket})).await.unwrap_err();
            assert_eq!(other.code(), "permission_denied");
            let r = video.request(SERVICE, "redeem", json!({"ticket": ticket})).await.unwrap();
            let url = r["url"].as_str().unwrap();
            assert!(url.starts_with("http://tv.local:8096/Videos/m2/stream?static=true"), "{url}");
            assert!(url.contains("mediaSourceId=ms-m2") && url.contains("api_key="), "{url}");
            assert!(r.get("sound").is_none(), "its AAC plays as it is");
            assert!(video.request(SERVICE, "redeem", json!({"ticket": ticket})).await.is_err());

            // Where playing is goes to the server, and the place is kept.
            call(&c, "progress", json!({"item": "m2", "position": 1900.0, "paused": false})).await.unwrap();
            call(&c, "progress", json!({"item": "m2", "position": 1910.5, "paused": true})).await.unwrap();
            call(&c, "stopped", json!({"item": "m2", "position": 2000.25, "paused": false})).await.unwrap();
            let reports = fake.reports.lock().unwrap().clone();
            assert_eq!(
                reports.iter().map(|r| r.0).collect::<Vec<_>>(),
                [Report::Started, Report::Progress, Report::Stopped]
            );
            assert_eq!(reports[1].1["PositionTicks"], 19_105_000_000i64);
            assert_eq!(reports[1].1["IsPaused"], true);
            assert_eq!(reports[2].1["PlaySessionId"], "ps-m2");
            let items = docs(&c, ITEM_TYPE).await;
            assert_eq!(by_jid(&items, "m2").data["position"], 2000.25);
            assert_eq!(
                call(&c, "progress", json!({"item": "m2", "position": 1.0, "paused": false}))
                    .await
                    .unwrap_err()
                    .code(),
                "bad_request"
            );

            // Watched to the end: played, nowhere to resume.
            call(&c, "play", json!({"item": "m1"})).await.unwrap();
            call(&c, "stopped", json!({"item": "m1", "position": 99999.0, "paused": false})).await.unwrap();
            let items = docs(&c, ITEM_TYPE).await;
            assert_eq!(by_jid(&items, "m1").data["played"], true);
            assert!(by_jid(&items, "m1").data.get("position").is_none());

            // The same film where the device has no decoder for it: converted.
            decodes.set(Decodes { h264: None, ..Decodes::PI_4 });
            assert_eq!(call(&c, "play", json!({"item": "m2"})).await.unwrap()["converted"], true);
            decodes.set(Decodes::PI_4);
            assert_eq!(call(&c, "play", json!({"item": "m2"})).await.unwrap()["converted"], false);

            // 4K HDR HEVC the server converts, from where it's to play, with its sound
            // in a session of its own.
            let p = call(&c, "play", json!({"item": "m4", "start": 600.0})).await.unwrap();
            assert_eq!(p["converted"], true);
            let r = video.request(SERVICE, "redeem", json!({"ticket": p["ticket"]})).await.unwrap();
            assert!(r["url"].as_str().unwrap().starts_with("http://tv.local:8096/videos/m4/master.m3u8?"));
            assert_eq!(r["live"], json!({"start": 600.0, "sound": true}));
            assert!(r["sound"]["url"].as_str().unwrap().contains("PlaySessionId=pc-m4-sound"), "{r}");
            call(&c, "stopped", json!({"item": "m4", "position": 610.0, "paused": false})).await.unwrap();
            let last = fake.reports.lock().unwrap().last().unwrap().1.clone();
            assert_eq!((&last["PlayMethod"], &last["PlaySessionId"]), (&json!("Transcode"), &json!("pc-m4")));
            // One that won't isn't played, with words for the user.
            fake.converts.store(false, Ordering::Relaxed);
            let e = call(&c, "play", json!({"item": "m4"})).await.unwrap_err();
            assert_eq!(e.code(), "not_playable");
            assert!(e.to_string().contains("doesn't let this user"), "{e}");
            fake.converts.store(true, Ordering::Relaxed);

            // And one that should have played as it is, but didn't.
            let p = call(&c, "play", json!({"item": "m1", "convert": true})).await.unwrap();
            assert_eq!(p["converted"], true);

            // Tracks: the other sound the server gives apart, the picture as it is.
            let p = call(&c, "play", json!({"item": "m2", "audio": 2})).await.unwrap();
            assert_eq!(p["audio_tracks"][1], json!({"index": 2, "label": "Norwegian - AAC - Stereo"}));
            assert_eq!(p["subtitle_tracks"], json!([{"index": 3, "label": "English - SUBRIP"}]));
            assert_eq!(p["sound_converted"], "mp3", "not the file's own sound track");
            assert_eq!((&p["audio"], &p["converted"]), (&json!(2), &json!(false)));
            let r = video.request(SERVICE, "redeem", json!({"ticket": p["ticket"]})).await.unwrap();
            assert!(r.get("live").is_none());
            assert!(r["sound"]["url"].as_str().unwrap().contains("AudioStreamIndex=2"), "{r}");
            // Subtitles are drawn into the picture, which has it converted.
            let p = call(&c, "play", json!({"item": "m2", "subtitle": 3})).await.unwrap();
            assert_eq!((&p["subtitle"], &p["converted"]), (&json!(3), &json!(true)));
            let asked = fake.converted.lock().unwrap().last().unwrap().clone();
            assert_eq!((asked.audio, asked.subtitle), (Some(1), Some(3)));
            for odd in [json!({"item": "m2", "subtitle": 9}), json!({"item": "m2", "audio": 0})] {
                assert_eq!(call(&c, "play", odd).await.unwrap_err().code(), "not_playable");
            }
            // AC-3 sound the server converts, while the picture comes as it is.
            let ep = call(&c, "play", json!({"item": "e11"})).await.unwrap();
            assert!(ep.get("warning").is_none());
            assert!(ep.get("position").is_none());
            let r = video.request(SERVICE, "redeem", json!({"ticket": ep["ticket"]})).await.unwrap();
            assert!(r["url"].as_str().unwrap().contains("/Videos/e11/stream?static=true"));
            let sound = r["sound"]["url"].as_str().unwrap();
            assert!(sound.starts_with("http://tv.local:8096/Audio/e11/stream.mp3?"), "{sound}");
            assert!(
                sound.contains("AudioStreamIndex=1") && sound.contains("PlaySessionId=ps-e11"),
                "{sound}"
            );
            assert_eq!(r["sound"]["start"], "StartTimeTicks");
            call(&c, "stopped", json!({"item": "e11", "position": 10.0, "paused": true})).await.unwrap();
            let last = fake.reports.lock().unwrap().last().unwrap().1.clone();
            assert_eq!(last["PlayMethod"], "Transcode");

            // An episode watched to its end: the next one is next up at once, without a sync.
            *fake.next.lock().unwrap() = vec!["e12".into()];
            call(&c, "play", json!({"item": "e11"})).await.unwrap();
            call(&c, "stopped", json!({"item": "e11", "position": 2519.0, "paused": false})).await.unwrap();
            let items = docs(&c, ITEM_TYPE).await;
            assert_eq!(by_jid(&items, "e11").data["played"], true);
            assert!(by_jid(&items, "e11").data.get("nextUp").is_none());
            assert_eq!(by_jid(&items, "e12").data["nextUp"], 0);
        })
        .await;
}
