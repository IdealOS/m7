//! The dummy network and the documents that mirror it.
//!
//! The "network" is this process: it seeds the made-up world into documents
//! once, sends what apps put in the outbox (refusing some, so the app's
//! Try again is exercised), applies the changes apps mark `pending`, and has
//! friends answer. Everything is written only when it changes.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use protocol::chat::{MAX_FORMATTED_BYTES, MAX_MEMBERS, MAX_REACTIONS, MAX_TEXT_BYTES, SNIPPET_CHARS};
use protocol::db::Doc;
use serde_json::{Map, Value, json};

use crate::docs::{Docs, Result, changes, link, link_of, patch, query};
use crate::world::{self, ME, ME_NAME, Person, Room};

pub const ACCOUNT: &str = "ChatAccount";
pub const CONVERSATION: &str = "Conversation";
pub const MESSAGE: &str = "Message";
/// `ChatAccount.service` for this service.
pub const KIND: &str = "dummy";

/// What a send that the network refuses says.
pub const REFUSED: &str = "The network didn't take it. Try again.";
/// What refusing a change to someone else's message says.
pub const NOT_YOURS: &str = "Only your own messages can be changed.";

/// A small, seedable random number generator (xorshift64*): the dummy's
/// choices only need to look random, and tests want them the same each run.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A number below `n` (which isn't 0).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    /// True one time in `n`.
    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

/// A conversation the service keeps, by its document id.
#[derive(Debug, Clone)]
pub struct Convo {
    pub remote_id: String,
    pub kind: String,
    pub members: Vec<&'static Person>,
}

/// The network's copy of a message, to put back a change it refuses.
#[derive(Debug, Clone, PartialEq)]
struct NetCopy {
    text: Option<Value>,
    redacted: bool,
    mine: bool,
}

/// A message the user sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub conversation: String,
    pub message: String,
    pub text: String,
}

pub struct Engine<D> {
    docs: D,
    clock: Rc<dyn Fn() -> i64>,
    rng: RefCell<Rng>,
    /// Refuse every this many sends (0: none), besides any that ask to fail.
    refuse_every: u32,
    sends: Cell<u32>,
    account: RefCell<Option<String>>,
    convos: RefCell<HashMap<String, Convo>>,
    net: RefCell<HashMap<String, NetCopy>>,
    /// Sends already made, by `txnId`, so one cut short isn't sent twice.
    txns: RefCell<HashSet<String>>,
    /// Contacts by name, where a name has exactly one.
    contacts: RefCell<HashMap<String, String>>,
}

