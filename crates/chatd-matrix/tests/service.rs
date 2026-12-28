//! chatd-matrix with dbd on a real broker and a pretend homeserver, as the Chat app and
//! Settings use it: signing in, a room and its messages showing, sending, changing and
//! reading, staying signed in over a restart, and signing out.

mod pretend;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bus_client::Client;
use chatd_matrix::Config;
use pretend::{ADA, ME, PASSWORD, Server};
use protocol::chat::{ChatStatus, MATRIX_SERVICE as SERVICE, SignInWith, State, code};
use protocol::db::Doc;
use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::task::{JoinHandle, LocalSet, spawn_local};

const DEN: &str = "!den:pretend.example";

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("chatd-matrix-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// A broker, dbd and secretsd; a client of them.
async fn start(dir: &Path) -> Client {
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let path = dir.join("idealos.db");
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(protocol::db::SERVICE).await.unwrap();
    tokio::spawn(dbd::serve(bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
    let bus = Client::connect(&socket).await.unwrap();
    bus.claim(protocol::secrets::SERVICE).await.unwrap();
    let key = secretsd::store::load_key(&dir.join("key")).unwrap();
    tokio::spawn(secretsd::serve(bus, secretsd::Store::open(&dir.join("secrets.db"), &key).unwrap()));
    Client::connect(&socket).await.unwrap()
}

/// chatd-matrix itself.
async fn chatd(dir: &Path) -> (Client, JoinHandle<Result<(), String>>) {
    let bus = Client::connect(dir.join("bus.sock")).await.unwrap();
    bus.claim(SERVICE).await.unwrap();
    let state = dir.join("chat-matrix");
    let config = Config { state, worker: None };
    (bus.clone(), spawn_local(chatd_matrix::serve(bus, config)))
}

async fn sign_in(c: &Client, server: &Arc<Server>, password: Option<&str>) -> Result<ChatStatus, String> {
    let p = json!({"server": server.url, "user": "me", "password": password});
    let v = c.request(SERVICE, "sign_in", p).await.map_err(|e| e.code().to_owned())?;
    Ok(serde_json::from_value(v).unwrap())
}

async fn status(c: &Client) -> ChatStatus {
    serde_json::from_value(c.request(SERVICE, "status", Value::Null).await.unwrap()).unwrap()
}

async fn docs(c: &Client, q: Value) -> Vec<Doc> {
    let v = c.request(protocol::db::SERVICE, "query", q).await.unwrap();
    serde_json::from_value(v["docs"].clone()).unwrap()
}

/// Wait until there's a `doc_type` document `ok` likes.
async fn until(c: &Client, doc_type: &str, what: &str, ok: impl Fn(&Value) -> bool) -> Doc {
    let q = json!({"type": doc_type, "limit": 1000});
    for _ in 0..1000 {
        let found = docs(c, q.clone()).await.into_iter().find(|d| ok(&Value::Object(d.data.clone())));
        if let Some(d) = found {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never saw {what}: {:#?}", docs(c, q).await);
}

async fn eventually(what: &str, mut ok: impl AsyncFnMut() -> bool) {
    for _ in 0..1000 {
        if ok().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

async fn change(c: &Client, d: &Doc, patch: Value) {
    c.request(protocol::db::SERVICE, "update", json!({"id": d.id, "patch": patch})).await.unwrap();
}

fn text(body: &str) -> Value {
    json!({"msgtype": "m.text", "body": body})
}

#[tokio::test]
async fn an_accounts_rooms_show_and_can_be_written_in() {
    let _ = env_logger::try_init();
    LocalSet::new()
        .run_until(async {
            let dir = temp_dir("rooms");
            let server = Server::start().await;
            server.room(DEN, "The den");
            for n in 1..=5 {
                server.say(DEN, text(&format!("message {n}")));
            }
            let c = start(&dir.0).await;
            let _chatd = chatd(&dir.0).await;

            assert_eq!(sign_in(&c, &server, None).await.unwrap_err(), code::NEEDS_PASSWORD);
            assert_eq!(sign_in(&c, &server, Some("wrong")).await.unwrap_err(), code::REFUSED);
            assert!(status(&c).await.accounts.is_empty());
            // Given up half way, it leaves nothing.
            let stores = || std::fs::read_dir(dir.0.join("chat-matrix")).unwrap().count();
            server.keep_waiting(true);
            let asked = c.request_stream(SERVICE, "sign_in", json!({"server": server.url})).await.unwrap();
            eventually("it's under way", async || stores() == 1).await;
            drop(asked);
            eventually("its stores are gone", async || stores() == 0).await;
            server.keep_waiting(false);
            let s = sign_in(&c, &server, Some(PASSWORD)).await.unwrap();
            assert_eq!((s.sign_in, s.accounts.len(), s.accounts[0].user.as_str()), (SignInWith::Server, 1, ME));

            // The sync brings two messages, and the service goes back for the rest.
            until(&c, "Message", "the oldest message", |m| m["text"] == "message 1").await;
            let five = until(&c, "Message", "the newest message", |m| m["text"] == "message 5").await;
            assert_eq!(five.data["sender"], json!({"id": ADA, "name": "Ada"}));
            let den = until(&c, "Conversation", "its summary", |c| c["lastMessage"]["text"] == "message 5").await;
            assert_eq!((&den.data["name"], &den.data["service"]), (&json!("The den"), &json!("matrix")));
            eventually("it's up to date", async || status(&c).await.accounts[0].state == State::Idle).await;

            // What Ada does shows, live.
            server.say(DEN, text("and one more"));
            let more = until(&c, "Message", "a live message", |m| m["text"] == "and one more").await;
            let thumb = json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": more.data["remoteId"], "key": "👍"}});
            server.add(DEN, json!({"type": "m.reaction", "sender": ADA, "content": thumb}));
            let more = until(&c, "Message", "her reaction", |m| m["reactions"][0]["emoji"] == "👍").await;
            assert_eq!(more.data["reactions"], json!([{"emoji": "👍", "count": 1, "mine": false}]));

            // Sending, once, with the id the app gave it.
            let mine = json!({"type": "Message", "data": {
                "conversation": {"$link": den.id}, "text": "hello", "sent": 1, "outbox": true, "txnId": "mine-1",
                "replyTo": {"$link": more.id},
            }});
            let mine: Doc =
                serde_json::from_value(c.request(protocol::db::SERVICE, "create", mine).await.unwrap()).unwrap();
            let sent = until(&c, "Message", "it was sent", |m| m["text"] == "hello" && m["sent"] != 1).await;
            assert_eq!((&sent.id, sent.data.get("outbox")), (&mine.id, None));
            assert_eq!(sent.data["sender"]["me"], true);
            let asked = server.asked("/send/m.room.message/mine-1");
            assert_eq!(asked.len(), 1);
            assert_eq!(asked[0]["m.relates_to"]["m.in_reply_to"]["event_id"], more.data["remoteId"]);

            // Reacting, editing and deleting.
            let both = json!([{"emoji": "👍", "count": 2, "mine": true}]);
            change(&c, &more, json!({"reactions": both, "pending": true})).await;
            until(&c, "Message", "my reaction", |m| m["reactions"] == both && m.get("pending").is_none()).await;
            assert_eq!(server.asked("/send/m.reaction/").len(), 1);
            change(&c, &sent, json!({"text": "hello!", "pending": true})).await;
            let edited = until(&c, "Message", "the edit", |m| m["text"] == "hello!" && m["edited"].is_i64()).await;
            assert_eq!(edited.id, mine.id);
            change(&c, &edited, json!({"redacted": true, "pending": true})).await;
            eventually("the deletion", async || server.asked("/redact/").len() == 1).await;
            until(&c, "Message", "it's gone", |m| m["redacted"] == true && m.get("text").is_none()).await;

            // Reading.
            let den = until(&c, "Conversation", "it", |_| true).await;
            let now = until(&c, "Message", "the newest", |m| m["text"] == "and one more").await.data["sent"].clone();
            change(&c, &den, json!({"readUpTo": now, "pending": true})).await;
            eventually("the receipt", async || !server.asked("/read_markers").is_empty()).await;

            // Refused, and tried again.
            server.refuse("no");
            let bad = json!({"type": "Message", "data": {
                "conversation": {"$link": den.id}, "text": "no", "sent": 2, "outbox": true, "txnId": "mine-2",
            }});
            c.request(protocol::db::SERVICE, "create", bad).await.unwrap();
            until(&c, "Message", "why it was refused", |m| m["sendError"].is_string()).await;
        })
        .await;
}

#[tokio::test]
async fn it_stays_signed_in_until_its_signed_out() {
    let _ = env_logger::try_init();
    LocalSet::new()
        .run_until(async {
            let dir = temp_dir("again");
            let server = Server::start().await;
            server.room(DEN, "The den");
            server.say(DEN, text("before"));
            // What a sign-in that never finished left.
            let stray = dir.0.join("chat-matrix").join("0f".repeat(16));
            std::fs::create_dir_all(&stray).unwrap();
            let c = start(&dir.0).await;
            let (bus, running) = chatd(&dir.0).await;
            sign_in(&c, &server, Some(PASSWORD)).await.unwrap();
            let before = until(&c, "Message", "a message", |m| m["text"] == "before").await;

            assert!(!stray.exists());

            // A restart: what came meanwhile shows, nothing twice, and nobody signs in.
            bus.release(SERVICE).await.unwrap();
            running.abort();
            let _ = running.await;
            drop(bus);
            server.say(DEN, text("meanwhile"));
            let (_bus, _running) = chatd(&dir.0).await;
            until(&c, "Message", "what came meanwhile", |m| m["text"] == "meanwhile").await;
            let all = docs(&c, json!({"type": "Message", "where": {"text": "before"}})).await;
            assert_eq!((all.len(), &all[0].id), (1, &before.id));
            assert_eq!(server.sign_ins(), 1);

            let account = status(&c).await.accounts[0].account.clone();
            c.request(SERVICE, "sign_out", json!({"account": account})).await.unwrap();
            assert_eq!(status(&c).await.accounts[0].state, State::SignedOut);
            assert_eq!(server.asked("/logout").len(), 1);
            let doc = docs(&c, json!({"type": "ChatAccount"})).await.pop().unwrap();
            assert_eq!(doc.data["signedOut"], true);
            let left: Vec<_> = std::fs::read_dir(dir.0.join("chat-matrix")).unwrap().flatten().collect();
            assert!(left.is_empty(), "its stores are gone: {left:?}");

            // Signing in again goes on with the same account and conversation.
            let s = sign_in(&c, &server, Some(PASSWORD)).await.unwrap();
            assert_eq!((s.accounts.len(), &s.accounts[0].account), (1, &account));
            server.say(DEN, text("after"));
            let after = until(&c, "Message", "a message after", |m| m["text"] == "after").await;
            assert_eq!(after.data["conversation"], before.data["conversation"]);

            // And the server can end it.
            server.end_sessions();
            eventually("it's signed out", async || status(&c).await.accounts[0].state == State::SignedOut)
                .await;
        })
        .await;
}
