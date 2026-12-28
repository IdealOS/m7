//! One account's documents, kept to what the network says, and what apps change in them
//! told to the network.
//!
//! Everything goes by whole states, never by events: [`Engine::refresh`] asks how a room
//! stands now and writes what differs, so a notice that's lost or comes twice does no
//! harm. A fingerprint of each message as last written spares asking the database about
//! those that haven't changed.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

use protocol::chat::{MAX_ATTACHMENTS, MAX_MEMBERS, MAX_REACTIONS, MAX_TEXT_BYTES, SNIPPET_CHARS};
use protocol::db::Doc;
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;

use crate::docs::{Docs, Result, changes, link, link_of, patch, query};
use crate::html;
use crate::net::{Fail, Known, Msg, Net, Person, Room};

pub const ACCOUNT: &str = "ChatAccount";
pub const CONVERSATION: &str = "Conversation";
pub const MESSAGE: &str = "Message";
/// `ChatAccount.service` for this service.
pub const KIND: &str = "matrix";

/// The most messages kept of a conversation.
pub const KEEP: usize = 500;
/// How many are fetched of a conversation that's new here.
pub const FIRST: usize = 50;
/// The most messages read from the database at once: with the longest texts they fit a
/// bus message.
const AT_ONCE: usize = 40;

/// What changing someone else's message says.
pub const NOT_YOURS: &str = "Only your own messages can be changed.";
/// What changing a message the network has no more says.
pub const GONE: &str = "The message couldn't be found.";
const EMPTY: &str = "There's nothing in it to send.";

/// A message that has a document.
#[derive(Debug, Clone)]
struct Kept {
    doc: String,
    sent: i64,
    /// Of the message as last written; none if that isn't known.
    print: Option<u64>,
}

struct Convo {
    room: String,
    /// By the messages' ids on the network.
    kept: HashMap<String, Kept>,
}

impl Convo {
    fn newest(&self) -> Option<&str> {
        self.kept.iter().max_by_key(|(_, k)| k.sent).map(|(id, _)| id.as_str())
    }
}

pub struct Engine<D, N> {
    docs: D,
    net: N,
    /// The `ChatAccount` document.
    account: String,
    me: Person,
    /// `html-worker`; without it messages keep only their text.
    worker: Option<PathBuf>,
    /// By their documents.
    convos: RefCell<HashMap<String, Convo>>,
    /// Held while documents or the network change, so one thing happens at a time: what
    /// was sent has its id before the network's word of it is read.
    busy: Mutex<()>,
}

impl<D: Docs, N: Net> Engine<D, N> {
    pub fn new(docs: D, net: N, account: String, me: Person, worker: Option<PathBuf>) -> Engine<D, N> {
        Engine { docs, net, account, me, worker, convos: RefCell::default(), busy: Mutex::new(()) }
    }

    pub fn net(&self) -> &N {
        &self.net
    }

    /// The room of the conversation with this document, if it's this account's.
    pub fn room_of(&self, convo: &str) -> Option<String> {
        self.convos.borrow().get(convo).map(|c| c.room.clone())
    }

    /// The document of room `room`'s conversation.
    pub fn convo_of(&self, room: &str) -> Option<String> {
        self.convos.borrow().iter().find(|(_, c)| c.room == room).map(|(id, _)| id.clone())
    }

    /// Learn which conversations and messages there are documents for.
    pub async fn load(&self) -> Result<()> {
        let _busy = self.busy.lock().await;
        let found = self
            .docs
            .query(query(json!({
                "type": CONVERSATION,
                "where": {"account": link(&self.account)},
                "limit": 10_000,
                "fields": ["remoteId"],
            })))
            .await?;
        let mut convos = HashMap::new();
        for c in found {
            let Some(room) = text_of(&c, "remoteId") else { continue };
            let messages = self
                .docs
                .query(query(json!({
                    "type": MESSAGE,
                    "where": {"conversation": link(&c.id), "outbox": {"$ne": true}},
                    "limit": 10_000,
                    "fields": ["remoteId", "sent"],
                })))
                .await?;
            let kept = messages
                .into_iter()
                .filter_map(|m| {
                    let id = text_of(&m, "remoteId")?.to_owned();
                    Some((id, Kept { sent: int_of(&m, "sent"), doc: m.id, print: None }))
                })
                .collect();
            convos.insert(c.id.clone(), Convo { room: room.to_owned(), kept });
        }
        *self.convos.borrow_mut() = convos;
        Ok(())
    }

