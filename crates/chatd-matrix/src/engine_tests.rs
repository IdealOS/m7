//! The engine with an in-memory database and a network that's only a list of messages.

use super::*;
use crate::docs::StoreDocs;
use crate::net::{Done, Page, Reaction};

const ROOM: &str = "!den:x";

/// A network of one room.
struct Fake {
    room: RefCell<Known>,
    page: RefCell<Page>,
    /// What the engine asked for.
    asked: RefCell<Vec<String>>,
    /// What it answers next, if not yes.
    says: RefCell<Option<Fail>>,
}

impl Fake {
    fn ask(&self, what: String) -> Done<()> {
        self.asked.borrow_mut().push(what);
        self.says.borrow_mut().take().map_or(Ok(()), Err)
    }
    fn taken(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.borrow_mut())
    }
}

impl Net for Fake {
    async fn room(&self, _: &str) -> Done<Known> {
        Ok(self.room.borrow().clone())
    }
    async fn page(&self, _: &str, _: usize, _: Option<&str>) -> Done<Page> {
        Ok(self.page.borrow().clone())
    }
    async fn send(&self, _: &str, text: &str, reply_to: Option<&str>, txn: &str) -> Done<String> {
        self.ask(format!("send {text} to {reply_to:?} as {txn}")).map(|()| format!("$sent-{txn}"))
    }
    async fn edit(&self, _: &str, id: &str, text: &str) -> Done<()> {
        self.ask(format!("edit {id} {text}"))
    }
    async fn redact(&self, _: &str, id: &str) -> Done<()> {
        self.ask(format!("redact {id}"))
    }
    async fn react(&self, _: &str, id: &str, emoji: &str, on: bool) -> Done<()> {
        self.ask(format!("react {id} {emoji} {on}"))
    }
    async fn read(&self, _: &str, id: &str) -> Done<()> {
        self.ask(format!("read {id}"))
    }
    async fn mute(&self, _: &str, on: bool) -> Done<()> {
        self.ask(format!("mute {on}"))
    }
}

fn who(name: &str) -> Person {
    Person { id: format!("@{}:x", name.to_lowercase()), name: name.into() }
}

/// `text` from Ada, unless it's said to be from me.
fn msg(id: &str, sent: i64, text: &str) -> Msg {
    Msg {
        id: id.into(),
        kind: "text",
        sender: who("Ada"),
        mine: false,
        text: text.into(),
        html: None,
        sent,
        reply_to: None,
        thread: None,
        reactions: Vec::new(),
        attachments: Vec::new(),
        mentions_me: false,
        edited: None,
        redacted: false,
        txn: None,
    }
}

fn my(id: &str, sent: i64, text: &str) -> Msg {
    Msg { sender: who("Me"), mine: true, ..msg(id, sent, text) }
}

fn room() -> Room {
    Room {
        name: "Den".into(),
        kind: "group",
        space: None,
        members: vec![who("Ada")],
        member_count: 2,
        encrypted: true,
        muted: false,
        read_only: false,
    }
}

type Tried = Engine<StoreDocs, Fake>;

async fn engine(messages: Vec<Msg>, read: Option<&str>) -> Tried {
    let docs = StoreDocs::new();
    let account = docs.create(ACCOUNT, patch(json!({"service": KIND, "user": "@me:x"}))).await.unwrap().id;
    let net = Fake {
        room: RefCell::new(Known::In(Box::new(room()))),
        page: RefCell::new(Page { messages, read: read.map(|r| (r.to_owned(), 0)) }),
        asked: RefCell::default(),
        says: RefCell::default(),
    };
    let e = Engine::new(docs, net, account, who("Me"), None);
    e.load().await.unwrap();
    e.refresh(ROOM).await.unwrap();
    e
}

async fn convo(e: &Tried) -> Doc {
    e.docs.query(query(json!({"type": CONVERSATION}))).await.unwrap().pop().expect("a conversation")
}

async fn messages(e: &Tried) -> Vec<Doc> {
    e.docs.query(query(json!({"type": MESSAGE, "orderBy": [["sent", "asc"]], "limit": 10000}))).await.unwrap()
}

