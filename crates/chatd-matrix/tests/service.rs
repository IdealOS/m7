//! chatd-matrix with dbd on a real broker and a pretend homeserver, as the Chat app and
//! Settings use it: signing in, a room and its messages showing, sending, changing and
//! reading, staying signed in over a restart, and signing out.

mod pretend;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bus_client::Client;
use chatd_matrix::Config;
use futures_util::StreamExt;
use matrix_sdk::encryption::verification::{SasState, VerificationRequestState};
use matrix_sdk::encryption::{BackupDownloadStrategy, EncryptionSettings};
use matrix_sdk::ruma::events::key::verification::request::ToDeviceKeyVerificationRequestEvent;
use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
use matrix_sdk_ui::sync_service::SyncService;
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
    let path = dir.join("moxon.db");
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
            // Its name may come after its messages.
            let den = until(&c, "Conversation", "its summary", |c| {
                c["lastMessage"]["text"] == "message 5" && c["name"] == "The den"
            })
            .await;
            assert_eq!(den.data["service"], json!("matrix"));
            eventually("it's up to date", async || status(&c).await.accounts[0].state == State::Idle).await;

            // With nothing going on, nothing is written: on the device, that's an SD card.
            let written = || {
                let account = std::fs::read_dir(dir.0.join("chat-matrix")).unwrap().next().unwrap().unwrap();
                let files = std::fs::read_dir(account.path()).unwrap().map(|f| f.unwrap());
                files.map(|f| f.metadata().unwrap().modified().unwrap()).max().unwrap()
            };
            let mut quiet = false;
            for _ in 0..10 {
                let before = written();
                tokio::time::sleep(Duration::from_secs(1)).await;
                quiet = written() == before;
                if quiet {
                    break;
                }
            }
            assert!(quiet, "it never stops writing");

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

/// Another device of mine, which has the account's own keys and accepts being asked to
/// verify a new one. It says what emoji it shows, and answers as told.
async fn other_device(server: &Arc<Server>, says_same: bool) -> (matrix_sdk::Client, SyncService, Emoji) {
    let client = matrix_sdk::Client::builder()
        .http_client(chatd_matrix::signin::http().unwrap())
        .homeserver_url(&server.url)
        .with_encryption_settings(EncryptionSettings {
            auto_enable_cross_signing: true,
            auto_enable_backups: true,
            backup_download_strategy: BackupDownloadStrategy::Manual,
        })
        .build()
        .await
        .unwrap();
    client.matrix_auth().login_username("me", PASSWORD).send().await.unwrap();
    client.encryption().wait_for_e2ee_initialization_tasks().await;
    let sync = SyncService::builder(client.clone()).build().await.unwrap();
    sync.start().await;
    let shown = Emoji::default();
    let s = shown.clone();
    client.add_event_handler(async move |e: ToDeviceKeyVerificationRequestEvent, c: matrix_sdk::Client| {
        let id = e.content.transaction_id.as_str();
        let request = c.encryption().get_verification_request(&e.sender, id).await.unwrap();
        tokio::spawn(async move {
            let mut states = request.changes();
            request.accept().await.unwrap();
            let sas = loop {
                if let VerificationRequestState::Transitioned { verification } = states.next().await.unwrap()
                {
                    break verification.sas().unwrap();
                }
            };
            let mut states = sas.changes();
            sas.accept().await.unwrap();
            while let Some(state) = states.next().await {
                if let SasState::KeysExchanged { emojis, .. } = state {
                    *s.lock().unwrap() = emojis.unwrap().emojis.iter().map(|e| e.symbol.to_owned()).collect();
                    if says_same { sas.confirm().await.unwrap() } else { sas.mismatch().await.unwrap() }
                }
            }
        });
    });
    (client, sync, shown)
}

type Emoji = Arc<std::sync::Mutex<Vec<String>>>;

/// Ask to verify, and the emoji it shows.
async fn verify(c: &Client, account: &str) -> (bus_client::Stream, Vec<String>) {
    let mut asked = c.request_stream(SERVICE, "verify", json!({"account": account})).await.unwrap();
    let shown = tokio::time::timeout(Duration::from_secs(20), asked.next()).await.expect("emoji in time");
    let shown = shown.unwrap().unwrap();
    let emoji = shown["compare"]["emoji"].as_array().unwrap();
    (asked, emoji.iter().map(|e| e["symbol"].as_str().unwrap().to_owned()).collect())
}