    /// Bring room `room`'s documents to what the network says now.
    pub async fn refresh(&self, room: &str) -> Result<()> {
        let _busy = self.busy.lock().await;
        let known = match self.net.room(room).await {
            Ok(Known::In(known)) => known,
            Ok(Known::Left) => return self.forget(room).await,
            Ok(Known::Nothing) => return Ok(()),
            Err(Fail::Refused(e) | Fail::Later(e)) => return Err(e),
        };
        let had = self.convo_of(room);
        let (newest, few) = match had.as_ref().and_then(|id| self.convos.borrow().get(id).map(summary_of)) {
            Some((newest, count)) => (newest, count < FIRST),
            None => (None, true),
        };
        let page = self
            .net
            .page(room, if few { FIRST } else { 0 }, newest.as_deref())
            .await
            .map_err(|(Fail::Refused(e) | Fail::Later(e))| e)?;
        let convo = self.set_conversation(had, room, &known).await?;
        self.set_messages(&convo, &page.messages).await?;
        self.prune(&convo).await?;

        // The network keeps how far was read by a message, and the documents by a time.
        let mut read = page.read.map(|(id, at)| {
            self.convos.borrow().get(&convo).and_then(|c| c.kept.get(&id)).map_or(at, |k| k.sent)
        });
        if few && newest.is_none() && read.is_none() {
            // New here, with no word of what was read: don't call it all unread.
            read = page.messages.last().map(|m| m.sent);
        }
        self.summarize(&convo, read).await
    }

    /// Room `room` isn't the user's any more: erase what's kept of it.
    async fn forget(&self, room: &str) -> Result<()> {
        let Some(convo) = self.convo_of(room) else { return Ok(()) };
        let messages = self
            .docs
            .query(query(json!({
                "type": MESSAGE,
                "where": {"conversation": link(&convo)},
                "limit": 10_000,
                "fields": ["sent"],
            })))
            .await?;
        let mut ids: Vec<String> = messages.into_iter().map(|m| m.id).collect();
        ids.push(convo.clone());
        self.docs.erase(ids).await?;
        self.convos.borrow_mut().remove(&convo);
        Ok(())
    }

    async fn set_conversation(&self, had: Option<String>, room: &str, r: &Room) -> Result<String> {
        let members: Vec<Value> = r.members.iter().take(MAX_MEMBERS).map(person).collect();
        let mut want = patch(json!({
            "account": link(&self.account),
            "service": KIND,
            "remoteId": room,
            "name": cut(&r.name, 256),
            "kind": r.kind,
            "network": "matrix",
            "space": r.space.as_ref().map(|(id, name)| json!({"id": id, "name": cut(name, 256)})),
            "members": members,
            "memberCount": r.member_count,
            "encrypted": r.encrypted,
            "readOnly": r.read_only.then_some(true),
        }));
        if let Some(id) = had
            && let Some(d) = self.doc(CONVERSATION, &id).await?
        {
            // An app's change to it goes to the network first.
            if !is(&d, "pending") {
                want.insert("muted".into(), r.muted.into());
            }
            self.set(&d, want).await?;
            return Ok(id);
        }
        want.insert("muted".into(), r.muted.into());
        want.retain(|_, v| !v.is_null());
        let id = self.docs.create(CONVERSATION, want).await?.id;
        self.convos.borrow_mut().insert(id.clone(), Convo { room: room.into(), kept: HashMap::new() });
        Ok(id)
    }