/// What an app does: change a document.
async fn change(e: &Tried, id: &str, p: Value) {
    e.docs.update(id, patch(p)).await.unwrap();
}

/// What an app does: put a message in the outbox. Its document's id.
async fn write(e: &Tried, text: &str, sent: i64, txn: &str) -> String {
    let c = convo(e).await.id;
    let m = json!({"conversation": link(&c), "text": text, "sent": sent, "outbox": true, "txnId": txn});
    e.docs.create(MESSAGE, patch(m)).await.unwrap().id
}

#[tokio::test]
async fn a_room_becomes_documents() {
    let mut second = msg("$2", 20, "hello   there\nyou");
    second.reply_to = Some("$1".into());
    second.mentions_me = true;
    second.reactions = vec![Reaction { emoji: "👍".into(), count: 2, mine: true }];
    let e = engine(vec![my("$1", 10, "hi"), second, msg("$3", 30, "all")], Some("$1")).await;
    let c = convo(&e).await.data;
    assert_eq!((&c["name"], &c["remoteId"], &c["service"]), (&json!("Den"), &json!(ROOM), &json!("matrix")));
    assert_eq!((&c["unread"], &c["mentions"], &c["readUpTo"]), (&json!(2), &json!(1), &json!(10)));
    assert_eq!(c["lastMessage"], json!({"text": "all", "sender": "Ada", "sent": 30}));
    let m = messages(&e).await;
    assert_eq!(m[0].data["sender"], json!({"id": "@me:x", "name": "Me", "me": true}));
    assert_eq!(m[1].data["replyTo"], link(&m[0].id));
    assert_eq!(m[1].data["reactions"], json!([{"emoji": "👍", "count": 2, "mine": true}]));
}

#[tokio::test]
async fn nothing_is_written_when_nothing_changed() {
    let e = engine(vec![msg("$1", 10, "hi")], None).await;
    let before = (convo(&e).await, messages(&e).await);
    e.refresh(ROOM).await.unwrap();
    // And with nothing remembered, as after a restart.
    e.load().await.unwrap();
    e.refresh(ROOM).await.unwrap();
    assert_eq!((convo(&e).await, messages(&e).await), before);
}

#[tokio::test]
async fn a_new_room_with_no_word_of_reading_isnt_all_unread() {
    let e = engine(vec![msg("$1", 10, "hi"), msg("$2", 20, "ho")], None).await;
    assert_eq!(convo(&e).await.data["unread"], 0);
    e.net.page.borrow_mut().messages.push(msg("$3", 30, "new"));
    e.refresh(ROOM).await.unwrap();
    assert_eq!(convo(&e).await.data["unread"], 1);
}

#[tokio::test]
async fn edits_and_deletions_from_the_network_change_the_document() {
    let e = engine(vec![msg("$1", 10, "hi"), msg("$2", 20, "ho")], None).await;
    {
        let mut page = e.net.page.borrow_mut();
        page.messages[0].text = "hi!".into();
        page.messages[0].edited = Some(25);
        page.messages[1].text = String::new();
        page.messages[1].redacted = true;
    }
    e.refresh(ROOM).await.unwrap();
    let m = messages(&e).await;
    assert_eq!(m.len(), 2);
    assert_eq!((&m[0].data["text"], &m[0].data["edited"]), (&json!("hi!"), &json!(25)));
    assert_eq!((m[1].data.get("text"), &m[1].data["redacted"]), (None, &json!(true)));
    assert_eq!(convo(&e).await.data["lastMessage"]["text"], "Message deleted");
}

#[tokio::test]
async fn the_outbox_is_sent_once() {
    let e = engine(vec![msg("$1", 10, "hi")], None).await;
    let id = write(&e, "yo", 20, "t1").await;
    let first = messages(&e).await[0].id.clone();
    change(&e, &id, json!({"replyTo": link(&first)})).await;
    assert!(!e.send_outbox().await.unwrap());
    assert_eq!(e.net.taken(), ["send yo to Some(\"$1\") as t1"]);
    // The network's own word of it changes that document, and makes no other.
    let mut echo = my("$sent-t1", 21, "yo");
    echo.reply_to = Some("$1".into());
    echo.txn = Some("t1".into());
    e.net.page.borrow_mut().messages.push(echo);
    e.refresh(ROOM).await.unwrap();
    e.send_outbox().await.unwrap();
    assert!(e.net.taken().is_empty());
    let m = messages(&e).await;
    assert_eq!(m.len(), 2);
    assert_eq!((&m[1].id, &m[1].data["sent"], &m[1].data["remoteId"]), (&id, &json!(21), &json!("$sent-t1")));
    assert_eq!(m[1].data.get("outbox"), None);
}

