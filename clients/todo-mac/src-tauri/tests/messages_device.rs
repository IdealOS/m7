//! Passing made-up messages to a device that runs the real computersd, chatd-imessage and
//! dbd, and looking at what ends up in its database.
#![cfg(target_os = "macos")]

#[path = "common/chat_db.rs"]
mod chat_db;
mod common;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bus_client::{Client, Incoming, service::error};
use chat_db::{ADA, GROUP, Mac, NOON, mac, picture};
use common::{BackupServer, TempDir, joined, temp};
use computer_link::Identity;
use rusqlite::params;
use serde_json::{Value, json};
use todo_mac::control::{Device as Known, Near};
use todo_mac::core::Core;
use todo_mac::messages::contacts::Access;
use todo_mac::messages::hand::Trouble;
use todo_mac::messages::link::{Relay, Stage};
use todo_mac::messages::share::{Change, Sharing};

/// A service on a thread of its own, which ends as if it had crashed.
struct Running {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    fn start<F: Future<Output = ()>>(run: impl FnOnce() -> F + Send + 'static) -> Running {
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            tokio::task::LocalSet::new().block_on(&runtime, async {
                tokio::select! {
                    () = run() => {}
                    _ = stopped => {}
                }
            });
        });
        Running { stop: Some(stop), thread: Some(thread) }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.take();
        let _ = self.thread.take().unwrap().join();
    }
}

/// Take a service's name once the bus is up, and whoever had it has gone.
async fn claim(socket: &Path, name: &str) -> Client {
    loop {
        if let Ok(bus) = Client::connect(socket).await
            && bus.claim(name).await.is_ok()
        {
            return bus;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Answers every request as `answer` has it.
async fn stand_in(bus: Client, answer: impl Fn(&str) -> Option<Value>) {
    let mut requests = bus.take_requests().unwrap();
    while let Some(Incoming::Request { id, method, .. }) = requests.next().await {
        let _ = bus.respond(id, answer(&method).ok_or_else(|| error("not_found", "none"))).await;
    }
}

struct Device {
    dir: PathBuf,
    socket: PathBuf,
    vault: [u8; 32],
    secret: String,
    near: Near,
    /// The bus is last, as the others use it.
    services: Vec<Running>,
    chat: Option<Running>,
}

impl Device {
    fn new(dir: PathBuf, vault: [u8; 32]) -> Device {
        std::fs::create_dir_all(&dir).unwrap();
        let at: SocketAddr = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        // A socket's path can't be long, and `dir`'s may be.
        let socket = std::env::temp_dir().join(format!("messages-{}-{}.sock", std::process::id(), at.port()));
        let me = Identity::generate();
        let near = Near { device: Known { key: me.key(), name: "Kitchen".into() }, at };
        let secret = me.to_hex().to_string();
        let mut device = Device { dir, socket, vault, secret, near, services: Vec::new(), chat: None };
        device.start();
        device
    }

    fn start(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
        let s = || self.socket.clone();
        let socket = s();
        let bus = Running::start(async move || {
            let listener = tokio::net::UnixListener::bind(socket).unwrap();
            let _ = busd::serve(listener, Box::new(busd::AllowAll), None).await;
        });
        let (socket, path) = (s(), self.dir.join("idealos.db"));
        let database = Running::start(async move || {
            let store = db::Store::open(&path).unwrap();
            let _ = dbd::serve(claim(&socket, "db").await, store, dbd::Config::beside(&path)).await;
        });
        let (socket, secret) = (s(), self.secret.clone());
        let secrets = Running::start(async move || {
            stand_in(claim(&socket, "secrets").await, |method| match method {
                "put" => Some(Value::Null),
                _ => Some(json!({"value": secret})),
            })
            .await;
        });
        let (socket, vault) = (s(), self.vault);
        let backup = Running::start(async move || {
            let key: String = vault.iter().map(|b| format!("{b:02x}")).collect();
            stand_in(claim(&socket, "backup").await, |_| Some(json!({"key": key}))).await;
        });
        let socket = s();
        let (state_dir, listen) = (self.dir.clone(), self.near.at);
        let computers = Running::start(async move || {
            let config = computersd::Config { state_dir, listen, name: "Kitchen".into(), offer: false };
            let _ = computersd::serve(claim(&socket, "computers").await, config).await;
        });
        self.services = vec![computers, backup, secrets, database, bus];
        self.start_chat();
    }

    fn start_chat(&mut self) {
        let socket = self.socket.clone();
        self.chat = Some(Running::start(async move || {
            let _ = chatd_imessage::serve(claim(&socket, "chat-imessage").await).await;
        }));
    }

    /// All of it goes at once, with the least warning there is.
    fn stop(&mut self) {
        self.chat = None;
        self.services.clear();
    }

    fn ask(&self, service: &str, method: &str, params: Value) -> Result<Value, String> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let bus = Client::connect(&self.socket).await.map_err(|e| e.to_string())?;
            bus.request(service, method, params).await.map_err(|e| e.to_string())
        })
    }

    /// As in Settings. The service may still be starting.
    #[track_caller]
    fn settings(&self, method: &str, params: Value) -> Value {
        let mut answer = Err(String::new());
        let end = Instant::now() + Duration::from_secs(10);
        while answer.is_err() && Instant::now() < end {
            answer = self.ask("computers", method, params.clone());
        }
        answer.unwrap()
    }

    /// Allow, or remove, every Mac that has asked to show its messages.
    #[track_caller]
    fn macs(&self, method: &str) {
        until("the Mac has asked", 15, || {
            let status = self.settings("status", Value::Null);
            let all = status["computers"].as_array().unwrap().clone();
            for c in &all {
                self.settings(method, json!({"key": c["key"], "permission": "messages"}));
            }
            !all.is_empty()
        });
    }

    /// The documents of a type, or none while the database is away.
    fn docs(&self, kind: &str, order: &str) -> Vec<Value> {
        let q = json!({"type": kind, "limit": 10_000, "orderBy": [[order, "asc"]]});
        let found = self.ask("db", "query", q).unwrap_or(Value::Null);
        let docs = found["docs"].as_array().cloned().unwrap_or_default();
        docs.into_iter().map(|d| d["data"].clone()).collect()
    }

    fn texts(&self) -> Vec<String> {
        let docs = self.docs("Message", "sent");
        docs.iter().map(|d| d["text"].as_str().unwrap_or("").to_owned()).collect()
    }

    /// The message the Mac calls `id`.
    fn message(&self, id: &str) -> Value {
        self.docs("Message", "sent").into_iter().find(|d| d["remoteId"] == id).unwrap_or(Value::Null)
    }

    fn is_empty(&self) -> bool {
        // An unanswered question isn't an empty database.
        self.ask("db", "query", json!({"type": "Message", "limit": 1})).is_ok()
            && ["ChatAccount", "Conversation", "Message"].iter().all(|t| self.docs(t, "$created").is_empty())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_file(&self.socket);
    }
}