    async fn set_messages(&self, convo: &str, messages: &[Msg]) -> Result<()> {
        let messages = &messages[messages.len().saturating_sub(KEEP)..];
        // Older ones than a full conversation keeps were let go of.
        let oldest = {
            let convos = self.convos.borrow();
            let kept = &convos[convo].kept;
            if kept.len() >= KEEP { kept.values().map(|k| k.sent).min() } else { None }
        };
        let changed: Vec<(&Msg, u64)> = messages
            .iter()
            .map(|m| (m, print_of(m)))
            .filter(|(m, print)| match self.kept(convo, &m.id) {
                Some(k) => k.print != Some(*print),
                None => oldest.is_none_or(|o| m.sent >= o),
            })
            .collect();
        for some in changed.chunks(AT_ONCE) {
            let ids: Vec<String> =
                some.iter().filter_map(|(m, _)| self.kept(convo, &m.id)).map(|k| k.doc).collect();
            let mut docs: HashMap<String, Doc> = if ids.is_empty() {
                HashMap::new()
            } else {
                // Without `formatted`, which only its own HTML changes.
                let fields = [
                    "remoteId",
                    "kind",
                    "sender",
                    "text",
                    "truncated",
                    "sent",
                    "replyTo",
                    "thread",
                    "reactions",
                    "attachments",
                    "mentionsMe",
                    "edited",
                    "redacted",
                    "pending",
                ];
                self.docs
                    .query(query(json!({
                        "type": MESSAGE, "where": {"$id": ids}, "limit": AT_ONCE, "fields": fields,
                    })))
                    .await?
                    .into_iter()
                    .map(|d| (d.id.clone(), d))
                    .collect()
            };
            for (m, print) in some {
                let doc = match self.kept(convo, &m.id) {
                    Some(k) => docs.remove(&k.doc),
                    None => self.sent_as(convo, m).await?,
                };
                self.set_message(convo, m, *print, doc).await?;
            }
        }
        Ok(())
    }

    /// The outbox message that `m` is, if this device sent it and stopped before it had
    /// its id.
    async fn sent_as(&self, convo: &str, m: &Msg) -> Result<Option<Doc>> {
        let Some(txn) = m.txn.as_ref().filter(|_| m.mine) else { return Ok(None) };
        let q = json!({
            "type": MESSAGE, "where": {"outbox": true, "conversation": link(convo), "txnId": txn}, "limit": 1,
        });
        Ok(self.docs.query(query(q)).await?.pop())
    }

    async fn set_message(&self, convo: &str, m: &Msg, print: u64, doc: Option<Doc>) -> Result<()> {
        if doc.as_ref().is_some_and(|d| is(d, "pending")) {
            // An app changed it: that goes to the network first, and it's looked at again.
            return Ok(());
        }
        let mut want = self.fields(convo, m);
        let same_text = doc.as_ref().is_some_and(|d| {
            d.data.get("text") == want.get("text") && int_of(d, "edited") == m.edited.unwrap_or(0)
        });
        if !same_text {
            let tree = match &m.html {
                Some(h) if !m.redacted => html::to_tree(self.worker.clone(), h.clone()).await,
                _ => None,
            };
            want.insert("formatted".into(), tree.unwrap_or(Value::Null));
        }
        let id = match doc {
            Some(d) => {
                if is(&d, "outbox") {
                    want.extend(patch(json!({"outbox": null, "sendError": null})));
                }
                self.set(&d, want).await?;
                d.id
            }
            None => {
                want.retain(|_, v| !v.is_null());
                self.docs.create(MESSAGE, want).await?.id
            }
        };
        self.keep(convo, &m.id, Kept { doc: id, sent: m.sent, print: Some(print) });
        Ok(())
    }

