//! Something opened in an app that's running already (a document from Files, a link
//! from Mail) shows in a window that may be behind the others, and only the app can
//! bring it forward. So each app that says it opens things (its manifest's `opens` and
//! `schemes`) is run and sent one, and has to ask the compositor to raise its window.
//! Settings didn't: Mail's Settings… changed its section behind Mail, unseen.
//!
//! Then its windows are closed, and it has to end. One that goes on listening with no
//! window is sent the next thing opened too, and shows it nowhere: Edit in Photos did
//! nothing once Markup had been closed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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
/// for its window to come forward, then close its windows and wait for it to end.
/// What it didn't do, if anything.
async fn goes_wrong(
    app: PathBuf,
    what: String,
    doc: Option<(String, Value)>,
    dir: PathBuf,
) -> Option<&'static str> {
    let app_reopens = app.ends_with("editor");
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

    let raised = Arc::new(AtomicBool::new(false));
    // Session, which only passes on what's opened, until the app has come forward.
    let session = claim(protocol::session::SERVICE).await;
    let heard = raised.clone();
    tokio::spawn(async move {
        let mut requests = session.take_requests().unwrap();
        let session = Arc::new(session);
        while let Some(incoming) = requests.next().await {
            let Incoming::Request { id, method, .. } = incoming else { continue };
            if method == protocol::session::method::OPENS {
                let (session, part, heard) = (session.clone(), part.clone(), heard.clone());
                tokio::spawn(async move {
                    while !heard.load(Ordering::Relaxed) && session.stream(id, part.clone()).await.is_ok() {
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
    let compositor = Arc::new(claim(protocol::scene::SERVICE).await);
    let open: Arc<Mutex<Vec<u64>>> = Arc::default();
    tokio::spawn({
        let (raised, open, compositor) = (raised.clone(), open.clone(), compositor.clone());
        async move {
            let windows = AtomicU64::new(1);
            let mut requests = compositor.take_requests().unwrap();
            while let Some(incoming) = requests.next().await {
                let Incoming::Request { id, method, stream, .. } = incoming else { continue };
                if method == protocol::scene::method::OPEN_WINDOW {
                    let window = windows.fetch_add(1, Ordering::Relaxed);
                    let part = json!({"kind": "opened", "window": window, "width": 900, "height": 600});
                    let _ = compositor.stream(id, part).await;
                    open.lock().unwrap().push(id);
                } else if method == protocol::scene::method::RAISE_WINDOW {
                    raised.store(true, Ordering::Relaxed);
                    let _ = compositor.respond(id, Ok(json!({"raised": true}))).await;
                } else if !stream {
                    let _ = compositor.respond(id, Ok(json!({}))).await;
                }
            }
        }
    });

    // The app, on a thread of its own, which is left running if it doesn't end.
    let ended = Arc::new(AtomicBool::new(false));
    let end = ended.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async move {
            let bus = Client::connect(&socket).await.unwrap();
            let program = Program::Sources(App::from_dir(&app).unwrap());
            if let Err(e) = runtime::run_program(bus, program, None).await {
                eprintln!("{} ended: {e}", app.display());
            }
            end.store(true, Ordering::Relaxed);
        })
    });
    if !within(&raised).await {
        return Some("stayed behind");
    }
    // What it's been sent already may still open a window.
    tokio::time::sleep(AGAIN).await;
    let windows = std::mem::take(&mut *open.lock().unwrap());
    for id in windows {
        let _ = compositor.stream(id, json!({"kind": "close"})).await;
    }
    // The Editor may go on: it opens another window for what it's sent.
    (!app_reopens && !within(&ended).await).then_some("went on with no window")
}

/// Whether `done` comes true in time.
async fn within(done: &AtomicBool) -> bool {
    let until = Instant::now() + LONGEST;
    while !done.load(Ordering::Relaxed) && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    done.load(Ordering::Relaxed)
}

#[tokio::test]
async fn apps_come_forward_with_whats_opened_in_them_and_end_with_their_windows() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("ah-opens-{}", std::process::id()));
    let mut asked = Vec::new();
    for app in std::fs::read_dir(repo.join("apps")).unwrap().map(|e| e.unwrap().path()) {
        for (what, doc) in opened(&app) {
            let name = format!("{} with {what}", app.file_name().unwrap().to_string_lossy());
            let own = dir.join(asked.len().to_string());
            asked.push((name, tokio::spawn(goes_wrong(app.clone(), what, doc, own))));
        }
    }
    assert!(asked.len() >= 14, "{}", asked.len());
    let mut wrong = Vec::new();
    for (name, app) in asked {
        if let Some(why) = app.await.unwrap() {
            wrong.push(format!("{name} {why}"));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{wrong:#?}");
}