struct Desk {
    relay: Relay,
    device: Device,
    mac: Mac,
    core: Arc<Core>,
    near: Arc<Mutex<Vec<Near>>>,
    _dir: TempDir,
}

/// How many seconds after [`NOON`] it is.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    (now - NOON) / 1000
}

/// A Mac with some messages, and a device that takes them once the Mac is allowed.
fn desk(name: &str) -> Desk {
    let dir = temp(name);
    let server = BackupServer::start(dir.0.join("server"));
    let (pi, core) = joined(&dir, &server, &["Todo"]);
    let core = Arc::new(core);
    let device = Device::new(dir.0.join("device"), *pi.keys.vault.computers_key());
    device.settings("set", json!({"messages": true}));
    let mac = mac();
    let t = now() - 1000;
    mac.say(1, 1, t, "a", "one");
    mac.say(1, 0, t + 1, "b", "two");
    mac.say(3, 2, t + 2, "c", "in the group");
    let near = Arc::new(Mutex::new(vec![device.near.clone()]));
    let relay = start(&core, &mac, &near);
    Desk { relay, device, mac, core, near, _dir: dir }
}

fn start(core: &Arc<Core>, mac: &Mac, near: &Arc<Mutex<Vec<Near>>>) -> Relay {
    let near = near.clone();
    let find = Box::new(move || near.lock().unwrap().clone());
    let sharing = Sharing::open(Some(mac.path.clone()), Box::new(mac.friends.clone()), &mac.dir.0);
    Relay::start(core.clone(), sharing, Arc::new(mac.texter.clone()), find, "Test Mac".into(), || {})
}