    /// Message `m` as its document says it, but for `formatted`.
    fn fields(&self, convo: &str, m: &Msg) -> Map<String, Value> {
        let (text, truncated) = bounded(&m.text);
        let mut sender = person(&m.sender);
        if m.mine {
            sender["me"] = true.into();
        }
        let to = |id: &Option<String>| {
            id.as_ref().and_then(|id| self.kept(convo, id)).map_or(Value::Null, |k| link(&k.doc))
        };
        let some = |list: Vec<Value>| if list.is_empty() { Value::Null } else { list.into() };
        let reactions = m
            .reactions
            .iter()
            .filter(|r| r.count > 0 && !r.emoji.is_empty() && r.emoji.chars().count() <= 64)
            .take(MAX_REACTIONS)
            .map(|r| json!({"emoji": r.emoji, "count": r.count, "mine": r.mine}))
            .collect();
        let attachments = m
            .attachments
            .iter()
            .take(MAX_ATTACHMENTS)
            .map(|a| {
                let mut v = patch(json!({
                    "name": cut(&a.name, 256), "type": a.mime.as_ref().map(|t| cut(t, 128)),
                    "size": a.size, "width": a.width, "height": a.height,
                }));
                v.retain(|_, v| !v.is_null());
                v.into()
            })
            .collect();
        patch(json!({
            "conversation": link(convo),
            "remoteId": m.id,
            "kind": (m.kind != "text").then_some(m.kind),
            "sender": sender,
            "text": if m.redacted { Value::Null } else { text.into() },
            "truncated": (truncated && !m.redacted).then_some(true),
            "sent": m.sent,
            "replyTo": to(&m.reply_to),
            "thread": to(&m.thread),
            "reactions": some(reactions),
            "attachments": some(attachments),
            "mentionsMe": m.mentions_me.then_some(true),
            "edited": m.edited,
            "redacted": m.redacted.then_some(true),
        }))
    }

    /// Let go of the oldest messages past [`KEEP`].
    async fn prune(&self, convo: &str) -> Result<()> {
        let mut old: Vec<(i64, String, String)> = {
            let convos = self.convos.borrow();
            let kept = &convos[convo].kept;
            // A few at a time, not one for each that comes.
            if kept.len() <= KEEP + KEEP / 10 {
                return Ok(());
            }
            kept.iter().map(|(id, k)| (k.sent, id.clone(), k.doc.clone())).collect()
        };
        old.sort_unstable();
        old.truncate(old.len() - KEEP);
        self.docs.erase(old.iter().map(|(_, _, doc)| doc.clone()).collect()).await?;
        if let Some(c) = self.convos.borrow_mut().get_mut(convo) {
            for (_, id, _) in &old {
                c.kept.remove(id);
            }
        }
        Ok(())
    }

    /// Bring conversation `id`'s summary for lists up to date, with what's read moved on
    /// to `read` (never back).
    async fn summarize(&self, id: &str, read: Option<i64>) -> Result<()> {
        let Some(c) = self.doc(CONVERSATION, id).await? else { return Ok(()) };
        let newest = async |filter: Value| -> Result<Option<Doc>> {
            let q = query(json!({
                "type": MESSAGE,
                "where": filter,
                "orderBy": [["sent", "desc"]],
                "limit": 1,
                "fields": ["text", "sender", "sent", "redacted", "attachments"],
            }));
            Ok(self.docs.query(q).await?.pop())
        };
        // Something said, before who came and went.
        let said = json!({"conversation": link(id), "outbox": {"$ne": true}, "kind": {"$ne": "system"}});
        let newest = match newest(said).await? {
            Some(m) => Some(m),
            None => newest(json!({"conversation": link(id), "outbox": {"$ne": true}})).await?,
        };
        let last = newest.map_or(Value::Null, |m| {
            let text = if is(&m, "redacted") {
                "Message deleted".to_owned()
            } else {
                snippet(text_of(&m, "text").unwrap_or(""))
            };
            let mut last = json!({"text": text, "sent": m.data.get("sent")});
            if let Some(name) = m.data.get("sender").and_then(|s| s.get("name")) {
                last["sender"] = name.clone();
            }
            last
        });
        let read = read.unwrap_or(0).max(int_of(&c, "readUpTo"));
        let unread = self
            .docs
            .query(query(json!({
                "type": MESSAGE,
                "where": {
                    "conversation": link(id),
                    "sent": {"$gt": read},
                    "sender.me": {"$ne": true},
                    "redacted": {"$ne": true},
                    "kind": {"$ne": "system"},
                },
                "limit": 10_000,
                "fields": ["mentionsMe"],
            })))
            .await?;
        let mentions = unread.iter().filter(|m| is(m, "mentionsMe")).count();
        let mut want = patch(json!({"lastMessage": last, "unread": unread.len(), "mentions": mentions}));
        if read > 0 {
            want.insert("readUpTo".into(), read.into());
        }
        self.set(&c, want).await
    }

