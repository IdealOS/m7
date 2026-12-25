//! chatd-imessage with dbd on a real broker, computersd's part played here.

use std::path::PathBuf;

use bus_client::{CallError, Client};
use computer_link::messages::{
    Change, Conversation, DAYS, File, Kind, MAX_MESSAGES, MAX_TEXT, Message, Person, Reaction,
};
use protocol::chat::{ChatStatus, SERVICE};
use protocol::db::Doc;
use serde_json::{Value, json};
use tokio::net::UnixListener;

const MIN: i64 = 60_000;

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

struct Test {
    dir: PathBuf,
    /// As computersd.
    link: Client,
    app: Client,
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Test {
    async fn start(name: &str) -> Test {
        let dir = std::env::temp_dir().join(format!("chatd-imessage-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        let path = dir.join("idealos.db");
        let bus = Client::connect(&socket).await.unwrap();
        bus.claim(protocol::db::SERVICE).await.unwrap();
        tokio::spawn(dbd::serve(bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
        let bus = Client::connect(&socket).await.unwrap();
        bus.claim(SERVICE).await.unwrap();
        tokio::task::spawn_local(chatd_imessage::serve(bus));
        let link = Client::connect(&socket).await.unwrap();
        link.claim(protocol::computers::SERVICE).await.unwrap();
        Test { dir, link, app: Client::connect(&socket).await.unwrap() }
    }

    async fn relay(&self, method: &str, params: Value) -> Result<Value, String> {
        self.link.request(SERVICE, method, params).await.map_err(|e| match e {
            CallError::Bus(e) => e.code,
            e => e.to_string(),
        })
    }

    async fn open(&self, computer: &str) -> String {
        let v = self.relay("relay_open", json!({"computer": computer, "name": "Studio"})).await.unwrap();
        v["store"].as_str().unwrap().into()
    }

    async fn batch(&self, computer: &str, shared: Option<&[&str]>, changes: Vec<Change>) {
        let b = json!({"computer": computer, "shared": shared, "changes": changes});
        self.relay("relay_batch", b).await.unwrap();
    }

    async fn docs(&self, q: Value) -> Vec<Doc> {
        let v = self.app.request(protocol::db::SERVICE, "query", q).await.unwrap();
        serde_json::from_value(v["docs"].clone()).unwrap()
    }

    async fn all(&self, doc_type: &str) -> Vec<Doc> {
        self.docs(json!({"type": doc_type, "limit": 5000})).await
    }

    async fn said(&self) -> Vec<Doc> {
        self.docs(json!({"type": "Message", "orderBy": [["sent", "asc"]], "limit": 5000})).await
    }

    async fn conversation(&self, remote: &str) -> Doc {
        self.docs(json!({"type": "Conversation", "where": {"remoteId": remote}})).await.pop().unwrap()
    }

    /// Wait until `d` has `field` as `ok` says.
    async fn until(&self, id: &str, ok: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..500 {
            let v = self.app.request(protocol::db::SERVICE, "get", json!({"id": id})).await.unwrap();
            if ok(&v["data"]) {
                return v["data"].clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("{id} never got there");
    }

    async fn update(&self, id: &str, patch: Value) {
        self.app.request(protocol::db::SERVICE, "update", json!({"id": id, "patch": patch})).await.unwrap();
    }
}

fn ada(name: Option<&str>) -> Change {
    let people = vec![Person { address: "ada@example.com".into(), name: name.map(Into::into) }];
    Change::Conversation(Conversation {
        id: "ada".into(),
        people,
        service: "iMessage".into(),
        ..Default::default()
    })
}

fn from_ada(id: &str, sent: i64, text: &str) -> Message {
    Message {
        id: id.into(),
        conversation: "ada".into(),
        from: Some("ada@example.com".into()),
        sent,
        text: text.into(),
        ..Default::default()
    }
}

fn run(name: &'static str, test: impl AsyncFnOnce(Test)) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&rt, async { test(Test::start(name).await).await });
}

#[test]
fn a_macs_messages_become_documents() {
    run("documents", async |t| {
        let store = t.open("mac").await;
        let at = now() - 10 * MIN;
        let say = |m: Message| Change::Message(m);
        let mine = Message { mine: true, from: None, ..from_ada("m2", at + MIN, "Yes") };
        let failed = Message { failed: true, reply_to: Some("m1".into()), ..mine.clone() };
        let picture = File { name: "cat.jpg".into(), mime: Some("image/jpeg".into()), size: 9 };
        let changes = vec![
            ada(None),
            say(from_ada("m1", at, "Lunch?")),
            say(failed),
            say(Message {
                reactions: vec![Reaction { emoji: "👍".into(), count: 1, mine: true }],
                edited: true,
                ..from_ada("m3", at + 2 * MIN, "12:30\n\nat the usual place")
            }),
            say(Message { kind: Kind::Code, ..from_ada("m4", at + 3 * MIN, "123456") }),
            say(Message { kind: Kind::Unsent, ..from_ada("m5", at + 4 * MIN, "oops") }),
            say(Message { kind: Kind::Event, ..from_ada("m6", at + 5 * MIN, "Ada left") }),
            say(Message { files: vec![picture], ..from_ada("m7", at + 6 * MIN, "") }),
            // Of a conversation that isn't shared.
            say(Message { conversation: "bob".into(), ..from_ada("b1", at, "secret") }),
        ];
        t.batch("mac", Some(&["ada"]), changes.clone()).await;

        let c = t.conversation("ada").await;
        assert_eq!((&c.data["name"], &c.data["network"]), (&json!("ada@example.com"), &json!("imessage")));
        assert_eq!((&c.data["readOnly"], &c.data["kind"]), (&json!(true), &json!("direct")));
        // After "Yes", but neither what was unsent nor what happened.
        assert_eq!(c.data["unread"], 3);
        assert_eq!(c.data["lastMessage"]["text"], "cat.jpg");
        let m = t.said().await;
        assert_eq!(
            m.iter().map(|d| &d.data["remoteId"]).collect::<Vec<_>>(),
            ["m1", "m2", "m3", "m4", "m5", "m6", "m7"]
        );
        assert_eq!(m[1].data["sender"], json!({"id": "me", "name": "You", "me": true}));
        assert_eq!(m[1].data["replyTo"], json!({"$link": m[0].id}));
        assert!(m[1].data["syncError"].is_string() && !m[0].data.contains_key("syncError"));
        assert_eq!(m[2].data["reactions"], json!([{"emoji": "👍", "count": 1, "mine": true}]));
        assert_eq!(m[2].data["edited"], at + 2 * MIN);
        assert_eq!(m[4].data["redacted"], true);
        assert_eq!(m[5].data["kind"], "system");
        assert_eq!(m[6].data["attachments"][0]["name"], "cat.jpg");
        let text = serde_json::to_string(&m).unwrap();
        for left_out in ["123456", "oops", "secret"] {
            assert!(!text.contains(left_out), "{left_out}");
        }

        // The same again writes nothing, on another connection, which goes to the same store.
        assert_eq!(t.open("mac").await, store);
        t.batch("mac", Some(&["ada"]), changes).await;
        assert_eq!(t.said().await, m);
        assert_eq!(t.conversation("ada").await, c);

        // A name from the Mac's contacts goes to what she wrote before too.
        t.batch("mac", None, vec![ada(Some("Ada Lovelace"))]).await;
        assert_eq!(t.conversation("ada").await.data["name"], "Ada Lovelace");
        assert_eq!(
            t.said().await[0].data["sender"],
            json!({"id": "ada@example.com", "name": "Ada Lovelace"})
        );

        // Deleted there, it's gone here, and one that failed can still be sent.
        let gone = Change::Gone { conversation: "ada".into(), messages: vec!["m7".into(), "none".into()] };
        t.batch("mac", None, vec![say(mine), gone]).await;
        let m = t.said().await;
        assert_eq!(m.len(), 6);
        assert!(!m[1].data.contains_key("syncError") && !m[1].data.contains_key("replyTo"));
        assert_eq!(t.conversation("ada").await.data["lastMessage"]["text"], "Ada left");

        let status: ChatStatus =
            serde_json::from_value(t.app.request(SERVICE, "status", Value::Null).await.unwrap()).unwrap();
        assert_eq!((status.service.as_str(), status.accounts.len()), ("imessage", 1));
    });
}

#[test]
fn what_isnt_shared_or_allowed_any_more_is_erased() {
    run("erased", async |t| {
        let first = t.open("mac").await;
        let b = |id: &str| {
            let Change::Conversation(c) = ada(None) else { unreachable!() };
            Change::Conversation(Conversation { id: id.into(), ..c })
        };
        let hi =
            |id: &str| Change::Message(Message { conversation: id.into(), ..from_ada("x", now(), "hi") });
        t.batch("mac", Some(&["ada", "bob"]), vec![b("ada"), b("bob"), hi("ada"), hi("bob")]).await;
        t.open("other").await;
        t.batch("other", Some(&["ada"]), vec![b("ada"), hi("ada")]).await;
        assert_eq!((t.all("Conversation").await.len(), t.said().await.len()), (3, 3));

        let bob = t.conversation("bob").await;
        t.batch("mac", Some(&["ada"]), Vec::new()).await;
        assert_eq!((t.all("Conversation").await.len(), t.said().await.len()), (2, 2));
        let history = t.app.request(protocol::db::SERVICE, "history", json!({"id": bob.id})).await;
        assert!(history.is_err() || history.unwrap()["versions"] == json!([]), "nor what it was");

        // Only one computer is allowed now. The other's connection is no good any more.
        t.relay("relay_allowed", json!({"computers": ["other"]})).await.unwrap();
        assert_eq!((t.all("ChatAccount").await.len(), t.said().await.len()), (1, 1));
        let late = json!({"computer": "mac", "changes": [hi("ada")]});
        assert_eq!(t.relay("relay_batch", late).await.unwrap_err(), "not_open");
        // Allowed again, it's a new store, so the Mac sends everything.
        assert_ne!(t.open("mac").await, first);
        // Which it can't without saying what's shared.
        assert!(t.relay("relay_batch", json!({"computer": "mac", "changes": [hi("ada")]})).await.is_err());
        assert_eq!(t.said().await.len(), 1);
    });
}

#[test]
fn it_reads_and_mutes_here_but_sends_nothing() {
    run("reads", async |t| {
        t.open("mac").await;
        let at = now() - 10 * MIN;
        let changes = (0..3).map(|n| Change::Message(from_ada(&format!("m{n}"), at + n * MIN, "hi")));
        t.batch("mac", Some(&["ada"]), std::iter::once(ada(None)).chain(changes).collect()).await;
        let c = t.conversation("ada").await;
        assert_eq!(c.data["unread"], 3);
        t.update(&c.id, json!({"readUpTo": at + MIN, "muted": true, "pending": true})).await;
        let d = t.until(&c.id, |d| d.get("pending").is_none()).await;
        assert_eq!((&d["unread"], &d["muted"]), (&json!(1), &json!(true)));
        // The Mac has read less, or more.
        let read = |read: i64| {
            let Change::Conversation(c) = ada(None) else { unreachable!() };
            Change::Conversation(Conversation { read, ..c })
        };
        t.batch("mac", None, vec![read(at)]).await;
        assert_eq!(t.conversation("ada").await.data["unread"], 1);
        t.batch("mac", None, vec![read(at + 9 * MIN)]).await;
        let c = t.conversation("ada").await;
        assert_eq!((&c.data["unread"], &c.data["muted"]), (&json!(0), &json!(true)));

        let m = json!({"type": "Message", "data": {"conversation": {"$link": c.id}, "outbox": true, "text": "hello", "sent": now(), "txnId": "1"}});
        let m = t.app.request(protocol::db::SERVICE, "create", m).await.unwrap();
        t.until(m["id"].as_str().unwrap(), |d| d["sendError"].is_string()).await;
    });
}

#[test]
fn a_long_batch_keeps_its_order_and_its_answers() {
    run("long", async |t| {
        t.open("mac").await;
        let at = now() - 1000 * MIN;
        // Each answers the one before it, and some come twice, the later as it is now.
        let mut changes = vec![ada(None)];
        for n in 0..120 {
            let answers = (n % 3 == 1).then(|| format!("m{}", n - 1));
            let m = Message { reply_to: answers, ..from_ada(&format!("m{n}"), at + n * MIN, "first") };
            changes.push(Change::Message(m.clone()));
            if n % 10 == 0 {
                changes.push(Change::Message(Message { text: "edited".into(), ..m }));
            }
            if n % 40 == 5 {
                changes.push(Change::Gone { conversation: "ada".into(), messages: vec![format!("m{n}")] });
            }
        }
        t.batch("mac", Some(&["ada"]), changes.clone()).await;
        // Sent again, nothing changes but those that were taken back in between.
        for _ in 0..2 {
            let said = t.said().await;
            assert_eq!(said.len(), 117);
            let by: std::collections::HashMap<&str, &Doc> =
                said.iter().map(|d| (d.data["remoteId"].as_str().unwrap(), d)).collect();
            assert!(!by.contains_key("m45"));
            assert_eq!(
                (&by["m30"].data["text"], &by["m31"].data["text"]),
                (&json!("edited"), &json!("first"))
            );
            assert_eq!(by["m31"].data["replyTo"]["$link"], json!(by["m30"].id));
            t.batch("mac", None, changes.clone()).await;
        }
    });
}

#[test]
fn nothing_the_mac_says_is_trusted() {
    run("untrusted", async |t| {
        // Only computersd is heard.
        let e = t.app.request(SERVICE, "relay_open", json!({"computer": "mac", "name": "Mac"})).await;
        assert!(matches!(e, Err(CallError::Bus(e)) if e.code == "permission_denied"));
        t.open("mac").await;
        let (long, wide) = ("é".repeat(MAX_TEXT), "é".repeat(1000));
        let worst = Message {
            text: long,
            files: vec![File { name: String::new(), mime: Some(wide.clone()), size: u64::MAX }; 100],
            reactions: vec![Reaction { emoji: wide.clone(), count: u32::MAX, mine: false }; 100],
            ..from_ada("worst", i64::MAX, "")
        };
        let nobody = Message { from: None, ..from_ada("nobody", i64::MIN, "") };
        let people = vec![Person { address: wide.clone(), name: Some(wide.clone()) }; 200];
        let crowd = Conversation {
            id: "ada".into(),
            name: Some(wide.clone()),
            people,
            service: wide,
            ..Default::default()
        };
        let empty = Conversation::default();
        t.batch(
            "mac",
            Some(&["ada", ""]),
            vec![
                Change::Conversation(crowd),
                Change::Conversation(empty),
                Change::Message(worst),
                Change::Message(nobody),
                Change::Message(Message::default()),
            ],
        )
        .await;
        assert_eq!(t.all("Conversation").await.len(), 1);
        // The one from long ago went at once.
        let m = t.said().await.pop().unwrap();
        assert_eq!((&m.data["remoteId"], &m.data["truncated"]), (&json!("worst"), &json!(true)));
        assert!(m.data["sent"].as_i64().unwrap() <= now() + 25 * 60 * MIN);

        // No more than so many are kept, the newest, and none that are too old.
        let at = now() - 1000 * MIN;
        for n in 0..12 {
            let some = (0..50).map(|i| Change::Message(from_ada(&format!("{n}-{i}"), at + n * 50 + i, "x")));
            t.batch("mac", None, some.collect()).await;
        }
        t.batch("mac", None, vec![Change::Message(from_ada("old", now() - (DAYS + 1) * 1440 * MIN, "x"))])
            .await;
        let m = t.said().await;
        assert_eq!(m.len(), MAX_MESSAGES);
        assert_eq!(m[0].data["remoteId"], "2-1");
    });
}
