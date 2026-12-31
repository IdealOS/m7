//! Something opened in an app that's running already (a document from Files, a link
//! from Mail) shows in a window that may be behind the others, and only the app can
//! bring it forward. So each app that says it opens things (its manifest's `opens` and
//! `schemes`) is run and sent one, and has to ask the compositor to raise its window.
//! Settings didn't: Mail's Settings… changed its section behind Mail, unseen.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use app_host::modules::App;
use app_host::runtime::{self, Program};
use bus_client::{Client, Incoming};
use protocol::bus::{BusError, code};
use serde_json::{Value, json};
use tokio::net::UnixListener;

/// Most time an app gets to start and raise its window.
const LONGEST: Duration = Duration::from_secs(20);
/// How often what's opened is sent again: some apps give the first a new window,
/// which is on top already.
const AGAIN: Duration = Duration::from_millis(500);

/// What an app opens, by the types and schemes in its manifest, each with the
/// document to put in the database for it.
fn opened(app: &Path) -> Vec<(String, Option<(String, Value)>)> {
    let package = std::fs::read_to_string(app.join("package.json")).unwrap_or_default();
    let package: Value = serde_json::from_str(&package).unwrap_or_default();
    let list = |key: &str| -> Vec<String> {
        let of = |v: &Value| v[key].as_array().cloned();
        let found = ["moxon", "idealos"].iter().find_map(|k| of(&package[k])).unwrap_or_default();
        found.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
    };
    let docs = list("opens").into_iter().map(|t| {
        let data = match t.as_str() {
            "Bookmark" => json!({"title": "A page", "url": "https://example.com/"}),
            "Email" => json!({"from": {"address": "ana@example.com"}, "date": 1, "threadId": "t1"}),
            "FeedItem" => json!({"feed": {"$link": "f1"}, "key": "k1", "title": "News"}),
            // The file's hash goes in once it's stored.
            "Document" => json!({"title": "A file", "type": "application/pdf", "blob": null}),
            "Image" => json!({"type": "image/png", "width": 1, "height": 1, "blob": null}),
            "Video" => json!({"title": "A film", "type": "video/mp4", "video": null}),
            _ => json!({"title": "A document", "name": "a document"}),
        };
        (t.clone(), Some((t, data)))
    });
    let urls = list("schemes").into_iter().map(|s| {
        let url = match s.as_str() {
            "settings" => "settings:mail".to_owned(),
            "mailto" => "mailto:ana@example.com".to_owned(),
            web => format!("{web}://example.com/"),
        };
        (url, None)
    });
    docs.chain(urls).collect()
}

/// Run `app`, send it `what` (with `doc` in the database), and wait for it to ask
/// for its window to come forward.
async fn comes_forward(app: PathBuf, what: String, doc: Option<(String, Value)>, dir: PathBuf) -> bool {
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let claim = async |name: &str| {
        let client = Client::connect(&socket).await.unwrap();
        client.claim(name).await.unwrap();
        client
    };

    let db_path = dir.join("test.db");
    let config = dbd::Config::beside(&db_path);
    let mut store = db::Store::open(&db_path).unwrap();
    let part = match doc {
        Some((doc_type, mut data)) => {
            for field in ["blob", "video"] {
                if data.get(field) == Some(&Value::Null) {
                    let blobs = db::Blobs::new(&config.blobs).unwrap();
                    let (hash, size) = blobs.write(&mut "Hello".as_bytes(), u64::MAX).unwrap();
                    store.add_blob(&hash, size).unwrap();
                    data[field] = json!({"$blob": hash});
                }
            }
            let made = store.create(&doc_type, data.as_object().unwrap(), "test").unwrap();
            json!({"doc": made.id, "type": doc_type})
        }
        None => json!({"doc": "", "type": "", "url": what}),
    };
    tokio::spawn(dbd::serve(claim(protocol::db::SERVICE).await, store, config));

    // Session, which only passes on what's opened.
    let session = claim(protocol::session::SERVICE).await;
    tokio::spawn(async move {
        let mut requests = session.take_requests().unwrap();
        let session = Arc::new(session);
        while let Some(incoming) = requests.next().await {
            let Incoming::Request { id, method, .. } = incoming else { continue };
            if method == protocol::session::method::OPENS {
                let (session, part) = (session.clone(), part.clone());
                tokio::spawn(async move {
                    while session.stream(id, part.clone()).await.is_ok() {
                        tokio::time::sleep(AGAIN).await;
                    }
                });
                continue;
            }
            let e = BusError { code: code::BAD_REQUEST.into(), message: "not in this test".into() };
            let _ = session.respond(id, Err(e)).await;
        }
    });

    // Web's pages, which there's no room for: Web runs without one, and quits with no
    // such service.
    let web = claim(protocol::web::SERVICE).await;
    tokio::spawn(async move {
        let mut requests = web.take_requests().unwrap();
        while let Some(incoming) = requests.next().await {
            let Incoming::Request { id, .. } = incoming else { continue };
            let e = BusError { code: "limit_exceeded".into(), message: "no room".into() };
            let _ = web.respond(id, Err(e)).await;
        }
    });

    // The compositor, which opens windows and hears which come forward.
    let raised = Arc::new(AtomicBool::new(false));
    let compositor = claim(protocol::scene::SERVICE).await;
    tokio::spawn({
        let raised = raised.clone();
        async move {
            let windows = AtomicU64::new(1);
            let mut requests = compositor.take_requests().unwrap();
            while let Some(incoming) = requests.next().await {
                let Incoming::Request { id, method, stream, .. } = incoming else { continue };
                if method == protocol::scene::method::OPEN_WINDOW {
                    let window = windows.fetch_add(1, Ordering::Relaxed);
                    let part = json!({"kind": "opened", "window": window, "width": 900, "height": 600});
                    let _ = compositor.stream(id, part).await;
                } else if method == protocol::scene::method::RAISE_WINDOW {
                    raised.store(true, Ordering::Relaxed);
                    let _ = compositor.respond(id, Ok(json!({"raised": true}))).await;
                } else if !stream {
                    let _ = compositor.respond(id, Ok(json!({}))).await;
                }
            }
        }
    });

    // The app, on a thread of its own, which is left running: some never end.
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async move {
            let bus = Client::connect(&socket).await.unwrap();
            let program = Program::Sources(App::from_dir(&app).unwrap());
            if let Err(e) = runtime::run_program(bus, program, None).await {
                eprintln!("{} ended: {e}", app.display());
            }
        })
    });
    let until = Instant::now() + LONGEST;
    while !raised.load(Ordering::Relaxed) && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    raised.load(Ordering::Relaxed)
}

#[tokio::test]
async fn apps_come_forward_with_whats_opened_in_them() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("ah-opens-{}", std::process::id()));
    let mut asked = Vec::new();
    for app in std::fs::read_dir(repo.join("apps")).unwrap().map(|e| e.unwrap().path()) {
        for (what, doc) in opened(&app) {
            let name = format!("{} with {what}", app.file_name().unwrap().to_string_lossy());
            let own = dir.join(asked.len().to_string());
            asked.push((name, tokio::spawn(comes_forward(app.clone(), what, doc, own))));
        }
    }
    assert!(asked.len() >= 14, "{}", asked.len());
    let mut behind = Vec::new();
    for (name, app) in asked {
        if !app.await.unwrap() {
            behind.push(name);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(behind.is_empty(), "stayed behind: {behind:#?}");
}