    /// Send what apps put in the outbox. True if some must wait for the network.
    pub async fn send_outbox(&self) -> Result<bool> {
        let _busy = self.busy.lock().await;
        let waiting = self
            .docs
            .query(query(json!({
                "type": MESSAGE,
                "where": {"outbox": true},
                "limit": 1000,
                "fields": ["conversation", "sendError", "sent"],
            })))
            .await?;
        let mut mine: Vec<(i64, String, String)> = waiting
            .into_iter()
            .filter(|d| d.data.get("sendError").is_none_or(Value::is_null))
            .filter_map(|d| {
                let convo = link_of(d.data.get("conversation"))?.to_owned();
                self.room_of(&convo).is_some().then(|| (int_of(&d, "sent"), d.id, convo))
            })
            .collect();
        // In the order they were written; one that waits holds up those after it.
        mine.sort_unstable();
        let mut held: HashSet<String> = HashSet::new();
        let mut touched: HashMap<String, i64> = HashMap::new();
        for (sent, id, convo) in mine {
            if held.contains(&convo) {
                continue;
            }
            let Some(d) = self.doc(MESSAGE, &id).await? else { continue };
            let text = text_of(&d, "text").unwrap_or("");
            if text.trim().is_empty() {
                self.docs.update(&id, patch(json!({"sendError": EMPTY}))).await?;
                continue;
            }
            let room = self.room_of(&convo).expect("checked above");
            let reply_to = link_of(d.data.get("replyTo")).and_then(|doc| self.id_of(&convo, doc));
            let txn = text_of(&d, "txnId").unwrap_or(&id);
            match self.net.send(&room, text, reply_to.as_deref(), txn).await {
                Ok(remote) => {
                    let mut sender = person(&self.me);
                    sender["me"] = true.into();
                    let p = json!({
                        "outbox": null, "sendError": null, "remoteId": remote, "sender": sender,
                    });
                    self.set(&d, patch(p)).await?;
                    self.keep(&convo, &remote, Kept { doc: id, sent, print: None });
                    touched.insert(convo, sent);
                }
                Err(Fail::Refused(why)) => {
                    self.docs.update(&id, patch(json!({"sendError": cut(&why, 1024)}))).await?;
                }
                Err(Fail::Later(why)) => {
                    log::info!("chatd-matrix: a message waits to be sent: {why}");
                    held.insert(convo);
                }
            }
        }
        for (convo, sent) in touched {
            // Sending reads the conversation.
            self.summarize(&convo, Some(sent)).await?;
        }
        Ok(!held.is_empty())
    }

    /// Tell the network what apps changed in messages and conversations, and put back
    /// what it refuses. True if some must wait for it.
    pub async fn push(&self) -> Result<bool> {
        let _busy = self.busy.lock().await;
        let mut later = false;
        for (doc_type, fields) in [(MESSAGE, json!(["conversation"])), (CONVERSATION, json!(["remoteId"]))] {
            let pending = self
                .docs
                .query(query(json!({
                    "type": doc_type, "where": {"pending": true}, "limit": 1000, "fields": fields,
                })))
                .await?;
            for d in pending {
                let convo = if doc_type == MESSAGE {
                    link_of(d.data.get("conversation")).map(str::to_owned)
                } else {
                    Some(d.id.clone())
                };
                // Another service's, or another account's: not ours to touch.
                let Some(convo) = convo else { continue };
                let Some(room) = self.room_of(&convo) else { continue };
                let Some(whole) = self.doc(doc_type, &d.id).await? else { continue };
                let done = if doc_type == MESSAGE {
                    self.push_message(&room, &convo, &whole).await?
                } else {
                    self.push_conversation(&room, &convo, &whole).await?
                };
                match done {
                    Ok(()) => self.summarize(&convo, None).await?,
                    Err(why) => {
                        log::info!("chatd-matrix: a change waits: {why}");
                        later = true;
                    }
                }
            }
        }
        Ok(later)
    }