impl<D: Docs> Engine<D> {
    pub fn new(docs: D, clock: Rc<dyn Fn() -> i64>, seed: u64, refuse_every: u32) -> Engine<D> {
        Engine {
            docs,
            clock,
            rng: RefCell::new(Rng::new(seed)),
            refuse_every,
            sends: Cell::new(0),
            account: RefCell::new(None),
            convos: RefCell::new(HashMap::new()),
            net: RefCell::new(HashMap::new()),
            txns: RefCell::new(HashSet::new()),
            contacts: RefCell::new(HashMap::new()),
        }
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    pub fn docs(&self) -> &D {
        &self.docs
    }

    /// The `ChatAccount` document's id, once [`Engine::start`] has run.
    pub fn account(&self) -> Option<String> {
        self.account.borrow().clone()
    }

    /// The conversation with this document id, if the service keeps it.
    pub fn convo(&self, id: &str) -> Option<Convo> {
        self.convos.borrow().get(id).cloned()
    }

    /// The conversations' document ids.
    pub fn convo_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.convos.borrow().keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Make the account and every conversation the world has and the documents
    /// lack (with what was said in it), and learn the ones there are. Run
    /// again, it adds only what's missing.
    pub async fn start(&self) -> Result<String> {
        let account = self.ensure_account().await?;
        self.learn_contacts().await?;
        let have = self
            .docs
            .query(query(json!({
                "type": CONVERSATION,
                "where": {"account": {"$link": account}},
                "limit": 1000,
                "fields": ["remoteId", "kind", "members"],
            })))
            .await?;
        let by_remote: HashMap<String, Doc> = have
            .into_iter()
            .filter_map(|d| Some((d.data.get("remoteId")?.as_str()?.to_owned(), d)))
            .collect();
        for room in world::ROOMS {
            let id = match by_remote.get(room.remote_id) {
                Some(d) => d.id.clone(),
                None => self.seed(&account, room).await?,
            };
            let members = room.members.iter().filter_map(|m| world::person(m)).collect();
            self.convos
                .borrow_mut()
                .insert(id, Convo { remote_id: room.remote_id.into(), kind: room.kind.into(), members });
        }
        self.learn_messages().await?;
        Ok(account)
    }

    async fn ensure_account(&self) -> Result<String> {
        let found =
            self.docs.query(query(json!({"type": ACCOUNT, "where": {"service": KIND}, "limit": 1}))).await?;
        let bridges: Vec<Value> = world::BRIDGES
            .iter()
            .map(|(network, status, error)| {
                let mut b = json!({"network": network, "status": status});
                if let Some(e) = error {
                    b["error"] = json!(e);
                }
                b
            })
            .collect();
        let want = patch(json!({
            "service": KIND,
            "user": ME,
            "name": ME_NAME,
            "server": world::SERVER,
            "bridges": bridges,
        }));
        let id = match found.into_iter().next() {
            Some(d) => {
                let p = changes(&d.data, want);
                if !p.is_empty() {
                    self.docs.update(&d.id, p).await?;
                }
                d.id
            }
            None => self.docs.create(ACCOUNT, want).await?.id,
        };
        *self.account.borrow_mut() = Some(id.clone());
        Ok(id)
    }

    /// Contacts whose names match the world's people (one each), to link to.
    async fn learn_contacts(&self) -> Result<()> {
        let names: Vec<&str> = world::PEOPLE.iter().map(|p| p.name).collect();
        let found = self
            .docs
            .query(query(json!({"type": "Contact", "where": {"name": {"$in": names}}, "limit": 100, "fields": ["name"]})))
            .await?;
        let mut count: HashMap<String, (usize, String)> = HashMap::new();
        for d in found {
            if let Some(n) = d.data.get("name").and_then(Value::as_str) {
                let e = count.entry(n.to_owned()).or_insert((0, d.id.clone()));
                e.0 += 1;
            }
        }
        *self.contacts.borrow_mut() =
            count.into_iter().filter(|(_, (n, _))| *n == 1).map(|(name, (_, id))| (name, id)).collect();
        Ok(())
    }

    /// The network's copy of each message: what the documents say now, for a
    /// message the service didn't just write.
    async fn learn_messages(&self) -> Result<()> {
        for id in self.convo_ids() {
            let docs = self
                .docs
                .query(query(json!({
                    "type": MESSAGE,
                    "where": {"conversation": {"$link": id}, "outbox": {"$ne": true}},
                    "limit": 10_000,
                    "fields": ["text", "redacted", "sender", "txnId"],
                })))
                .await?;
            let mut net = self.net.borrow_mut();
            for d in docs {
                if let Some(t) = d.data.get("txnId").and_then(Value::as_str) {
                    self.txns.borrow_mut().insert(t.to_owned());
                }
                net.entry(d.id.clone()).or_insert_with(|| copy_of(&d.data));
            }
        }
        Ok(())
    }

    fn sender(&self, from: &str) -> Value {
        if from == ME {
            return json!({"id": ME, "name": ME_NAME, "me": true});
        }
        let p = world::person(from).expect("someone in the world");
        let mut s = json!({"id": p.id, "name": p.name});
        if let Some(c) = self.contacts.borrow().get(p.name) {
            s["contact"] = link(c);
        }
        s
    }

    fn members(&self, room: &Room) -> Value {
        let list: Vec<Value> = room
            .members
            .iter()
            .take(MAX_MEMBERS)
            .map(|m| {
                let mut s = self.sender(m);
                s.as_object_mut().expect("an object").remove("me");
                s
            })
            .collect();
        Value::Array(list)
    }

    /// Make `room`'s conversation and what was said in it; its id.
    async fn seed(&self, account: &str, room: &Room) -> Result<String> {
        let now = self.now();
        let mut data = patch(json!({
            "account": link(account),
            "service": KIND,
            "remoteId": room.remote_id,
            "name": room.name,
            "kind": room.kind,
            "network": room.network,
            "members": self.members(room),
            "memberCount": room.members.len() + 1,
            "encrypted": room.encrypted,
            "muted": room.muted,
            "readUpTo": now - room.read_minutes_ago * 60_000,
        }));
        if let Some((id, name)) = room.space {
            data.insert("space".into(), json!({"id": id, "name": name}));
        }
        let convo = self.docs.create(CONVERSATION, data).await?.id;
        let mut made: Vec<String> = Vec::new();
        for (i, s) in room.history.iter().enumerate() {
            let mut m = patch(json!({
                "conversation": link(&convo),
                "remoteId": format!("${}-{i}", room.remote_id.trim_start_matches('!')),
                "sender": self.sender(s.from),
                "text": s.text,
                "sent": now - s.minutes_ago * 60_000,
            }));
            if let Some(html) = s.html
                && let Some(tree) = formatted(html)
            {
                m.insert("formatted".into(), tree);
            }
            if s.mentions_me {
                m.insert("mentionsMe".into(), true.into());
            }
            if let Some(back) = s.reply_to {
                m.insert("replyTo".into(), link(&made[i - back]));
            }
            if !s.reactions.is_empty() {
                let r: Vec<Value> = s
                    .reactions
                    .iter()
                    .map(|(e, n, mine)| json!({"emoji": e, "count": n, "mine": mine}))
                    .collect();
                m.insert("reactions".into(), r.into());
            }
            if let Some((name, kind, size)) = s.attachment {
                m.insert("attachments".into(), json!([{"name": name, "type": kind, "size": size}]));
            }
            let d = self.docs.create(MESSAGE, m).await?;
            self.net.borrow_mut().insert(d.id.clone(), copy_of(&d.data));
            made.push(d.id);
        }
        self.summarize(&convo).await?;
        Ok(convo)
    }

    /// Bring conversation `id`'s list summary up to date: the newest message,
    /// and how many are unread and mention the user.
    pub async fn summarize(&self, id: &str) -> Result<()> {
        let Some(c) = self
            .docs
            .query(query(json!({"type": CONVERSATION, "where": {"$id": [id]}, "limit": 1})))
            .await?
            .pop()
        else {
            return Ok(());
        };
        let newest = self
            .docs
            .query(query(json!({
                "type": MESSAGE,
                "where": {"conversation": {"$link": id}, "outbox": {"$ne": true}},
                "orderBy": [["sent", "desc"]],
                "limit": 1,
                "fields": ["text", "sender", "sent", "redacted"],
            })))
            .await?
            .pop();
        let last = match newest {
            Some(m) => {
                let text = if m.data.get("redacted") == Some(&Value::Bool(true)) {
                    "Message deleted".to_owned()
                } else {
                    snippet(m.data.get("text").and_then(Value::as_str).unwrap_or(""))
                };
                let sender = m.data.get("sender").and_then(|s| s.get("name")).cloned().unwrap_or(Value::Null);
                json!({"text": text, "sender": sender, "sent": m.data.get("sent")})
            }
            None => Value::Null,
        };
        let read_up_to = c.data.get("readUpTo").and_then(Value::as_i64).unwrap_or(0);
        let unread = self
            .docs
            .query(query(json!({
                "type": MESSAGE,
                "where": {
                    "conversation": {"$link": id},
                    "sent": {"$gt": read_up_to},
                    "sender.me": {"$ne": true},
                    "redacted": {"$ne": true},
                },
                "limit": 10_000,
                "fields": ["mentionsMe"],
            })))
            .await?;
        let mentions = unread.iter().filter(|m| m.data.get("mentionsMe") == Some(&Value::Bool(true))).count();
        let p = changes(
            &c.data,
            patch(json!({"lastMessage": last, "unread": unread.len(), "mentions": mentions})),
        );
        if !p.is_empty() {
            self.docs.update(id, p).await?;
        }
        Ok(())
    }

    /// Send what apps put in the outbox. Each send refused gets `sendError`
    /// and waits until an app clears it; the rest are the network's now.
    pub async fn send_outbox(&self) -> Result<Vec<Sent>> {
        let waiting = self
            .docs
            .query(query(json!({"type": MESSAGE, "where": {"outbox": true}, "limit": 1000})))
            .await?;
        let mut sent = Vec::new();
        let mut touched = HashSet::new();
        for d in waiting {
            if d.data.contains_key("sendError") && d.data.get("sendError") != Some(&Value::Null) {
                continue;
            }
            let Some(convo) = link_of(d.data.get("conversation")).map(str::to_owned) else {
                self.docs.update(&d.id, patch(json!({"sendError": "It isn't in a conversation."}))).await?;
                continue;
            };
            if self.convo(&convo).is_none() {
                // Another chat service's, or none's: not ours to send.
                continue;
            }
            let text = d.data.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
            let txn = d.data.get("txnId").and_then(Value::as_str).map(str::to_owned);
            let again = txn.as_ref().is_some_and(|t| self.txns.borrow().contains(t));
            if !again {
                let n = self.sends.get() + 1;
                self.sends.set(n);
                let unlucky = self.refuse_every > 0 && n.is_multiple_of(self.refuse_every);
                if text.contains("/fail") || unlucky {
                    self.docs.update(&d.id, patch(json!({"sendError": REFUSED}))).await?;
                    continue;
                }
            }
            if let Some(t) = &txn {
                self.txns.borrow_mut().insert(t.clone());
            }
            let now = self.now();
            let (kept, truncated) = bounded(&text);
            let mut p = patch(json!({
                "outbox": null,
                "sendError": null,
                "remoteId": format!("$sent-{}", d.id),
                "sent": now,
                "sender": self.sender(ME),
                "text": kept,
            }));
            if truncated {
                p.insert("truncated".into(), true.into());
            }
            let p = changes(&d.data, p);
            let after = self.docs.update(&d.id, p).await?;
            self.net.borrow_mut().insert(d.id.clone(), copy_of(&after.data));
            // Sending reads the conversation.
            self.read_up_to(&convo, now).await?;
            touched.insert(convo.clone());
            sent.push(Sent { conversation: convo, message: d.id, text: kept });
        }
        for c in touched {
            self.summarize(&c).await?;
        }
        Ok(sent)
    }

    async fn read_up_to(&self, convo: &str, when: i64) -> Result<()> {
        let c = self
            .docs
            .query(query(json!({"type": CONVERSATION, "where": {"$id": [convo]}, "limit": 1})))
            .await?;
        if let Some(c) = c.first()
            && c.data.get("readUpTo").and_then(Value::as_i64).unwrap_or(0) < when
        {
            self.docs.update(convo, patch(json!({"readUpTo": when}))).await?;
        }
        Ok(())
    }

    /// Apply the changes apps made to messages (reactions, edits, deletes),
    /// putting back the ones the network refuses.
    pub async fn push_messages(&self) -> Result<()> {
        let pending = self
            .docs
            .query(query(json!({"type": MESSAGE, "where": {"pending": true}, "limit": 1000})))
            .await?;
        let mut touched = HashSet::new();
        for d in pending {
            let Some(convo) = link_of(d.data.get("conversation")).map(str::to_owned) else { continue };
            if self.convo(&convo).is_none() {
                continue;
            }
            let net = self.net.borrow().get(&d.id).cloned().unwrap_or_else(|| copy_of(&d.data));
            let mut p = Map::new();
            let mut refused = false;
            let redacting = d.data.get("redacted") == Some(&Value::Bool(true));
            if redacting && !net.redacted {
                if net.mine {
                    for k in ["text", "formatted", "attachments", "reactions", "truncated", "edited"] {
                        p.insert(k.into(), Value::Null);
                    }
                } else {
                    p.insert("redacted".into(), Value::Null);
                    refused = true;
                }
            } else if !redacting && net.redacted {
                // Deleted stays deleted.
                p.insert("redacted".into(), true.into());
                p.insert("text".into(), Value::Null);
                refused = true;
            } else if !redacting && d.data.get("text") != net.text.as_ref() {
                if net.mine {
                    let (kept, truncated) = bounded(d.data.get("text").and_then(Value::as_str).unwrap_or(""));
                    p.insert("text".into(), kept.into());
                    p.insert("truncated".into(), if truncated { true.into() } else { Value::Null });
                    p.insert("formatted".into(), Value::Null);
                    p.insert("edited".into(), self.now().into());
                } else {
                    p.insert("text".into(), net.text.clone().unwrap_or(Value::Null));
                    refused = true;
                }
            }
            if !redacting && let Some(r) = d.data.get("reactions") {
                p.insert("reactions".into(), summed(r));
            }
            p.insert("pending".into(), Value::Null);
            p.insert("syncError".into(), if refused { NOT_YOURS.into() } else { Value::Null });
            let after = self.docs.update(&d.id, changes(&d.data, p)).await?;
            self.net.borrow_mut().insert(d.id.clone(), copy_of(&after.data));
            touched.insert(convo);
        }
        for c in touched {
            self.summarize(&c).await?;
        }
        Ok(())
    }

    /// Apply the changes apps made to conversations: reading and muting.
    pub async fn push_conversations(&self) -> Result<()> {
        let pending = self
            .docs
            .query(query(json!({"type": CONVERSATION, "where": {"pending": true}, "limit": 1000})))
            .await?;
        for d in pending {
            if self.convo(&d.id).is_none() {
                continue;
            }
            self.docs.update(&d.id, patch(json!({"pending": null, "syncError": null}))).await?;
            self.summarize(&d.id).await?;
        }
        Ok(())
    }

    /// Who answers in conversation `convo`: its one other member, or anyone.
    pub fn replier(&self, convo: &str) -> Option<&'static Person> {
        let c = self.convo(convo)?;
        if c.members.is_empty() {
            return None;
        }
        Some(*self.rng.borrow_mut().pick(&c.members))
    }