#[tokio::test]
async fn once_verified_it_reads_what_was_encrypted_before() {
    let _ = env_logger::try_init();
    LocalSet::new()
        .run_until(async {
            let dir = temp_dir("verify");
            let server = Server::start().await;
            server.room(DEN, "The den");
            server.encrypt(DEN);
            let (other, _sync, shown) = other_device(&server, true).await;
            let den = <&matrix_sdk::ruma::RoomId>::try_from(DEN).unwrap();
            eventually("the other device knows the room", async || other.get_room(den).is_some()).await;
            let den = other.get_room(den).unwrap();
            den.send(RoomMessageEventContent::text_plain("a secret from before")).await.unwrap();
            assert!(server.asked("/send/m.room.message/").is_empty(), "it's encrypted");
            other.encryption().backups().wait_for_steady_state().await.unwrap();
            assert!(server.backed_up() > 0, "its key is backed up");

            let c = start(&dir.0).await;
            let _chatd = chatd(&dir.0).await;
            sign_in(&c, &server, Some(PASSWORD)).await.unwrap();
            let locked = until(&c, "Message", "a message it can't read", |m| {
                m["text"] == chatd_matrix::matrix::LOCKED
            })
            .await;
            eventually("it knows it isn't verified", async || {
                status(&c).await.accounts[0].verified == Some(false)
            })
            .await;
            let account = status(&c).await.accounts[0].account.clone();

            let wrong = c.request(SERVICE, "recover", json!({"account": account, "key": "nonsense"})).await;
            assert_eq!(wrong.unwrap_err().code(), code::REFUSED);
            let early = c.request(SERVICE, "verify_answer", json!({"account": account, "same": true})).await;
            assert_eq!(early.unwrap_err().code(), code::NOT_FOUND);

            let (mut asked, emoji) = verify(&c, &account).await;
            assert_eq!(emoji.len(), 7);
            eventually("the other device shows them too", async || *shown.lock().unwrap() == emoji).await;
            c.request(SERVICE, "verify_answer", json!({"account": account, "same": true})).await.unwrap();
            assert!(asked.next().await.is_none(), "it's done");
            eventually("it's verified", async || status(&c).await.accounts[0].verified == Some(true)).await;

            let read =
                until(&c, "Message", "the message from before", |m| m["text"] == "a secret from before")
                    .await;
            assert_eq!(read.id, locked.id);
            den.send(RoomMessageEventContent::text_plain("and one from now")).await.unwrap();
            until(&c, "Message", "a new message", |m| m["text"] == "and one from now").await;
        })
        .await;
}

#[tokio::test]
async fn different_emoji_verify_nothing() {
    let _ = env_logger::try_init();
    LocalSet::new()
        .run_until(async {
            let dir = temp_dir("mismatch");
            let server = Server::start().await;
            server.room(DEN, "The den");
            let (_other, _sync, _) = other_device(&server, false).await;
            let c = start(&dir.0).await;
            let _chatd = chatd(&dir.0).await;
            sign_in(&c, &server, Some(PASSWORD)).await.unwrap();
            eventually("it knows it isn't verified", async || {
                status(&c).await.accounts[0].verified == Some(false)
            })
            .await;
            let account = status(&c).await.accounts[0].account.clone();
            let mut asked = c.request_stream(SERVICE, "verify", json!({"account": account})).await.unwrap();
            // The emoji may show first, if there's time before the other device says no.
            let why = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if let Err(e) = asked.next().await.expect("it doesn't succeed") {
                        break e;
                    }
                }
            });
            assert_eq!(why.await.expect("an answer in time").code(), code::REFUSED);
            assert_eq!(status(&c).await.accounts[0].verified, Some(false));
        })
        .await;
}

#[tokio::test]
async fn a_recovery_key_reads_what_was_encrypted_before() {
    let _ = env_logger::try_init();
    LocalSet::new()
        .run_until(async {
            let dir = temp_dir("recover");
            let server = Server::start().await;
            server.room(DEN, "The den");
            server.encrypt(DEN);
            let (other, sync, _) = other_device(&server, true).await;
            let den = <&matrix_sdk::ruma::RoomId>::try_from(DEN).unwrap();
            eventually("the other device knows the room", async || other.get_room(den).is_some()).await;
            let den = other.get_room(den).unwrap();
            den.send(RoomMessageEventContent::text_plain("a secret from before")).await.unwrap();
            let key = other.encryption().recovery().enable().wait_for_backups_to_upload().await.unwrap();
            // Nobody is there to be asked: the key is enough.
            sync.stop().await;

            let c = start(&dir.0).await;
            let _chatd = chatd(&dir.0).await;
            sign_in(&c, &server, Some(PASSWORD)).await.unwrap();
            let locked = until(&c, "Message", "a message it can't read", |m| {
                m["text"] == chatd_matrix::matrix::LOCKED
            })
            .await;
            let account = status(&c).await.accounts[0].account.clone();
            let recover = async |key: &str| {
                c.request(SERVICE, "recover", json!({"account": account, "key": key})).await
            };

            assert_eq!(recover("nonsense").await.unwrap_err().code(), code::REFUSED);
            // As pasted, with a space after it.
            recover(&format!("{key} ")).await.unwrap();
            eventually("it's verified", async || status(&c).await.accounts[0].verified == Some(true)).await;
            let read =
                until(&c, "Message", "the message from before", |m| m["text"] == "a secret from before")
                    .await;
            assert_eq!(read.id, locked.id);
        })
        .await;
}