    /// The inner error is why it must wait.
    async fn push_message(
        &self,
        room: &str,
        convo: &str,
        d: &Doc,
    ) -> Result<std::result::Result<(), String>> {
        let Some(id) = text_of(d, "remoteId") else {
            self.settle(d, Some(GONE), Map::new()).await?;
            return Ok(Ok(()));
        };
        let page = match self.net.page(room, 0, Some(id)).await {
            Ok(page) => page,
            Err(Fail::Refused(e) | Fail::Later(e)) => return Ok(Err(e)),
        };
        let Some(net) = page.messages.iter().find(|m| m.id == id) else {
            self.settle(d, Some(GONE), Map::new()).await?;
            return Ok(Ok(()));
        };
        let mut refused = None;
        let text = text_of(d, "text").unwrap_or("");
        let mut asked = Vec::new();
        if is(d, "redacted") {
            if !net.redacted {
                asked.push(self.net.redact(room, id).await);
            }
        } else if net.redacted {
            refused = Some("A deleted message can't be changed.".to_owned());
        } else {
            if text != bounded(&net.text).0 {
                if !net.mine {
                    refused = Some(NOT_YOURS.to_owned());
                } else if text.trim().is_empty() {
                    refused = Some(EMPTY.to_owned());
                } else {
                    asked.push(self.net.edit(room, id, text).await);
                }
            }
            let mine_now: HashSet<&str> =
                net.reactions.iter().filter(|r| r.mine).map(|r| r.emoji.as_str()).collect();
            let wanted = reactions_of(d);
            for emoji in wanted.difference(&mine_now) {
                asked.push(self.net.react(room, id, emoji, true).await);
            }
            for emoji in mine_now.difference(&wanted) {
                asked.push(self.net.react(room, id, emoji, false).await);
            }
        }
        for a in asked {
            match a {
                Ok(()) => {}
                Err(Fail::Refused(why)) => refused = Some(why),
                Err(Fail::Later(why)) => return Ok(Err(why)),
            }
        }
        let fields = if refused.is_some() {
            // Back to what the network says; its next word of it brings the rest.
            let mut fields = self.fields(convo, net);
            fields.insert("formatted".into(), d.data.get("formatted").cloned().unwrap_or(Value::Null));
            fields
        } else if is(d, "redacted") {
            patch(json!({
                "text": null, "formatted": null, "attachments": null, "reactions": null,
                "truncated": null, "edited": null,
            }))
        } else {
            let mut fields = patch(json!({"reactions": summed(d.data.get("reactions"))}));
            if text != bounded(&net.text).0 {
                // What was formatted isn't what it says now.
                fields.insert("formatted".into(), Value::Null);
            }
            fields
        };
        self.settle(d, refused.as_deref(), fields).await?;
        if let Some(k) = self.kept(convo, id) {
            // As the network had it: only another word of it is news.
            self.keep(convo, id, Kept { print: Some(print_of(net)), ..k });
        }
        Ok(Ok(()))
    }

    async fn push_conversation(
        &self,
        room: &str,
        convo: &str,
        d: &Doc,
    ) -> Result<std::result::Result<(), String>> {
        let known = match self.net.room(room).await {
            Ok(Known::In(known)) => known,
            Ok(_) => return Ok(Ok(())),
            Err(Fail::Refused(e) | Fail::Later(e)) => return Ok(Err(e)),
        };
        let mut refused = None;
        let mut fields = Map::new();
        if is(d, "muted") != known.muted {
            match self.net.mute(room, is(d, "muted")).await {
                Ok(()) => {}
                Err(Fail::Later(why)) => return Ok(Err(why)),
                Err(Fail::Refused(why)) => {
                    fields.insert("muted".into(), known.muted.into());
                    refused = Some(why);
                }
            }
        }
        let read = int_of(d, "readUpTo");
        let last = self.convos.borrow().get(convo).and_then(|c| {
            c.kept
                .iter()
                .filter(|(_, k)| k.sent <= read)
                .max_by_key(|(_, k)| k.sent)
                .map(|(id, _)| id.clone())
        });
        if let Some(id) = last {
            match self.net.read(room, &id).await {
                Ok(()) => {}
                Err(Fail::Later(why)) => return Ok(Err(why)),
                // It's read here all the same.
                Err(Fail::Refused(why)) => log::info!("chatd-matrix: a read receipt was refused: {why}"),
            }
        }
        self.settle(d, refused.as_deref(), fields).await?;
        Ok(Ok(()))
    }

