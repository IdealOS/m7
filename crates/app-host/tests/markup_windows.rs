//! Each picture sent to Markup, as a new screenshot is, gets a window of its own, and one
//! sent again comes forward in the window it has. Post sends it on to Social as it is,
//! without another copy in Photos. A picture nothing was done to isn't kept once its
//! window is closed.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use app_host::modules::App;
use app_host::runtime::{self, Program};
use bus_client::{Client, Incoming};
use protocol::bus::{BusError, code};
use protocol::{db as dbs, scene, session};
use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::sync::mpsc;

const LONGEST: Duration = Duration::from_secs(20);

/// What Markup asked the compositor for.
#[derive(Debug, PartialEq)]
enum Asked {
    /// A window, by the request that holds it open.
    Window(u64),
    /// For its window, by number, to come forward.
    Raise(u64),
}

async fn next(asked: &mut mpsc::UnboundedReceiver<Asked>) -> Asked {
    tokio::time::timeout(LONGEST, asked.recv()).await.expect("Markup asks for something").unwrap()
}

#[tokio::test]
async fn each_picture_gets_a_window_of_its_own() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("ah-markup-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let claim = async |name: &str| {
        let client = Client::connect(&socket).await.unwrap();
        client.claim(name).await.unwrap();
        Arc::new(client)
    };

    let db_path = dir.join("test.db");
    let config = dbd::Config::beside(&db_path);
    let mut store = db::Store::open(&db_path).unwrap();
    let blobs = db::Blobs::new(&config.blobs).unwrap();
    let pictures = ["one", "two"].map(|what| {
        let (hash, size) = blobs.write(&mut what.as_bytes(), u64::MAX).unwrap();
        store.add_blob(&hash, size).unwrap();
        let data = json!({"type": "image/png", "width": 40, "height": 30, "blob": {"$blob": hash}});
        store.create("Image", data.as_object().unwrap(), "test").unwrap().id
    });
    let db = Client::connect(&socket).await.unwrap();
    db.claim(dbs::SERVICE).await.unwrap();
    tokio::spawn(dbd::serve(db, store, config));

    // Session, which passes on the pictures this test sends, and hears what Markup opens.
    let (opening, mut opened) = mpsc::unbounded_channel::<Value>();
    let (send, mut sent) = mpsc::unbounded_channel::<String>();
    let sessiond = claim(session::SERVICE).await;
    let mut requests = sessiond.take_requests().unwrap();
    tokio::spawn(async move {
        let mut opens = None;
        loop {
            tokio::select! {
                incoming = requests.next() => match incoming {
                    Some(Incoming::Request { id, method, .. }) if method == session::method::OPENS => opens = Some(id),
                    Some(Incoming::Request { id, method, params, .. }) if method == session::method::OPEN => {
                        let _ = opening.send(params);
                        let _ = sessiond.respond(id, Ok(json!({"app": "org.moxon-os.social"}))).await;
                    }
                    Some(Incoming::Request { id, .. }) => {
                        let e = BusError { code: code::BAD_REQUEST.into(), message: "not in this test".into() };
                        let _ = sessiond.respond(id, Err(e)).await;
                    }
                    Some(_) => {}
                    None => return,
                },
                Some(doc) = sent.recv(), if opens.is_some() => {
                    let _ = sessiond.stream(opens.unwrap(), json!({"doc": doc, "type": "Image"})).await;
                }
            }
        }
    });

    let (ask, mut asked) = mpsc::unbounded_channel();
    let compositor = claim(scene::SERVICE).await;
    let mut requests = compositor.take_requests().unwrap();
    let screen = compositor.clone();
    tokio::spawn(async move {
        let mut windows = 0;
        while let Some(incoming) = requests.next().await {
            let Incoming::Request { id, method, params, stream, .. } = incoming else { continue };
            if method == scene::method::OPEN_WINDOW {
                windows += 1;
                let part = json!({"kind": "opened", "window": windows, "width": 900, "height": 600});
                let _ = screen.stream(id, part).await;
                let _ = ask.send(Asked::Window(id));
            } else if method == scene::method::RAISE_WINDOW {
                let _ = ask.send(Asked::Raise(params["window"].as_u64().unwrap()));
                let _ = screen.respond(id, Ok(json!({"raised": true}))).await;
            } else if !stream {
                let _ = screen.respond(id, Ok(json!({}))).await;
            }
        }
    });

    let (end, ended) = tokio::sync::oneshot::channel();
    let bus = socket.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async move {
            let bus = Client::connect(&bus).await.unwrap();
            let app = Program::Sources(App::from_dir(&repo.join("apps/markup")).unwrap());
            let _ = end.send(format!("{:?}", runtime::run_program(bus, app, None).await));
        })
    });

    let [one, two] = pictures;
    send.send(one.clone()).unwrap();
    let Asked::Window(first) = next(&mut asked).await else { panic!("the first picture's window") };
    send.send(two).unwrap();
    let Asked::Window(second) = next(&mut asked).await else { panic!("the second picture's window") };
    send.send(one.clone()).unwrap();
    assert_eq!(next(&mut asked).await, Asked::Raise(1), "it's in the first window already");

    let client = Client::connect(&socket).await.unwrap();
    let kept = async || -> Vec<Value> {
        let found =
            client.request(dbs::SERVICE, dbs::method::QUERY, json!({"type": "Markup"})).await.unwrap();
        found["docs"].as_array().unwrap().clone()
    };
    assert_eq!(kept().await.len(), 2, "both would be there after a restart");
    let post = json!({"kind": "event", "node": 1, "event": "action", "value": {"id": "markup.post"}});
    compositor.stream(first, post).await.unwrap();
    let sent_on = tokio::time::timeout(LONGEST, opened.recv()).await.expect("Markup posts it").unwrap();
    assert_eq!(sent_on, json!({"doc": one, "app": "org.moxon-os.social"}));
    let photos = client.request(dbs::SERVICE, dbs::method::QUERY, json!({"type": "Image"})).await.unwrap();
    assert_eq!(photos["docs"].as_array().unwrap().len(), 2, "no copy of a picture nothing was done to");
    for id in [first, second] {
        compositor.stream(id, json!({"kind": "close"})).await.unwrap();
    }
    tokio::time::timeout(LONGEST, ended).await.expect("Markup ends with its windows").unwrap();
    assert!(asked.try_recv().is_err(), "nothing more opened");
    assert!(kept().await.is_empty(), "nothing was done to either");
    let _ = std::fs::remove_dir_all(&dir);
}