#[tokio::test]
async fn a_send_cut_short_is_recognized() {
    let e = engine(vec![msg("$1", 10, "hi")], None).await;
    let id = write(&e, "yo", 20, "t1").await;
    // It went out, but the service stopped before it heard so.
    e.net.page.borrow_mut().messages.push(Msg { txn: Some("t1".into()), ..my("$2", 21, "yo") });
    e.refresh(ROOM).await.unwrap();
    e.send_outbox().await.unwrap();
    assert!(e.net.taken().is_empty(), "it isn't sent again");
    let m = messages(&e).await;
    assert_eq!((m.len(), &m[1].id, &m[1].data["remoteId"]), (2, &id, &json!("$2")));
}

#[tokio::test]
async fn a_refused_send_waits_for_the_user_and_an_offline_one_for_the_network() {
    let e = engine(vec![msg("$1", 10, "hi")], None).await;
    let id = write(&e, "yo", 20, "t1").await;
    *e.net.says.borrow_mut() = Some(Fail::Refused("No.".into()));
    assert!(!e.send_outbox().await.unwrap());
    assert_eq!(messages(&e).await[1].data["sendError"], "No.");
    e.net.taken();
    e.send_outbox().await.unwrap();
    assert!(e.net.taken().is_empty(), "it waits for Try again");

    change(&e, &id, json!({"sendError": null})).await;
    write(&e, "after", 30, "t2").await;
    *e.net.says.borrow_mut() = Some(Fail::Later("offline".into()));
    assert!(e.send_outbox().await.unwrap(), "it's to be tried again");
    assert_eq!(e.net.taken().len(), 1, "what's after it waits too");
    e.send_outbox().await.unwrap();
    assert_eq!(e.net.taken(), ["send yo to None as t1", "send after to None as t2"]);
}

#[tokio::test]
async fn other_services_messages_are_left_alone() {
    let e = engine(vec![msg("$1", 10, "hi")], None).await;
    let other = e.docs.create(
        CONVERSATION,
        patch(json!({
            "account": link(&e.account), "service": "dummy", "remoteId": "!other", "name": "Other",
        })),
    );
    let other = other.await.unwrap().id;
    let m = json!({"conversation": link(&other), "text": "x", "sent": 1, "outbox": true, "pending": true});
    let before = e.docs.create(MESSAGE, patch(m)).await.unwrap();
    e.send_outbox().await.unwrap();
    e.push().await.unwrap();
    assert!(e.net.taken().is_empty());
    let after = e.docs.query(query(json!({"type": MESSAGE, "where": {"$id": [before.id]}}))).await.unwrap();
    assert_eq!(after[0].data, before.data);
}

#[tokio::test]
async fn reactions_edits_and_deletions_go_to_the_network() {
    let mut first = msg("$1", 10, "hi");
    first.reactions = vec![Reaction { emoji: "🎉".into(), count: 1, mine: true }];
    let e = engine(vec![first, my("$2", 20, "ho"), my("$3", 30, "no")], None).await;
    let m = messages(&e).await;
    let on = json!([{"emoji": "🎉", "count": 0, "mine": false}, {"emoji": "👍", "count": 1, "mine": true}]);
    change(&e, &m[0].id, json!({"reactions": on, "pending": true})).await;
    change(&e, &m[1].id, json!({"text": "ho ho", "pending": true})).await;
    change(&e, &m[2].id, json!({"redacted": true, "pending": true})).await;
    // What the network still says of them meanwhile puts nothing back.
    e.refresh(ROOM).await.unwrap();
    assert!(!e.push().await.unwrap());
    let mut asked = e.net.taken();
    asked.sort();
    assert_eq!(asked, ["edit $2 ho ho", "react $1 🎉 false", "react $1 👍 true", "redact $3"]);
    e.refresh(ROOM).await.unwrap();
    let m = messages(&e).await;
    assert_eq!(m[0].data["reactions"], json!([{"emoji": "👍", "count": 1, "mine": true}]));
    assert_eq!(m[1].data["text"], "ho ho");
    assert_eq!(m[2].data.get("text"), None);
    assert!(m.iter().all(|m| !m.data.contains_key("pending") && !m.data.contains_key("syncError")));
}

