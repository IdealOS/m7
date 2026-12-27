//! chatd-imessage with dbd on a real broker, computersd's part played here.

use std::path::PathBuf;

use base64::prelude::{BASE64_STANDARD, Engine};
use bus_client::{CallError, Client, Stream};
use computer_link::messages::{
    Change, Conversation, DAYS, File, Kind, MAX_MESSAGES, MAX_TEXT, Message, Person, Reaction,
};
use protocol::chat::{ChatStatus, DUMMY_SERVICE, IMESSAGE_SERVICE as SERVICE};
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

    /// Connected, and the user of the Mac lets this device send. Returns what it's to send.
    async fn sends(&self, computer: &str) -> Stream {
        let open = json!({"computer": computer, "name": "Studio", "sends": true});
        self.relay("relay_open", open).await.unwrap();
        self.link.request_stream(SERVICE, "relay_sends", json!({"computer": computer})).await.unwrap()
    }

    async fn outcome(&self, computer: &str, id: &Value, outcome: Value) {
        let p = json!({"computer": computer, "id": id, "outcome": outcome});
        self.relay("relay_sent", p).await.unwrap();
    }

    /// As the Chat app does. Returns the document's id.
    async fn write(&self, conversation: &str, text: &str, sent: i64) -> String {
        let data = json!({"conversation": {"$link": conversation}, "outbox": true, "text": text, "sent": sent, "txnId": "1"});
        let p = json!({"type": "Message", "data": data});
        let m = self.app.request(protocol::db::SERVICE, "create", p).await.unwrap();
        m["id"].as_str().unwrap().into()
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

        // Her photo comes on its own, and stays when the rest is said again.
        let photo = |address: &str, jpeg: Option<&[u8]>| Change::Photo {
            conversation: "ada".into(),
            address: address.into(),
            jpeg: jpeg.map(|j| BASE64_STANDARD.encode(j)),
        };
        let shown = async || t.conversation("ada").await.data["members"][0]["photo"]["$blob"].clone();
        let jpeg: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];
        t.batch("mac", None, vec![photo("ada@example.com", Some(jpeg)), photo("bob", Some(jpeg))]).await;
        let first = shown().await;
        assert!(first.as_str().is_some_and(|h| h.len() == 64), "{first}");
        t.batch("mac", None, vec![ada(Some("Ada Lovelace"))]).await;
        assert_eq!(shown().await, first);
        // Only a JPEG is one.
        t.batch("mac", None, vec![photo("ada@example.com", Some(b"<svg/>"))]).await;
        assert_eq!(shown().await, Value::Null);
        t.batch("mac", None, vec![photo("ada@example.com", Some(jpeg))]).await;
        t.batch("mac", None, vec![photo("ada@example.com", None)]).await;
        assert_eq!(shown().await, Value::Null);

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

async fn next(sends: &mut Stream) -> Value {
    let part = tokio::time::timeout(std::time::Duration::from_secs(5), sends.next()).await;
    part.expect("it's handed over in time").unwrap().unwrap()
}

async fn nothing(sends: &mut Stream) {
    let wait = std::time::Duration::from_millis(300);
    assert!(tokio::time::timeout(wait, sends.next()).await.is_err(), "it was handed over again");
}