#[track_caller]
fn until(what: &str, seconds: u64, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !f() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Desk {
    fn share(&self, ids: &[&str]) {
        let share = ids.iter().map(|id| (*id).to_owned()).collect();
        let device = Some(self.device.near.device.clone());
        self.relay.set(Change { on: Some(true), share, device, ..Change::default() }).unwrap();
    }

    #[track_caller]
    fn stage(&self, stage: Stage, seconds: u64) {
        let end = Instant::now() + Duration::from_secs(seconds);
        while self.relay.status().stage != stage {
            assert!(Instant::now() < end, "never {stage:?}: {:?}", self.relay.status());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The first messages of `ids` are there.
    #[track_caller]
    fn shared(&self, ids: &[&str]) {
        self.share(ids);
        self.stage(Stage::Waiting, 15);
        assert!(self.device.texts().is_empty(), "nothing before it's allowed");
        self.device.macs("allow");
        self.stage(Stage::Ready, 60);
    }

    /// `each` messages in each of 4 more conversations. Returns their ids.
    fn many(&self, each: i64) -> Vec<String> {
        let t = now() - 100_000;
        self.mac.db.execute_batch("BEGIN").unwrap();
        for chat in 100..104 {
            let row = "INSERT INTO chat VALUES (?1, ?2, 45, ?2, 'SMS', NULL)";
            self.mac.db.execute(row, params![chat, format!("person {chat}")]).unwrap();
            for m in 0..each {
                let text = format!("{m}: a message of a usual length, more or less");
                self.mac.say(chat, m % 2, t + m, &format!("{chat}-{m}"), &text);
            }
        }
        self.mac.db.execute_batch("COMMIT").unwrap();
        (100..104).map(|c| format!("person {c}")).collect()
    }

    /// Everything of `many` is there, once, and in order.
    #[track_caller]
    fn all_there(&self, each: i64) {
        self.stage(Stage::Ready, 120);
        let docs = self.device.docs("Message", "sent");
        let mut ids: Vec<_> = docs.iter().map(|d| d["remoteId"].as_str().unwrap()).collect();
        assert_eq!(ids.len() as i64, each * 4);
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len() as i64, each * 4, "each is there once");
        assert_eq!(self.device.docs("Conversation", "remoteId").len(), 4);
        assert_eq!(self.device.docs("ChatAccount", "user").len(), 1);
    }
}

#[test]
fn each_kind_of_change_arrives() {
    let desk = desk("device-changes");
    desk.shared(&[ADA]);
    assert_eq!(desk.device.texts(), ["one", "two"]);
    let c = &desk.device.docs("Conversation", "remoteId")[0];
    assert_eq!((c["remoteId"].as_str(), c["lastMessage"]["text"].as_str()), (Some(ADA), Some("two")));

    let t = now();
    desk.mac.say(1, 1, t - 10, "d", "three");
    until("a new one", 5, || desk.device.texts() == ["one", "two", "three"]);
    until("what the list shows of it", 5, || {
        let c = &desk.device.docs("Conversation", "remoteId")[0];
        c["unread"] == 1 && c["lastMessage"]["text"] == "three"
    });

    desk.mac.set("d", "text = ?2, date_edited = 5", "three, edited");
    until("an edit", 5, || desk.device.message("d")["text"] == "three, edited");
    assert!(desk.device.message("d")["edited"].is_i64());
    desk.mac.react(1, 0, t - 5, "d", 2001, None);
    let like = json!([{"emoji": "👍", "count": 1, "mine": true}]);
    until("a reaction", 5, || desk.device.message("d")["reactions"] == like);
    desk.mac.react(1, 0, t - 4, "d", 3001, None);
    until("it's taken back", 5, || desk.device.message("d")["reactions"].is_null());
    desk.mac.set("d", "text = NULL, date_retracted = ?2", 5);
    until("it's unsent", 5, || desk.device.message("d")["redacted"] == true);
    assert_eq!(desk.device.message("d")["text"], "");
    desk.mac.db.execute("DELETE FROM message WHERE guid = 'b'", []).unwrap();
    until("a deletion", 5, || desk.device.message("b").is_null());
    desk.mac.say(1, 1, t - 1, "e", "Your verification code is 482913");
    until("a login code", 5, || desk.device.message("e")["kind"] == "notice");
    assert!(!desk.device.message("e").to_string().contains("482913"));
}

#[test]
fn people_get_their_names_and_lose_them() {
    let desk = desk("device-names");
    desk.mac.friends.are(&[("Ada Example", "(555) 010-0001")]);
    desk.shared(&[ADA]);
    let called = || {
        let sender = desk.device.message("a")["sender"]["name"].clone();
        (desk.device.docs("Conversation", "remoteId")[0]["name"].clone(), sender)
    };
    assert_eq!(called(), (json!(ADA), json!(ADA)));
    desk.relay.ask_for_names();
    until("her name", 5, || called() == (json!("Ada Example"), json!("Ada Example")));
    desk.mac.friends.answer(Access::Refused);
    until("her number", 5, || called() == (json!(ADA), json!(ADA)));
    assert_eq!(desk.device.texts(), ["one", "two"]);
}

#[test]
fn people_get_their_pictures_and_lose_them() {
    let desk = desk("device-photos");
    desk.mac.friends.are(&[("Ada Example", "(555) 010-0001")]);
    desk.mac.friends.picture("Ada Example", Some(picture(640, 90)));
    desk.mac.friends.answer(Access::Allowed);
    desk.shared(&[ADA]);
    let photo = || desk.device.docs("Conversation", "remoteId")[0]["members"][0]["photo"]["$blob"].clone();
    until("her picture", 10, || photo().is_string());
    let first = photo();
    desk.mac.friends.picture("Ada Example", Some(picture(640, 200)));
    until("another one", 10, || photo().is_string() && photo() != first);
    // What's new in the conversation leaves it there.
    let second = photo();
    desk.mac.say(1, 1, now(), "d", "three");
    until("a new message", 10, || desk.device.texts() == ["one", "two", "three"]);
    assert_eq!(photo(), second);
    desk.mac.friends.picture("Ada Example", None);
    until("none", 10, || photo().is_null());
    assert_eq!(desk.device.docs("Conversation", "remoteId")[0]["members"][0]["name"], "Ada Example");
}

#[test]
fn whats_no_longer_shared_goes() {
    let desk = desk("device-unshare");
    desk.shared(&[ADA, GROUP]);
    assert_eq!(desk.device.texts(), ["one", "two", "in the group"]);
    desk.relay.set(Change { unshare: vec![ADA.into()], ..Change::default() }).unwrap();
    until("one goes", 5, || {
        desk.device.texts() == ["in the group"] && desk.device.docs("Conversation", "remoteId").len() == 1
    });

    desk.relay.set(Change { on: Some(false), ..Change::default() }).unwrap();
    until("the rest goes", 10, || {
        desk.device.texts().is_empty() && desk.device.docs("Conversation", "remoteId").is_empty()
    });
    until("the Mac knows", 5, || desk.relay.status().holding.is_empty());
    // It's still allowed, so it comes back without a question.
    desk.share(&[]);
    until("and back", 15, || desk.device.texts() == ["in the group"]);
}

#[test]
fn allowed_again_it_gets_everything_anew() {
    let desk = desk("device-again");
    desk.shared(&[ADA]);
    desk.device.macs("remove");
    until("it's erased", 10, || desk.device.is_empty());
    desk.stage(Stage::Waiting, 30);
    desk.device.macs("allow");
    until("it's there again", 15, || desk.device.texts() == ["one", "two"]);

    // The same with the switch for all Macs, turned off while the Mac's is too.
    desk.device.settings("set", json!({"messages": false}));
    until("it's erased", 10, || desk.device.is_empty());
    desk.relay.set(Change { on: Some(false), ..Change::default() }).unwrap();
    until("the Mac knows", 5, || desk.relay.status().holding.is_empty());
}

#[test]
fn a_device_that_restarts_while_they_come_gets_them_all() {
    let mut desk = desk("device-restart");
    let ids = desk.many(400);
    let start = Instant::now();
    desk.share(&ids.iter().map(String::as_str).collect::<Vec<_>>());
    desk.stage(Stage::Waiting, 15);
    desk.device.macs("allow");
    until("some", 30, || desk.device.docs("Message", "sent").len() > 200);
    assert_eq!(desk.relay.status().stage, Stage::Passing, "it's in the middle");
    desk.device.stop();
    std::thread::sleep(Duration::from_millis(500));
    desk.device.start();
    desk.all_there(400);
    println!("with a restart: {:?}", start.elapsed());
}

#[test]
fn chatd_that_restarts_while_they_come_gets_them_all() {
    let mut desk = desk("device-chatd");
    let ids = desk.many(400);
    desk.share(&ids.iter().map(String::as_str).collect::<Vec<_>>());
    desk.stage(Stage::Waiting, 15);
    desk.device.macs("allow");
    until("some", 30, || desk.device.docs("Message", "sent").len() > 200);
    assert_eq!(desk.relay.status().stage, Stage::Passing, "it's in the middle");
    desk.device.chat = None;
    std::thread::sleep(Duration::from_millis(300));
    desk.device.start_chat();
    desk.all_there(400);

    // And when nothing is going on.
    desk.device.chat = None;
    desk.device.start_chat();
    desk.mac.say(100, 1, now(), "late", "afterwards");
    until("a new one", 30, || desk.device.message("late")["text"] == "afterwards");
}

/// Four conversations as full as they can be.
#[test]
fn a_full_first_send_arrives() {
    let desk = desk("device-full");
    let ids = desk.many(500);
    desk.share(&ids.iter().map(String::as_str).collect::<Vec<_>>());
    desk.stage(Stage::Waiting, 15);
    desk.device.macs("allow");
    let start = Instant::now();
    desk.all_there(500);
    println!("2,000 messages in {:?}", start.elapsed());
}

/// What the user writes on the device, as the Chat app does it.
impl Desk {
    /// Ada is shared, and replies are allowed.
    #[track_caller]
    fn replying(&self) {
        self.shared(&[ADA]);
        assert_eq!(self.ada()["data"]["readOnly"], true);
        self.replies(true);
    }

    #[track_caller]
    fn replies(&self, yes: bool) {
        self.relay.set(Change { replies: Some(yes), ..Change::default() }).unwrap();
        let (only, not) = if yes { ("textOnly", "readOnly") } else { ("readOnly", "textOnly") };
        until(&format!("it's {only}"), 15, || {
            let c = self.ada();
            c["data"][only] == true && c["data"][not].is_null()
        });
    }

    /// Her conversation's document, with its id.
    fn ada(&self) -> Value {
        let q = json!({"type": "Conversation", "where": {"remoteId": ADA}, "limit": 1});
        self.device.ask("db", "query", q).map_or(Value::Null, |mut found| found["docs"][0].take())
    }

    /// Returns the id of the document.
    #[track_caller]
    fn write(&self, text: &str) -> String {
        let sent = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
        let conversation = json!({"$link": self.ada()["id"]});
        let data = json!({"conversation": conversation, "outbox": true, "text": text, "sent": sent, "txnId": "first"});
        let made = self.device.ask("db", "create", json!({"type": "Message", "data": data})).unwrap();
        made["id"].as_str().unwrap().to_owned()
    }

    /// What the document `id` says now, if it's there.
    fn written(&self, id: &str) -> Value {
        let q = json!({"type": "Message", "where": {"$id": [id]}, "limit": 1});
        self.device.ask("db", "query", q).map_or(Value::Null, |found| found["docs"][0]["data"].clone())
    }

    /// `text` is there once, as the Mac's message `message`, also after another batch.
    #[track_caller]
    fn became(&self, text: &str, message: &str) {
        let one = || {
            let all = self.device.docs("Message", "sent");
            let all: Vec<_> = all.into_iter().filter(|d| d["text"] == text).collect();
            all.len() == 1 && all[0]["remoteId"] == message
        };
        until(&format!("{message} is there once"), 20, one);
        let d = self.device.message(message);
        assert!(["outbox", "sendError", "txnId"].iter().all(|k| d[k].is_null()), "{d}");
        assert_eq!(d["sender"]["me"], true);
        let later = format!("after {message}");
        self.mac.say(1, 1, now(), &later, &later);
        until("a batch", 10, || !self.device.message(&later).is_null());
        self.stage(Stage::Ready, 10);
        assert!(one());
    }
}

#[test]
fn a_reply_goes_out_once_and_is_there_once() {
    let desk = desk("device-reply");
    desk.replying();
    let first = desk.write("On my way 👋🏽\n\"soon\"");
    desk.became("On my way 👋🏽\n\"soon\"", "sent1");
    assert_eq!(desk.written(&first)["remoteId"], "sent1", "it's the document that was written");
    let second = desk.write("Here");
    desk.became("Here", "sent2");
    assert_eq!(desk.written(&second)["remoteId"], "sent2");
    let to = "any;-;+15550100001".to_owned();
    let asked = [(to.clone(), "On my way 👋🏽\n\"soon\"".to_owned()), (to, "Here".to_owned())];
    assert_eq!(desk.mac.texter.asked(), asked);
}

#[test]
fn a_reply_goes_out_once_though_both_ends_restart_meanwhile() {
    let mut desk = desk("device-reply-restart");
    desk.replying();
    desk.mac.texter.takes(Duration::from_secs(2));
    let id = desk.write("On my way");
    until("it's being sent", 10, || desk.mac.texter.asked().len() == 1);
    desk.device.chat = None;
    desk.relay.stop();
    assert_eq!(desk.written(&id)["outbox"], true);
    desk.device.start_chat();
    desk.relay = start(&desk.core, &desk.mac, &desk.near);
    desk.became("On my way", "sent1");
    assert_eq!(desk.mac.texter.asked().len(), 1);
}

#[test]
fn a_reply_that_failed_is_sent_again_only_when_the_user_says_so() {
    let desk = desk("device-reply-failed");
    desk.replying();
    desk.mac.texter.does(Some(Trouble::Refused), true);
    let id = desk.write("On my way");
    let why = "macOS doesn't let the Companion app use Messages on your Mac.";
    until("why", 10, || desk.written(&id)["sendError"] == why);
    assert_eq!(desk.written(&id)["outbox"], true);
    desk.mac.texter.does(None, false);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(desk.mac.texter.asked().len(), 1, "not by itself");
    // As Try again does.
    desk.device.ask("db", "update", json!({"id": id, "patch": {"sendError": null}})).unwrap();
    desk.became("On my way", "sent2");
    assert_eq!(desk.mac.texter.asked().len(), 2);
    let notes = std::fs::read(desk._dir.0.join("mac/messages-sent.json")).unwrap();
    let notes: Value = serde_json::from_slice(&notes).unwrap();
    assert_eq!(notes.as_object().unwrap().len(), 2, "each try has an id of its own");
}

#[test]
fn with_replies_off_its_for_reading_only_again() {
    let desk = desk("device-reply-off");
    desk.replying();
    desk.replies(false);
    assert_eq!(desk.device.texts(), ["one", "two"], "nothing was taken back for it");
    let id = desk.write("On my way");
    until("it's refused", 10, || desk.written(&id)["sendError"].is_string());
    assert!(desk.mac.texter.asked().is_empty());
}

/// A long send to the real services: 100 conversations of 60 messages. What the user does
/// meanwhile, and what's new, doesn't wait for the end of it.
#[test]
#[ignore = "takes a while"]
fn a_long_send_is_open_to_changes() {
    let desk = desk("device-long");
    let t = now() - 100_000;
    desk.mac.db.execute_batch("CREATE INDEX message_guid ON message (guid); BEGIN").unwrap();
    for chat in 100..200 {
        let row = "INSERT INTO chat VALUES (?1, ?2, 45, ?2, 'SMS', NULL)";
        desk.mac.db.execute(row, params![chat, format!("person {chat}")]).unwrap();
        for m in 0..60 {
            desk.mac.say(
                chat,
                m % 2,
                t + chat * 100 + m,
                &format!("{chat}-{m}"),
                "a message of a usual length",
            );
        }
    }
    desk.mac.db.execute_batch("COMMIT").unwrap();
    desk.relay.set(Change { all: Some(true), ..Change::default() }).unwrap();
    desk.share(&[]);
    desk.stage(Stage::Waiting, 15);
    desk.device.macs("allow");
    let start = Instant::now();
    until("the newest first", 60, || !desk.device.message("199-59").is_null());
    assert!(desk.device.message("150-0").is_null());
    until("the count", 10, || desk.relay.status().progress.sent > 0);
    println!("{:?} after {:?}", desk.relay.status().progress, start.elapsed());

    let (off, new) = (Instant::now(), Instant::now());
    desk.relay.set(Change { unshare: vec!["person 199".into()], ..Change::default() }).unwrap();
    until("one goes", 20, || desk.device.message("199-59").is_null());
    println!("switched off after {:?}, {:?}", off.elapsed(), desk.relay.status().progress);
    desk.mac.say(198, 1, now(), "new", "something new");
    until("a new one", 60, || !desk.device.message("new").is_null());
    println!("a new one after {:?}, {:?}", new.elapsed(), desk.relay.status().progress);
    desk.stage(Stage::Ready, 300);
    println!("all after {:?}", start.elapsed());
    assert_eq!(desk.relay.status().why, None, "the connection held");
    let conversations = desk.device.docs("Conversation", "remoteId");
    assert_eq!(conversations.len(), 100, "of the 101 there are");
    assert!(conversations.iter().all(|c| c["remoteId"] != "person 199"));
}