#[tokio::test]
async fn a_refused_change_is_put_back() {
    let e = engine(vec![msg("$1", 10, "hi"), my("$2", 20, "ho")], None).await;
    let m = messages(&e).await;
    change(&e, &m[0].id, json!({"text": "mine now", "pending": true})).await;
    e.push().await.unwrap();
    assert!(e.net.taken().is_empty());
    change(&e, &m[1].id, json!({"redacted": true, "pending": true})).await;
    *e.net.says.borrow_mut() = Some(Fail::Refused("No.".into()));
    e.push().await.unwrap();
    let m = messages(&e).await;
    assert_eq!((&m[0].data["text"], &m[0].data["syncError"]), (&json!("hi"), &json!(NOT_YOURS)));
    assert_eq!((&m[1].data["text"], &m[1].data["syncError"]), (&json!("ho"), &json!("No.")));
    assert_eq!(m[1].data.get("redacted"), None);
}

#[tokio::test]
async fn reading_and_muting_go_to_the_network() {
    let e = engine(vec![msg("$1", 10, "hi"), msg("$2", 20, "ho"), msg("$3", 30, "hey")], Some("$1")).await;
    let c = convo(&e).await;
    assert_eq!(c.data["unread"], 2);
    change(&e, &c.id, json!({"readUpTo": 25, "muted": true, "pending": true})).await;
    *e.net.says.borrow_mut() = Some(Fail::Later("offline".into()));
    assert!(e.push().await.unwrap());
    assert_eq!(convo(&e).await.data["pending"], true);
    e.net.taken();
    assert!(!e.push().await.unwrap());
    assert_eq!(e.net.taken(), ["mute true", "read $2"]);
    let c = convo(&e).await.data;
    assert_eq!((c.get("pending"), &c["unread"], &c["muted"]), (None, &json!(1), &json!(true)));
}

#[tokio::test]
async fn a_room_thats_left_is_erased() {
    let e = engine(vec![msg("$1", 10, "hi")], None).await;
    *e.net.room.borrow_mut() = Known::Nothing;
    e.refresh(ROOM).await.unwrap();
    assert_eq!(messages(&e).await.len(), 1, "knowing nothing isn't knowing it's gone");
    *e.net.room.borrow_mut() = Known::Left;
    e.refresh(ROOM).await.unwrap();
    assert!(messages(&e).await.is_empty());
    assert!(e.convo_of(ROOM).is_none());
}

#[tokio::test]
async fn only_the_newest_messages_are_kept() {
    let all: Vec<Msg> = (0..KEEP as i64 + 100).map(|i| msg(&format!("${i}"), i, "x")).collect();
    let e = engine(all[..KEEP].to_vec(), None).await;
    e.net.page.borrow_mut().messages = all[KEEP - 10..].to_vec();
    e.refresh(ROOM).await.unwrap();
    let kept = messages(&e).await;
    assert_eq!((kept.len(), &kept[0].data["remoteId"]), (KEEP, &json!("$100")));
    // Older ones than those don't come back.
    e.net.page.borrow_mut().messages = all[90..].to_vec();
    e.refresh(ROOM).await.unwrap();
    assert_eq!(messages(&e).await.len(), KEEP);
}

#[tokio::test]
async fn who_came_and_went_is_the_last_message_only_when_nothing_was_said() {
    let joined = |id: &str, sent| Msg { kind: "system", ..msg(id, sent, "Ada joined") };
    let e = engine(vec![msg("$1", 10, "hi"), joined("$2", 20)], None).await;
    assert_eq!(convo(&e).await.data["lastMessage"]["text"], "hi");
    let e = engine(vec![joined("$1", 10)], None).await;
    assert_eq!(convo(&e).await.data["lastMessage"]["text"], "Ada joined");
}
