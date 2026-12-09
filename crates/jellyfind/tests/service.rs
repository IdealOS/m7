//! jellyfind with dbd and secretsd on a real broker, talking to the pretend
//! server: sign in, sync the library into documents with their posters, sync
//! again and fetch nothing new, notice an item the server dropped, and sign out.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bus_client::{CallError, Client};
use jellyfind::fake::Fake;
use protocol::db::Doc;
use protocol::jellyfin::{ITEM_TYPE, SERVER_TYPE, SERVICE, Status};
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
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let path = dir.join("idealos.db");
    let db_bus = Client::connect(&socket).await.unwrap();
    db_bus.claim(protocol::db::SERVICE).await.unwrap();
    tokio::spawn(dbd::serve(db_bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
    let secrets_bus = Client::connect(&socket).await.unwrap();
    secrets_bus.claim(protocol::secrets::SERVICE).await.unwrap();
    tokio::spawn(secretsd::serve(secrets_bus, secretsd::Store::open_in_memory(&[7; 32]).unwrap()));
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(SERVICE).await.unwrap();
    tokio::task::spawn_local(jellyfind::serve(bus, fake));
    Client::connect(&socket).await.unwrap()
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
            // Every item has its poster, a blob the database holds.
            assert_eq!(fake.posters.load(Ordering::Relaxed), 13);
            for d in &items {
                let hash = d.data["poster"].as_str().unwrap();
                let info =
                    c.request(protocol::db::SERVICE, "blob_info", json!({"hash": hash})).await.unwrap();
                assert!(info["size"].as_u64().unwrap() > 0);
            }

            // Again: nothing changed, so nothing is fetched or written.
            let before = jellyfind::now_ms();
            call(&c, "sync", Value::Null).await.unwrap();
            synced(&c, before).await;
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
