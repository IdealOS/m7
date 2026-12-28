//! chatd-dummy with dbd on a real broker, as the Chat app uses it: the world
//! appears as documents, a message put in the outbox is sent and answered
//! (with the friend typing first, on the presence stream), a refused send
//! waits for Try again, and signing out and in is told on `watch`.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use bus_client::Client;
use chatd_dummy::Config;
use protocol::chat::{ChatStatus, DUMMY_SERVICE as SERVICE, State, code};
use protocol::db::Doc;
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
        "chatd-dummy-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// A broker, dbd and chatd-dummy; a client of them.
async fn start(dir: &std::path::Path) -> Client {
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let path = dir.join("idealos.db");
    let db_bus = Client::connect(&socket).await.unwrap();
    db_bus.claim(protocol::db::SERVICE).await.unwrap();
    tokio::spawn(dbd::serve(db_bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(SERVICE).await.unwrap();
    let config = Config {
        clock: Rc::new(chatd_dummy::now_ms),
        reply_after: Duration::from_millis(40),
        ..Config::still(0)
    };
    tokio::task::spawn_local(chatd_dummy::serve(bus, config));
    Client::connect(&socket).await.unwrap()
}

async fn docs(c: &Client, q: Value) -> Vec<Doc> {
    let v = c.request(protocol::db::SERVICE, "query", q).await.unwrap();
    serde_json::from_value(v["docs"].clone()).unwrap()
}

/// Wait until `q` finds a document `ok` likes.
async fn until(c: &Client, q: Value, ok: impl Fn(&Doc) -> bool) -> Doc {
    for _ in 0..500 {
        if let Some(d) = docs(c, q.clone()).await.into_iter().find(&ok) {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never found {q}");
}

#[tokio::test]
async fn sending_is_answered_and_status_followed() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = temp_dir();
            let c = start(&dir.0).await;
            let ada = until(&c, json!({"type": "Conversation", "where": {"remoteId": "!ada:dummy.example"}}), |d| {
                d.data.get("lastMessage").is_some()
            })
            .await;
            let account = docs(&c, json!({"type": "ChatAccount"})).await.pop().unwrap();
            assert_eq!(account.data["service"], "dummy");
            assert_eq!(account.data["bridges"].as_array().unwrap().len(), 4);

            let mut presence = c.request_stream(SERVICE, "presence", Value::Null).await.unwrap();
            let first = presence.next().await.unwrap().unwrap();
            assert!(first.get("presence").is_some(), "everyone's presence first: {first}");

            let sent = c
                .request(
                    protocol::db::SERVICE,
                    "create",
                    json!({"type": "Message", "data": {
                        "conversation": {"$link": ada.id}, "outbox": true, "text": "Hello?", "sent": 1, "txnId": "x1"
                    }}),
                )
                .await
                .unwrap();
            let id = sent["id"].as_str().unwrap().to_owned();
            until(&c, json!({"type": "Message", "where": {"$id": [&id]}}), |d| d.data.get("remoteId").is_some()).await;
            // Ada types, then answers.
            let typing = loop {
                let part = presence.next().await.unwrap().unwrap();
                if let Some(t) = part.get("typing") {
                    break t.clone();
                }
            };
            assert_eq!(typing, json!({"conversation": ada.id, "users": ["Ada Okafor"]}));
            until(&c, json!({"type": "Conversation", "where": {"$id": [&ada.id]}}), |d| {
                d.data["lastMessage"]["sender"] == "Ada Okafor" && d.data["unread"] == 1
            })
            .await;

            // A refused send, then Try again.
            let failing = c
                .request(
                    protocol::db::SERVICE,
                    "create",
                    json!({"type": "Message", "data": {"conversation": {"$link": ada.id}, "outbox": true, "text": "/fail", "sent": 2}}),
                )
                .await
                .unwrap();
            let fid = failing["id"].as_str().unwrap().to_owned();
            until(&c, json!({"type": "Message", "where": {"$id": [&fid]}}), |d| d.data.get("sendError").is_some()).await;

            // Status, and signing out and in.
            let mut watch = c.request_stream(SERVICE, "watch", Value::Null).await.unwrap();
            let now: ChatStatus = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(now.accounts[0].account, account.id);
            assert_eq!(now.accounts[0].state, State::Idle);
            // Verifying the device: different emoji don't, the same ones do.
            assert_eq!(now.accounts[0].verified, Some(false));
            for same in [false, true] {
                let mut asked =
                    c.request_stream(SERVICE, "verify", json!({"account": account.id})).await.unwrap();
                let shown = asked.next().await.unwrap().unwrap();
                assert_eq!(shown["compare"]["emoji"].as_array().unwrap().len(), 7);
                let answer = json!({"account": account.id, "same": same});
                c.request(SERVICE, "verify_answer", answer).await.unwrap();
                match asked.next().await {
                    Some(Err(e)) => assert_eq!((same, e.code()), (false, code::REFUSED)),
                    end => assert!(same && end.is_none()),
                }
            }
            let now: ChatStatus = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(now.accounts[0].verified, Some(true));
            c.request(SERVICE, "sign_out", json!({"account": account.id})).await.unwrap();
            let out: ChatStatus = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(out.accounts[0].state, State::SignedOut);
            let e = c.request(SERVICE, "sync", Value::Null).await.unwrap_err();
            assert_eq!(e.code(), code::NOT_SIGNED_IN);
            until(&c, json!({"type": "ChatAccount"}), |d| d.data.get("signedOut") == Some(&json!(true))).await;
            c.request(SERVICE, "sign_in", json!({"user": "me"})).await.unwrap();
            let back: ChatStatus = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(back.accounts[0].state, State::Idle);
            let e = c.request(SERVICE, "typing", json!({"conversation": "nope", "typing": true})).await.unwrap_err();
            assert_eq!(e.code(), code::NOT_FOUND);
            c.request(SERVICE, "typing", json!({"conversation": ada.id, "typing": true})).await.unwrap();
        })
        .await;
}