#[test]
fn a_message_goes_through_the_mac_once() {
    run("sends", async |t| {
        let mut sends = t.sends("mac").await;
        let hi = Change::Message(from_ada("m0", now() - MIN, "hi"));
        t.batch("mac", Some(&["ada"]), vec![ada(None), hi]).await;
        let c = t.conversation("ada").await;
        assert_eq!((c.data.get("readOnly"), &c.data["textOnly"]), (None, &json!(true)));

        let first = t.write(&c.id, "Hello, \"Ada\"\n👋", now()).await;
        let asked = next(&mut sends).await;
        assert_eq!((&asked["conversation"], &asked["text"]), (&json!("ada"), &json!("Hello, \"Ada\"\n👋")));
        // It's not handed over again, whatever else changes.
        let second = t.write(&c.id, "And?", now()).await;
        let then = next(&mut sends).await;
        assert_eq!(then["text"], "And?");
        nothing(&mut sends).await;

        // The connection is lost before the Mac could say. The next one is handed both, as
        // the same messages, so that it can tell.
        drop(sends);
        let mut sends = t.sends("mac").await;
        assert_eq!((next(&mut sends).await, next(&mut sends).await), (asked.clone(), then.clone()));

        // The Mac says so first, and passes the message on afterwards.
        t.outcome("mac", &asked["id"], json!({"type": "sent", "message": "m1"})).await;
        let d = t.until(&first, |d| d.get("outbox").is_none()).await;
        assert_eq!((&d["remoteId"], &d["sender"]["me"]), (&json!("m1"), &json!(true)));
        let mine = |id: &str, text: &str| {
            Change::Message(Message { mine: true, from: None, ..from_ada(id, now(), text) })
        };
        t.batch("mac", Some(&["ada"]), vec![mine("m1", "Hello, \"Ada\"\n👋")]).await;
        // Or the other way round.
        t.batch("mac", None, vec![mine("m2", "And?")]).await;
        assert_eq!(t.said().await.len(), 4);
        t.outcome("mac", &then["id"], json!({"type": "sent", "message": "m2"})).await;
        let ids: Vec<String> = t.said().await.into_iter().map(|d| d.id).collect();
        assert!(ids.len() == 3 && ids.contains(&first) && !ids.contains(&second), "{ids:?}");
        let c = t.conversation("ada").await;
        assert_eq!((&c.data["unread"], &c.data["lastMessage"]["text"]), (&json!(0), &json!("And?")));
        // Said again, it changes nothing.
        t.outcome("mac", &then["id"], json!({"type": "failed", "reason": "no"})).await;
        assert_eq!(t.said().await.len(), 3);
        nothing(&mut sends).await;
    });
}

#[test]
fn one_that_isnt_sent_is_tried_again_only_when_asked() {
    run("again", async |t| {
        let mut sends = t.sends("mac").await;
        t.batch("mac", Some(&["ada"]), vec![ada(None)]).await;
        let c = t.conversation("ada").await;
        let id = t.write(&c.id, "Hello", now()).await;
        let mut asked = next(&mut sends).await;
        for (outcome, why) in [
            (json!({"type": "failed", "reason": "Messages isn't allowed"}), "Messages isn't allowed"),
            (json!({"type": "unsure", "reason": "é".repeat(5000)}), "é"),
            (json!({"type": "sent", "message": ""}), "Your Mac hasn't"),
        ] {
            t.outcome("mac", &asked["id"], outcome).await;
            let d = t.until(&id, |d| d["sendError"].is_string()).await;
            let said = d["sendError"].as_str().unwrap();
            assert!(said.starts_with(why) && said.len() <= 512 && d["outbox"] == true, "{said}");
            nothing(&mut sends).await;
            t.update(&id, json!({"sendError": null})).await;
            let again = next(&mut sends).await;
            assert_ne!(again["id"], asked["id"], "it's another try, for the Mac to send");
            // What the Mac still says of the earlier one is no news.
            t.outcome("mac", &asked["id"], json!({"type": "sent", "message": "old"})).await;
            assert_eq!(t.said().await[0].data["outbox"], true);
            asked = again;
        }

        // Another computer has no say in it, nor any app.
        t.sends("other").await;
        t.outcome("other", &asked["id"], json!({"type": "sent", "message": "m"})).await;
        let e = t
            .app
            .request(
                SERVICE,
                "relay_sent",
                json!({"computer": "mac", "id": asked["id"], "outcome": {"type": "sent", "message": "m"}}),
            )
            .await;
        assert!(matches!(e, Err(CallError::Bus(e)) if e.code == "permission_denied"));
        let mut e = t.app.request_stream(SERVICE, "relay_sends", json!({"computer": "mac"})).await.unwrap();
        assert!(matches!(e.next().await, Some(Err(CallError::Bus(e))) if e.code == "permission_denied"));
        assert_eq!(t.said().await[0].data["outbox"], true);
        // Discarded, it's of no interest what came of it.
        t.app.request(protocol::db::SERVICE, "delete", json!({"id": id})).await.unwrap();
        t.outcome("mac", &asked["id"], json!({"type": "sent", "message": "m"})).await;
        assert!(t.said().await.is_empty());

        // What can't be sent is refused here.
        for (data, why) in [
            (json!({"text": "x".repeat(MAX_TEXT + 1)}), "too long"),
            (json!({"text": " "}), "Only text"),
            (json!({"text": "yes", "replyTo": {"$link": c.id}}), "Only text"),
        ] {
            let mut data = data;
            data["conversation"] = json!({"$link": c.id});
            data["outbox"] = json!(true);
            data["sent"] = json!(now());
            let p = json!({"type": "Message", "data": data});
            let m = t.app.request(protocol::db::SERVICE, "create", p).await.unwrap();
            let d = t.until(m["id"].as_str().unwrap(), |d| d["sendError"].is_string()).await;
            assert!(d["sendError"].as_str().unwrap().contains(why), "{d}");
        }
        nothing(&mut sends).await;

        // Turned off on the Mac, it's for reading only again.
        t.open("mac").await;
        let c = t.conversation("ada").await;
        assert_eq!((&c.data["readOnly"], c.data.get("textOnly")), (&json!(true), None));
        let e = t.relay("relay_sends", json!({"computer": "mac"})).await;
        assert!(e.is_err());
        let id = t.write(&c.id, "Hello?", now()).await;
        t.until(&id, |d| d["sendError"].is_string()).await;
    });
}