    /// `who` says something back in `convo`, to `to` if given: an answer to a
    /// question, else a reply. In a group, now and then it quotes what it
    /// answers, and now and then they react to it instead of only answering.
    pub async fn answer(&self, convo: &str, who: &Person, to: Option<&Sent>) -> Result<String> {
        let (text, react, quote) = {
            let mut rng = self.rng.borrow_mut();
            let question = to.is_some_and(|s| s.text.trim_end().ends_with('?'));
            let text = if question { *rng.pick(world::ANSWERS) } else { *rng.pick(world::REPLIES) };
            let react = to.is_some() && rng.one_in(3);
            let group = self.convo(convo).is_some_and(|c| c.kind != "direct");
            let quote = group && to.is_some() && rng.one_in(2);
            (text, react.then(|| *rng.pick(world::REACTIONS)), quote)
        };
        if let (Some(emoji), Some(s)) = (react, to) {
            self.react(&s.message, emoji).await?;
        }
        let reply_to = if quote { to.map(|s| s.message.as_str()) } else { None };
        self.say(convo, who, text, reply_to, false).await
    }

    /// Someone says something out of the blue in a conversation; which, and who.
    pub async fn chatter(&self) -> Result<Option<(String, &'static Person)>> {
        let ids = self.convo_ids();
        if ids.is_empty() {
            return Ok(None);
        }
        let (convo, text, mention) = {
            let mut rng = self.rng.borrow_mut();
            (rng.pick(&ids).clone(), *rng.pick(world::CHATTER), rng.one_in(4))
        };
        let Some(who) = self.replier(&convo) else { return Ok(None) };
        let group = self.convo(&convo).is_some_and(|c| c.kind != "direct");
        let (text, mention) =
            if mention && group { (format!("@{ME_NAME} {text}"), true) } else { (text.to_owned(), false) };
        self.say(&convo, who, &text, None, mention).await?;
        Ok(Some((convo, who)))
    }