    /// The network has been told of an app's change to `d`, or refused it.
    async fn settle(&self, d: &Doc, refused: Option<&str>, mut fields: Map<String, Value>) -> Result<()> {
        fields.insert("pending".into(), Value::Null);
        fields.insert("syncError".into(), refused.map_or(Value::Null, |why| cut(why, 1024).into()));
        self.set(d, fields).await
    }

    fn kept(&self, convo: &str, id: &str) -> Option<Kept> {
        self.convos.borrow().get(convo)?.kept.get(id).cloned()
    }

    fn keep(&self, convo: &str, id: &str, k: Kept) {
        if let Some(c) = self.convos.borrow_mut().get_mut(convo) {
            c.kept.insert(id.into(), k);
        }
    }

    /// The network's id of the message with document `doc`.
    fn id_of(&self, convo: &str, doc: &str) -> Option<String> {
        self.convos.borrow().get(convo)?.kept.iter().find(|(_, k)| k.doc == doc).map(|(id, _)| id.clone())
    }

    async fn doc(&self, doc_type: &str, id: &str) -> Result<Option<Doc>> {
        Ok(self.docs.query(query(json!({"type": doc_type, "where": {"$id": [id]}, "limit": 1}))).await?.pop())
    }

    /// Make `d` say `want`. Nothing is written if it does.
    async fn set(&self, d: &Doc, want: Map<String, Value>) -> Result<()> {
        let p = changes(&d.data, want);
        if !p.is_empty() {
            self.docs.update(&d.id, p).await?;
        }
        Ok(())
    }
}

fn summary_of(c: &Convo) -> (Option<String>, usize) {
    (c.newest().map(str::to_owned), c.kept.len())
}

fn text_of<'a>(d: &'a Doc, field: &str) -> Option<&'a str> {
    d.data.get(field)?.as_str()
}

fn int_of(d: &Doc, field: &str) -> i64 {
    d.data.get(field).and_then(Value::as_i64).unwrap_or(0)
}

fn is(d: &Doc, field: &str) -> bool {
    d.data.get(field) == Some(&Value::Bool(true))
}

fn person(p: &Person) -> Value {
    json!({"id": cut(&p.id, 256), "name": cut(&p.name, 256)})
}

fn print_of(m: &Msg) -> u64 {
    let mut h = DefaultHasher::new();
    m.hash(&mut h);
    h.finish()
}

/// The emoji the user has on `d`, as an app left them.
fn reactions_of(d: &Doc) -> HashSet<&str> {
    let list = d.data.get("reactions").and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter(|r| r.get("mine") == Some(&Value::Bool(true)))
        .filter_map(|r| r.get("emoji")?.as_str())
        .collect()
}

/// Reactions as an app left them, made sound: a count of at least 1 if the user reacted,
/// and none at 0.
fn summed(list: Option<&Value>) -> Value {
    let list: Vec<Value> = list
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let mine = r.get("mine") == Some(&Value::Bool(true));
            let count = r.get("count").and_then(Value::as_i64).unwrap_or(0).max(mine.into());
            (count > 0).then(|| json!({"emoji": r.get("emoji"), "count": count, "mine": mine}))
        })
        .collect();
    if list.is_empty() { Value::Null } else { list.into() }
}

/// `text`, at most `chars` characters of it.
pub fn cut(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

/// `text`, cut to [`MAX_TEXT_BYTES`] at a character, and whether it was cut.
fn bounded(text: &str) -> (String, bool) {
    let end = text.floor_char_boundary(MAX_TEXT_BYTES);
    (text[..end].to_owned(), end < text.len())
}

/// The start of `text` for a list: one line, at most [`SNIPPET_CHARS`].
fn snippet(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= SNIPPET_CHARS {
        return line;
    }
    format!("{}…", cut(&line, SNIPPET_CHARS - 1).trim_end())
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