#[test]
fn a_mac_that_says_nothing_isnt_waited_for_forever() {
    run("silent", async |t| {
        t.sends("mac").await;
        t.batch("mac", Some(&["ada"]), vec![ada(None)]).await;
        let c = t.conversation("ada").await;
        // Its stream was dropped at once: the Mac isn't there.
        let id = t.write(&c.id, "Hello", now()).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!t.said().await[0].data.contains_key("sendError"), "it may come back");
        let mut sends = t.sends("mac").await;
        let asked = next(&mut sends).await;
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(100)).await;
        tokio::time::resume();
        let d = t.until(&id, |d| d["sendError"].is_string()).await;
        assert!(d["sendError"].as_str().unwrap().starts_with("Your Mac hasn't"));
        // It's still the same message when it's tried again, so the Mac won't send it twice.
        t.update(&id, json!({"sendError": null})).await;
        assert_eq!(next(&mut sends).await, asked);
        t.outcome("mac", &asked["id"], json!({"type": "sent", "message": "m"})).await;
        t.until(&id, |d| d["remoteId"] == "m").await;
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

#[tokio::test]
async fn another_chat_service_runs_beside_it() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let t = Test::start("beside").await;
            let dummy = Client::connect(t.dir.join("bus.sock")).await.unwrap();
            dummy.claim(DUMMY_SERVICE).await.unwrap();
            tokio::task::spawn_local(chatd_dummy::serve(dummy, chatd_dummy::Config::still(now())));

            // A Mac's messages arrive as they do without it.
            let mut to_send = t.sends("a").await;
            t.batch(
                "a",
                Some(&["ada"]),
                vec![ada(Some("Ada")), Change::Message(from_ada("1", now(), "Hello"))],
            )
            .await;
            let macs = t.conversation("ada").await;
            let friends = loop {
                let q = json!({"type": "Conversation", "where": {"remoteId": "!ada:dummy.example"}});
                match t.docs(q).await.pop() {
                    Some(d) if d.data.contains_key("lastMessage") => break d,
                    _ => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                }
            };

            // Each sends what's in its own conversations, and leaves the other's alone.
            let through_mac = t.write(&macs.id, "Through the Mac", now()).await;
            let to_friend = t.write(&friends.id, "To the friend", now()).await;
            let handed = to_send.next().await.unwrap().unwrap();
            assert_eq!(handed["text"], "Through the Mac");
            t.until(&to_friend, |d| d["remoteId"].is_string() && d["outbox"] != true).await;
            let waits = t.until(&through_mac, |_| true).await;
            assert_eq!((&waits["outbox"], &waits["sendError"]), (&json!(true), &Value::Null));
            t.outcome("a", &handed["id"], json!({"type": "sent", "message": "mine"})).await;
            t.until(&through_mac, |d| d["remoteId"] == "mine" && d["outbox"] != true).await;
            let more = tokio::time::timeout(std::time::Duration::from_millis(200), to_send.next()).await;
            assert!(more.is_err(), "the Mac was handed {more:?}");

            // Each says how its own accounts are.
            for (name, kind) in [(SERVICE, "imessage"), (DUMMY_SERVICE, "dummy")] {
                let status = t.app.request(name, "status", Value::Null).await.unwrap();
                let status: ChatStatus = serde_json::from_value(status).unwrap();
                assert_eq!((status.service.as_str(), status.accounts.len()), (kind, 1));
            }
            assert_eq!(t.all("ChatAccount").await.len(), 2);
        })
        .await;
}