    /// `who` says `text` in `convo`; the new message's id.
    pub async fn say(
        &self,
        convo: &str,
        who: &Person,
        text: &str,
        reply_to: Option<&str>,
        mentions_me: bool,
    ) -> Result<String> {
        let now = self.now();
        let n = self.sends.get();
        let mut m = patch(json!({
            "conversation": link(convo),
            "remoteId": format!("$said-{now}-{n}-{}", who.id.trim_start_matches('@')),
            "sender": self.sender(who.id),
            "text": bounded(text).0,
            "sent": now,
        }));
        if let Some(r) = reply_to {
            m.insert("replyTo".into(), link(r));
        }
        if mentions_me {
            m.insert("mentionsMe".into(), true.into());
        }
        let d = self.docs.create(MESSAGE, m).await?;
        self.net.borrow_mut().insert(d.id.clone(), copy_of(&d.data));
        self.summarize(convo).await?;
        Ok(d.id)
    }

    /// A friend reacts to message `id` with `emoji`.
    async fn react(&self, id: &str, emoji: &str) -> Result<()> {
        let Some(d) =
            self.docs.query(query(json!({"type": MESSAGE, "where": {"$id": [id]}, "limit": 1}))).await?.pop()
        else {
            return Ok(());
        };
        let mut list: Vec<Value> =
            d.data.get("reactions").and_then(Value::as_array).cloned().unwrap_or_default();
        match list.iter_mut().find(|r| r.get("emoji").and_then(Value::as_str) == Some(emoji)) {
            Some(r) => r["count"] = json!(r.get("count").and_then(Value::as_i64).unwrap_or(0) + 1),
            None => list.push(json!({"emoji": emoji, "count": 1, "mine": false})),
        }
        self.docs.update(id, patch(json!({"reactions": summed(&Value::Array(list))}))).await?;
        Ok(())
    }

