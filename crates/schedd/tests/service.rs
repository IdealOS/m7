//! schedd on a real broker, with a stand-in session that notes which apps it's
//! asked to launch: a wakeup for an app that isn't listening launches it and
//! waits for it; one for an app that is goes straight to it.

use std::time::Duration;

use bus_client::{CallError, Client, Incoming};
use protocol::sched::{SERVICE, Wakeup, WakeupsResult};
use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::sync::mpsc;

const APP: &str = "org.idealos.clock";

fn runtime() -> (tokio::runtime::Runtime, tokio::task::LocalSet) {
    (
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap(),
        tokio::task::LocalSet::new(),
    )
}

async fn next_wakeup(s: &mut bus_client::Stream) -> Wakeup {
    let part = tokio::time::timeout(Duration::from_secs(5), s.next()).await.expect("a wakeup in time");
    serde_json::from_value(part.expect("stream open").expect("a part")).unwrap()
}

#[test]
fn wakes_and_launches_apps() {
    let (rt, local) = runtime();
    local.block_on(&rt, async {
        let dir = std::env::temp_dir().join(format!("schedd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));

        // A stand-in session that says which apps it was asked to launch.
        let session = Client::connect(&socket).await.unwrap();
        session.claim(protocol::session::SERVICE).await.unwrap();
        let (launched_tx, mut launched) = mpsc::unbounded_channel::<String>();
        tokio::task::spawn_local(async move {
            let mut requests = session.take_requests().unwrap();
            while let Some(Incoming::Request { id, method, params, .. }) = requests.next().await {
                assert_eq!(method, "launch");
                launched_tx.send(params["app"].as_str().unwrap().to_owned()).unwrap();
                session.respond(id, Ok(Value::Null)).await.unwrap();
            }
        });

        let bus = Client::connect(&socket).await.unwrap();
        bus.claim(SERVICE).await.unwrap();
        let store = schedd::Store::load(&dir.join("wakeups.json"));
        let config = schedd::Config { tick: Duration::from_millis(200), ..Default::default() };
        tokio::task::spawn_local(schedd::serve(bus, store, config));

        let c = Client::connect(&socket).await.unwrap();
        let now = schedd::now_ms();
        c.request(
            SERVICE,
            "set",
            json!({"as": APP, "key": "timer:1", "at": now + 150, "note": {"label": "Tea"}}),
        )
        .await
        .unwrap();
        c.request(SERVICE, "set", json!({"as": APP, "key": "alarm:1", "at": now + 3_600_000})).await.unwrap();
        let list: WakeupsResult =
            serde_json::from_value(c.request(SERVICE, "list", json!({"as": APP})).await.unwrap()).unwrap();
        assert_eq!(list.wakeups.iter().map(|w| w.key.as_str()).collect::<Vec<_>>(), ["timer:1", "alarm:1"]);

        // Nobody's listening, so schedd starts the app...
        let app = tokio::time::timeout(Duration::from_secs(5), launched.recv()).await.unwrap().unwrap();
        assert_eq!(app, APP);
        assert!(schedd::now_ms() >= now + 150, "not before it's due");

        // ...which hears of it when it listens.
        let mut wakeups = c.request_stream(SERVICE, "wakeups", json!({"as": APP})).await.unwrap();
        let w = next_wakeup(&mut wakeups).await;
        assert_eq!((w.key.as_str(), w.at, &w.note), ("timer:1", now + 150, &json!({"label": "Tea"})));

        // Listening, it hears straight away, and isn't launched again.
        c.request(SERVICE, "set", json!({"as": APP, "key": "timer:2", "at": schedd::now_ms() + 100}))
            .await
            .unwrap();
        assert_eq!(next_wakeup(&mut wakeups).await.key, "timer:2");
        assert!(launched.try_recv().is_err());

        // A cancelled wakeup never comes; one in the past comes at once.
        c.request(SERVICE, "set", json!({"as": APP, "key": "timer:3", "at": schedd::now_ms() + 100}))
            .await
            .unwrap();
        c.request(SERVICE, "cancel", json!({"as": APP, "key": "timer:3"})).await.unwrap();
        c.request(SERVICE, "set", json!({"as": APP, "key": "late", "at": 1000})).await.unwrap();
        assert_eq!(next_wakeup(&mut wakeups).await.key, "late");

        // A tool's own wakeups are its connection's; tools list everyone's.
        c.request(SERVICE, "set", json!({"key": "mine", "at": schedd::now_ms() + 3_600_000})).await.unwrap();
        let mine: WakeupsResult =
            serde_json::from_value(c.request(SERVICE, "list", json!({})).await.unwrap()).unwrap();
        assert_eq!(mine.wakeups.iter().map(|w| w.key.as_str()).collect::<Vec<_>>(), ["mine"]);
        let all: WakeupsResult =
            serde_json::from_value(c.request(SERVICE, "list", json!({"all": true})).await.unwrap()).unwrap();
        let owners: Vec<_> = all.wakeups.iter().map(|w| w.app.clone().unwrap()).collect();
        assert_eq!(owners.len(), 2);
        assert!(
            owners.contains(&APP.to_owned()) && owners.iter().any(|o| o.starts_with("conn:")),
            "{owners:?}"
        );
        match c.request(SERVICE, "set", json!({"as": "not an app", "key": "x", "at": 1})).await {
            Err(CallError::Bus(e)) => assert_eq!(e.code, "bad_request"),
            other => panic!("expected bad_request, got {other:?}"),
        }

        // What's still set was written down.
        let kept = std::fs::read_to_string(dir.join("wakeups.json")).unwrap();
        assert!(kept.contains("alarm:1") && !kept.contains("timer:1"), "{kept}");
        let _ = std::fs::remove_dir_all(&dir);
    });
}