    /// Note what the service is doing in the account, writing only what changed.
    pub async fn note(&self, fields: Value) -> Result<()> {
        let Some(id) = self.account() else { return Ok(()) };
        let Some(d) =
            self.docs.query(query(json!({"type": ACCOUNT, "where": {"$id": [id]}, "limit": 1}))).await?.pop()
        else {
            return Ok(());
        };
        let p = changes(&d.data, patch(fields));
        if !p.is_empty() {
            self.docs.update(&id, p).await?;
        }
        Ok(())
    }
}

fn copy_of(data: &Map<String, Value>) -> NetCopy {
    NetCopy {
        text: data.get("text").cloned(),
        redacted: data.get("redacted") == Some(&Value::Bool(true)),
        mine: data.get("sender").and_then(|s| s.get("me")) == Some(&Value::Bool(true)),
    }
}

/// `text`, cut to [`MAX_TEXT_BYTES`] at a character, and whether it was cut.
pub fn bounded(text: &str) -> (String, bool) {
    if text.len() <= MAX_TEXT_BYTES {
        return (text.to_owned(), false);
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

/// The start of `text` for a list: one line, at most [`SNIPPET_CHARS`].
pub fn snippet(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= SNIPPET_CHARS {
        return one_line;
    }
    let cut: String = one_line.chars().take(SNIPPET_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Reactions as an app left them, made sound: each emoji once, a count of at
/// least 1 if the user reacted, none at 0, and at most [`MAX_REACTIONS`].
pub fn summed(reactions: &Value) -> Value {
    let mut out: Vec<Value> = Vec::new();
    for r in reactions.as_array().into_iter().flatten() {
        let Some(emoji) = r.get("emoji").and_then(Value::as_str).filter(|e| !e.is_empty() && e.len() <= 64)
        else {
            continue;
        };
        let mine = r.get("mine") == Some(&Value::Bool(true));
        let count = r.get("count").and_then(Value::as_i64).unwrap_or(0).max(i64::from(mine));
        if count <= 0 || out.iter().any(|o| o["emoji"] == emoji) || out.len() >= MAX_REACTIONS {
            continue;
        }
        out.push(json!({"emoji": emoji, "count": count, "mine": mine}));
    }
    if out.is_empty() { Value::Null } else { Value::Array(out) }
}

/// The service's own HTML as a simplehtml tree, if it fits.
pub fn formatted(html: &str) -> Option<Value> {
    let tree = serde_json::to_value(simplehtml::normalize(html)).ok()?;
    (serde_json::to_vec(&tree).ok()?.len() <= MAX_FORMATTED_BYTES).then_some(tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::StoreDocs;

    const NOW: i64 = 1_800_000_000_000;

    fn engine(refuse_every: u32) -> Engine<StoreDocs> {
        Engine::new(StoreDocs::new(), Rc::new(|| NOW), 7, refuse_every)
    }

    fn block<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
    }

    async fn find(e: &Engine<StoreDocs>, t: &str, filter: Value) -> Vec<Doc> {
        e.docs().query(query(json!({"type": t, "where": filter, "limit": 1000}))).await.unwrap()
    }

    async fn by_remote(e: &Engine<StoreDocs>, remote: &str) -> Doc {
        find(e, CONVERSATION, json!({"remoteId": remote})).await.pop().unwrap()
    }

    #[test]
    fn the_world_is_seeded_once_with_summaries() {
        block(async {
            let e = engine(0);
            let account = e.start().await.unwrap();
            assert_eq!(e.start().await.unwrap(), account, "the same account again");
            let convos = find(&e, CONVERSATION, json!({})).await;
            assert_eq!(convos.len(), world::ROOMS.len(), "nothing seeded twice");
            let family = by_remote(&e, "!family:dummy.example").await;
            assert_eq!(family.data["lastMessage"]["sender"], "Chloe Ramirez");
            assert_eq!(family.data["unread"], 2, "Emma's and Chloe's, after it was last read");
            assert_eq!(family.data["mentions"], 1);
            assert_eq!(family.data["members"].as_array().unwrap().len(), 3);
            let makers = by_remote(&e, "!general:dummy.example").await;
            assert_eq!(makers.data["space"]["name"], "Makers Guild");
            let formatted = find(&e, MESSAGE, json!({"formatted": {"$exists": true}})).await;
            assert_eq!(formatted.len(), 2, "two messages carry formatting");
            let replies = find(&e, MESSAGE, json!({"replyTo": {"$exists": true}})).await;
            assert_eq!(replies.len(), 2);
            let total: usize = world::ROOMS.iter().map(|r| r.history.len()).sum();
            assert_eq!(find(&e, MESSAGE, json!({})).await.len(), total);
        });
    }

    #[test]
    fn senders_link_to_a_contact_with_their_name() {
        block(async {
            let e = engine(0);
            e.docs().create("Contact", patch(json!({"name": "Ada Okafor"}))).await.unwrap();
            e.start().await.unwrap();
            let ada = by_remote(&e, "!ada:dummy.example").await;
            assert!(link_of(ada.data["members"][0].get("contact")).is_some());
            let from_ben = find(&e, MESSAGE, json!({"sender.name": "Ben Hartley"})).await;
            assert!(from_ben[0].data["sender"].get("contact").is_none(), "no contact, no link");
        });
    }

    async fn outbox(e: &Engine<StoreDocs>, convo: &str, text: &str, txn: &str) -> String {
        let m = patch(
            json!({"conversation": link(convo), "outbox": true, "text": text, "sent": NOW - 5, "txnId": txn}),
        );
        e.docs().create(MESSAGE, m).await.unwrap().id
    }

    #[test]
    fn sending_fills_the_message_and_reads_the_conversation() {
        block(async {
            let time = Rc::new(Cell::new(NOW));
            let clock = time.clone();
            let e = Engine::new(StoreDocs::new(), Rc::new(move || clock.get()), 7, 0);
            e.start().await.unwrap();
            let ada = by_remote(&e, "!ada:dummy.example").await;
            assert_eq!(ada.data["unread"], 1);
            let id = outbox(&e, &ada.id, "See you there?", "t1").await;
            let sent = e.send_outbox().await.unwrap();
            assert_eq!(
                sent,
                vec![Sent {
                    conversation: ada.id.clone(),
                    message: id.clone(),
                    text: "See you there?".into()
                }]
            );
            let m = find(&e, MESSAGE, json!({"$id": [id]})).await.pop().unwrap();
            assert!(m.data.get("outbox").is_none() && m.data.get("remoteId").is_some());
            assert_eq!(m.data["sent"], NOW);
            assert_eq!(m.data["sender"]["me"], true);
            let ada = by_remote(&e, "!ada:dummy.example").await;
            assert_eq!(ada.data["unread"], 0);
            assert_eq!(ada.data["lastMessage"]["text"], "See you there?");
            assert!(e.send_outbox().await.unwrap().is_empty(), "sent once");

            time.set(NOW + 2000); // the answer comes a moment later
            let who = e.replier(&ada.id).unwrap();
            assert_eq!(who.name, "Ada Okafor", "a direct chat's one other member");
            e.answer(&ada.id, who, sent.first()).await.unwrap();
            let ada = by_remote(&e, "!ada:dummy.example").await;
            assert_eq!(ada.data["unread"], 1);
            assert_eq!(ada.data["lastMessage"]["sender"], "Ada Okafor");
        });
    }

    #[test]
    fn a_refused_send_waits_for_try_again() {
        block(async {
            let e = engine(0);
            e.start().await.unwrap();
            let ben = by_remote(&e, "!ben:dummy.example").await;
            let id = outbox(&e, &ben.id, "this one should /fail", "t2").await;
            assert!(e.send_outbox().await.unwrap().is_empty());
            let m = find(&e, MESSAGE, json!({"$id": [&id]})).await.pop().unwrap();
            assert_eq!(m.data["sendError"], REFUSED);
            assert_eq!(m.data["outbox"], true);
            assert!(e.send_outbox().await.unwrap().is_empty(), "it waits for the app");
            e.docs().update(&id, patch(json!({"sendError": null, "text": "this one works"}))).await.unwrap();
            assert_eq!(e.send_outbox().await.unwrap().len(), 1);
        });
    }

    #[test]
    fn every_so_many_sends_are_refused() {
        block(async {
            let e = engine(2);
            e.start().await.unwrap();
            let ben = by_remote(&e, "!ben:dummy.example").await;
            outbox(&e, &ben.id, "one", "a").await;
            outbox(&e, &ben.id, "two", "b").await;
            let sent = e.send_outbox().await.unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!(find(&e, MESSAGE, json!({"sendError": REFUSED})).await.len(), 1);
        });
    }

    #[test]
    fn a_send_already_made_is_not_made_again() {
        block(async {
            let e = engine(1); // every new send refused
            e.start().await.unwrap();
            let ben = by_remote(&e, "!ben:dummy.example").await;
            e.txns.borrow_mut().insert("done-before".into());
            outbox(&e, &ben.id, "cut short", "done-before").await;
            assert_eq!(e.send_outbox().await.unwrap().len(), 1, "taken as sent, not sent again");
        });
    }

    async fn mine_in_felix(e: &Engine<StoreDocs>) -> (Doc, Doc) {
        let felix = by_remote(e, "!felix:dummy.example").await;
        let msgs = find(e, MESSAGE, json!({"conversation": {"$link": felix.id}})).await;
        let mine = msgs.iter().find(|m| m.data["sender"]["me"] == true).unwrap().clone();
        let theirs = msgs.iter().find(|m| m.data["sender"]["me"] != true).unwrap().clone();
        (mine, theirs)
    }

    #[test]
    fn own_messages_can_be_edited_and_deleted_others_are_put_back() {
        block(async {
            let e = engine(0);
            e.start().await.unwrap();
            let (mine, theirs) = mine_in_felix(&e).await;
            e.docs()
                .update(&mine.id, patch(json!({"text": "One chapter left", "pending": true})))
                .await
                .unwrap();
            e.docs()
                .update(&theirs.id, patch(json!({"text": "I said nothing", "pending": true})))
                .await
                .unwrap();
            e.push_messages().await.unwrap();
            let m = find(&e, MESSAGE, json!({"$id": [&mine.id]})).await.pop().unwrap();
            assert_eq!(m.data["text"], "One chapter left");
            assert_eq!(m.data["edited"], NOW);
            assert!(m.data.get("pending").is_none() && m.data.get("syncError").is_none());
            let t = find(&e, MESSAGE, json!({"$id": [&theirs.id]})).await.pop().unwrap();
            assert_eq!(t.data["text"], theirs.data["text"], "put back");
            assert_eq!(t.data["syncError"], NOT_YOURS);

            e.docs().update(&mine.id, patch(json!({"redacted": true, "pending": true}))).await.unwrap();
            e.push_messages().await.unwrap();
            let m = find(&e, MESSAGE, json!({"$id": [&mine.id]})).await.pop().unwrap();
            assert_eq!(m.data["redacted"], true);
            assert!(m.data.get("text").is_none() && m.data.get("reactions").is_none());
        });
    }

    #[test]
    fn reactions_are_summed_soundly() {
        block(async {
            let e = engine(0);
            e.start().await.unwrap();
            let (_, theirs) = mine_in_felix(&e).await;
            let r = json!([{"emoji": "🎉", "count": 0, "mine": true}, {"emoji": "🎉", "count": 3}, {"emoji": "x", "count": 0}]);
            e.docs().update(&theirs.id, patch(json!({"reactions": r, "pending": true}))).await.unwrap();
            e.push_messages().await.unwrap();
            let t = find(&e, MESSAGE, json!({"$id": [&theirs.id]})).await.pop().unwrap();
            assert_eq!(t.data["reactions"], json!([{"emoji": "🎉", "count": 1, "mine": true}]));
        });
    }

    #[test]
    fn reading_a_conversation_clears_its_counts() {
        block(async {
            let e = engine(0);
            e.start().await.unwrap();
            let family = by_remote(&e, "!family:dummy.example").await;
            e.docs().update(&family.id, patch(json!({"readUpTo": NOW, "pending": true}))).await.unwrap();
            e.push_conversations().await.unwrap();
            let family = by_remote(&e, "!family:dummy.example").await;
            assert_eq!(
                (family.data["unread"].clone(), family.data["mentions"].clone()),
                (json!(0), json!(0))
            );
            assert!(family.data.get("pending").is_none());
        });
    }

    #[test]
    fn chatter_lands_somewhere() {
        block(async {
            let e = engine(0);
            e.start().await.unwrap();
            let before = find(&e, MESSAGE, json!({})).await.len();
            let (convo, who) = e.chatter().await.unwrap().unwrap();
            assert!(e.convo(&convo).unwrap().members.iter().any(|m| m.id == who.id));
            assert_eq!(find(&e, MESSAGE, json!({})).await.len(), before + 1);
        });
    }

    #[test]
    fn text_is_bounded_and_snippets_are_one_line() {
        let long = "é".repeat(MAX_TEXT_BYTES);
        let (kept, cut) = bounded(&long);
        assert!(cut && kept.len() <= MAX_TEXT_BYTES && kept.is_char_boundary(kept.len()));
        assert_eq!(snippet("a\n  b"), "a b");
        assert_eq!(snippet(&"w ".repeat(300)).chars().count(), SNIPPET_CHARS);
    }
}
