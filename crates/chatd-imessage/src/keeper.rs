//! The documents: a `ChatAccount` for each Mac, and the `Conversation`s and `Message`s it
//! passes on.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use bus_client::service::{error, to_value};
use bus_client::{CallError, Client};
use computer_link::messages::{self, Change, DAYS, MAX_ID, MAX_MESSAGES, MAX_SHARED};
use computer_link::relay::{Batch, NOT_OPEN, Open};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::chat::{AccountStatus, ChatStatus, State};
use protocol::db::{self, CreateAllParams, CreateParams, Doc, DocsResult, EraseParams, UpdateParams};
use serde_json::{Map, Value, json};

use crate::convert::{self, KIND, READ_ONLY, changes};
use crate::now_ms;

const ACCOUNT: &str = "ChatAccount";
const CONVERSATION: &str = "Conversation";
const MESSAGE: &str = "Message";

/// Part of the store's name. Another number has every Mac send everything again, for when
/// [`convert`] makes something else of it.
const FORMAT: u32 = 1;
/// The most messages read at once: with the longest texts, they fit a bus message.
const AT_ONCE: usize = 50;
/// The most messages made at once: together they write far less than one by one, and what
/// other apps write needn't wait long.
const CREATE_AT_ONCE: usize = 25;
/// The most documents erased at once. Nothing else is written meanwhile, so what other
/// apps write waits for no more than these.
const ERASE_AT_ONCE: usize = 100;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

type Result<T> = std::result::Result<T, BusError>;

/// A Mac that's connected.
struct Mac {
    /// Its `ChatAccount`.
    account: String,
    /// The conversations that are shared, once it has said.
    shared: Option<HashSet<String>>,
}

pub struct Keeper {
    bus: Client,
    /// By key.
    macs: RefCell<HashMap<String, Mac>>,
}

fn link(id: &str) -> Value {
    json!({ "$link": id })
}

fn str_of<'a>(d: &'a Doc, field: &str) -> &'a str {
    d.data.get(field).and_then(Value::as_str).unwrap_or("")
}

fn int_of(d: &Doc, field: &str) -> i64 {
    d.data.get(field).and_then(Value::as_i64).unwrap_or(0)
}

fn is(d: &Doc, field: &str) -> bool {
    d.data.get(field) == Some(&Value::Bool(true))
}

/// The user's own.
fn mine(d: &Doc) -> bool {
    d.data.get("sender").is_some_and(|s| s["me"] == true)
}

impl Keeper {
    pub fn new(bus: Client) -> Keeper {
        Keeper { bus, macs: RefCell::default() }
    }

    async fn ask<T: serde::de::DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        let v = self.bus.request(db::SERVICE, method, params).await.map_err(|e| match e {
            CallError::Bus(e) => e,
            e => error(bus_code::SERVICE_GONE, format!("db: {e}")),
        })?;
        serde_json::from_value(v)
            .map_err(|e| error(bus_code::SERVICE_GONE, format!("db answered {method} oddly: {e}")))
    }

    async fn query(&self, q: Value) -> Result<Vec<Doc>> {
        Ok(self.ask::<DocsResult>(db::method::QUERY, q).await?.docs)
    }

    async fn create(&self, doc_type: &str, mut data: Map<String, Value>) -> Result<Doc> {
        data.retain(|_, v| !v.is_null());
        let p = CreateParams { doc_type: doc_type.into(), data, change_set: None };
        self.ask(db::method::CREATE, to_value(p)).await
    }

    /// Make `d` say `want`. Nothing is written if it does.
    async fn set(&self, d: Doc, want: Map<String, Value>) -> Result<Doc> {
        let patch = changes(&d.data, want);
        if patch.is_empty() {
            return Ok(d);
        }
        self.ask(db::method::UPDATE, to_value(UpdateParams { id: d.id, patch, change_set: None })).await
    }

    async fn erase(&self, ids: Vec<String>) -> Result<()> {
        for ids in ids.chunks(ERASE_AT_ONCE) {
            let p = EraseParams { ids: ids.to_vec(), dry_run: false };
            self.ask::<Value>(db::method::ERASE, to_value(p)).await?;
        }
        Ok(())
    }

    async fn accounts(&self) -> Result<Vec<Doc>> {
        self.query(json!({"type": ACCOUNT, "where": {"service": KIND}, "limit": 1000})).await
    }

    pub async fn status(&self) -> Result<ChatStatus> {
        let accounts = self.accounts().await?.into_iter().map(|d| AccountStatus {
            user: str_of(&d, "user").into(),
            state: State::Idle,
            message: None,
            last_sync: Some(int_of(&d, "lastSync")).filter(|t| *t > 0),
            account: d.id,
        });
        Ok(ChatStatus { service: KIND.into(), accounts: accounts.collect() })
    }

    /// Forget the messages of every Mac but `computers`.
    pub async fn allow_only(&self, computers: &[String]) -> Result<()> {
        self.macs.borrow_mut().retain(|key, _| computers.contains(key));
        for d in self.accounts().await? {
            if computers.iter().any(|c| c == str_of(&d, "user")) {
                continue;
            }
            for c in self.conversations(&d.id).await? {
                self.forget(&c.id).await?;
            }
            self.erase(vec![d.id]).await?;
            log::info!("chatd-imessage: forgot the messages of a computer that isn't allowed any more");
        }
        Ok(())
    }

    /// A Mac connected. Returns which store its messages go to.
    pub async fn open(&self, p: Open) -> Result<String> {
        if p.computer.is_empty() || p.computer.len() > MAX_ID {
            return Err(error(bus_code::BAD_REQUEST, "no such computer"));
        }
        let mut name = p.name;
        messages::cut(&mut name, MAX_ID);
        let mut data = Map::new();
        data.insert("name".into(), name.into());
        data.insert("lastSync".into(), now_ms().into());
        let known = self.accounts().await?.into_iter().find(|d| str_of(d, "user") == p.computer);
        let account = match known {
            Some(d) => self.set(d, data).await?.id,
            None => {
                data.insert("service".into(), KIND.into());
                data.insert("user".into(), p.computer.clone().into());
                self.create(ACCOUNT, data).await?.id
            }
        };
        let store = format!("{account}/{FORMAT}");
        self.macs.borrow_mut().insert(p.computer, Mac { account, shared: None });
        Ok(store)
    }

    async fn conversations(&self, account: &str) -> Result<Vec<Doc>> {
        self.query(json!({"type": CONVERSATION, "where": {"account": link(account)}, "limit": 1000})).await
    }

    /// Erase a conversation and all that was said in it.
    async fn forget(&self, conversation: &str) -> Result<()> {
        let of = json!({"type": MESSAGE, "where": {"conversation": link(conversation)}, "limit": 1000, "fields": ["sent"]});
        loop {
            let found = self.query(of.clone()).await?;
            if found.is_empty() {
                break;
            }
            self.erase(found.into_iter().map(|d| d.id).collect()).await?;
        }
        self.erase(vec![conversation.into()]).await
    }

    /// Keep what a Mac passed on. Nothing in it is trusted to be as it should.
    pub async fn batch(&self, b: Batch) -> Result<()> {
        let (account, shared) = {
            let mut macs = self.macs.borrow_mut();
            let mac = macs.get_mut(&b.computer).ok_or_else(|| error(NOT_OPEN, "it isn't open"))?;
            if let Some(list) = &b.shared {
                mac.shared = Some(list.iter().take(MAX_SHARED).cloned().collect());
            }
            let shared = mac.shared.clone();
            let shared =
                shared.ok_or_else(|| error(bus_code::BAD_REQUEST, "it must say what's shared first"))?;
            (mac.account.clone(), shared)
        };
        let mut conversations = HashMap::new();
        for d in self.conversations(&account).await? {
            let remote = str_of(&d, "remoteId").to_owned();
            if shared.contains(&remote) {
                conversations.insert(remote, d);
            } else {
                self.forget(&d.id).await?;
            }
        }
        // What was said in each, in order.
        let mut said: Vec<(String, Vec<Said>)> = Vec::new();
        let mut touched = HashSet::new();
        for mut change in b.changes {
            change.bound();
            let (conversation, what) = match change {
                Change::Conversation(c) if shared.contains(&c.id) && !c.id.is_empty() => {
                    touched.insert(c.id.clone());
                    let known = conversations.remove(&c.id);
                    let d = self.keep_conversation(&account, known, &c).await?;
                    conversations.insert(c.id, d);
                    continue;
                }
                Change::Conversation(_) => continue,
                Change::Message(m) if m.id.is_empty() => continue,
                Change::Message(m) => (m.conversation.clone(), Said::Message(Box::new(m))),
                Change::Gone { conversation, messages } => (conversation, Said::Gone(messages)),
            };
            touched.insert(conversation.clone());
            match said.last_mut() {
                Some((last, list)) if *last == conversation => list.push(what),
                _ => said.push((conversation, vec![what])),
            }
        }
        for (remote, list) in said {
            // One that isn't shared, or that it never told of.
            let Some(d) = conversations.get(&remote) else { continue };
            self.keep_messages(d, list).await?;
        }
        for remote in touched {
            if let Some(d) = conversations.remove(&remote) {
                self.sum_up(d).await?;
            }
        }
        Ok(())
    }

    async fn keep_conversation(
        &self,
        account: &str,
        known: Option<Doc>,
        c: &messages::Conversation,
    ) -> Result<Doc> {
        let mut want = convert::conversation(c);
        let read = c.read.clamp(0, now_ms().saturating_add(DAY_MS));
        let Some(known) = known else {
            want.insert("account".into(), link(account));
            want.insert("readUpTo".into(), read.into());
            return self.create(CONVERSATION, want).await;
        };
        // It may have been read here since.
        want.insert("readUpTo".into(), read.max(int_of(&known, "readUpTo")).into());
        let renamed = known.data.get("members") != want.get("members");
        let d = self.set(known, want).await?;
        if renamed {
            self.rename_senders(&d).await?;
        }
        Ok(d)
    }

    /// The Mac's contacts changed: call those who wrote in `conversation` as it does now.
    async fn rename_senders(&self, conversation: &Doc) -> Result<()> {
        let names: HashMap<&str, &Value> = conversation
            .data
            .get("members")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|m| Some((m["id"].as_str()?, &m["name"])))
            .collect();
        for d in self.of(&conversation.id).await? {
            let sender = &d.data["sender"];
            let Some(name) = sender["id"].as_str().and_then(|id| names.get(id)) else { continue };
            if sender["name"] != **name {
                let want = Map::from_iter([("sender".to_owned(), json!({"id": sender["id"], "name": name}))]);
                self.set(d, want).await?;
            }
        }
        Ok(())
    }

    /// The messages of a conversation, newest first, without what they say.
    async fn of(&self, conversation: &str) -> Result<Vec<Doc>> {
        self.query(json!({
            "type": MESSAGE,
            "where": {"conversation": link(conversation), "outbox": {"$ne": true}},
            "orderBy": [["sent", "desc"]],
            "limit": 10_000,
            "fields": ["sent", "sender", "kind", "redacted"],
        }))
        .await
    }

    /// The messages of a conversation that the Mac calls `ids`, by those.
    async fn found(&self, conversation: &str, ids: &[&str]) -> Result<HashMap<String, Doc>> {
        let q = json!({
            "type": MESSAGE,
            "where": {"remoteId": {"$in": ids}, "conversation": link(conversation)},
            "limit": 1000,
        });
        Ok(self.query(q).await?.into_iter().map(|d| (str_of(&d, "remoteId").to_owned(), d)).collect())
    }

    async fn keep_messages(&self, conversation: &Doc, list: Vec<Said>) -> Result<()> {
        let members = conversation.data.get("members").unwrap_or(&Value::Null);
        for list in list.chunks(AT_ONCE) {
            let ids = list.iter().flat_map(|s| match s {
                Said::Message(m) => vec![m.id.as_str()],
                Said::Gone(ids) => ids.iter().map(String::as_str).collect(),
            });
            let ids: Vec<&str> = ids.collect();
            let mut known = HashMap::new();
            for ids in ids.chunks(AT_ONCE) {
                known.extend(self.found(&conversation.id, ids).await?);
            }
            let mut new = New::default();
            for said in list {
                let m = match said {
                    Said::Message(m) => m,
                    Said::Gone(ids) => {
                        self.create_all(&mut new, &mut known).await?;
                        let gone = ids.iter().filter_map(|id| known.remove(id)).map(|d| d.id);
                        self.erase(gone.collect()).await?;
                        continue;
                    }
                };
                // Those that this one is about, or answers, must be there first.
                if new.has(&m.id) || m.reply_to.as_ref().is_some_and(|id| new.has(id)) {
                    self.create_all(&mut new, &mut known).await?;
                }
                let mut want = convert::message(m, members, now_ms());
                let answers = match &m.reply_to {
                    Some(id) if known.contains_key(id) => known.get(id).map(|d| link(&d.id)),
                    Some(id) => self.found(&conversation.id, &[id]).await?.get(id).map(|d| link(&d.id)),
                    None => None,
                };
                want.insert("replyTo".into(), answers.unwrap_or(Value::Null));
                match known.remove(&m.id) {
                    Some(d) => {
                        let d = self.set(d, want).await?;
                        known.insert(m.id.clone(), d);
                    }
                    None => {
                        want.insert("conversation".into(), link(&conversation.id));
                        want.retain(|_, v| !v.is_null());
                        new.ids.push(m.id.clone());
                        new.docs.push(want);
                        if new.docs.len() == CREATE_AT_ONCE {
                            self.create_all(&mut new, &mut known).await?;
                        }
                    }
                }
            }
            self.create_all(&mut new, &mut known).await?;
        }
        Ok(())
    }

    /// Make the messages in `new`, which are `known` then.
    async fn create_all(&self, new: &mut New, known: &mut HashMap<String, Doc>) -> Result<()> {
        let New { ids, docs } = std::mem::take(new);
        if docs.is_empty() {
            return Ok(());
        }
        let p = CreateAllParams { doc_type: MESSAGE.into(), docs };
        let made: DocsResult = self.ask(db::method::CREATE_ALL, to_value(p)).await?;
        known.extend(ids.into_iter().zip(made.docs));
        Ok(())
    }

    /// Work out what a conversation's document says of its messages, once those that are
    /// too old, or too many, are gone.
    async fn sum_up(&self, conversation: Doc) -> Result<()> {
        let mut all = self.of(&conversation.id).await?;
        let oldest = now_ms() - DAYS * DAY_MS;
        let keep = all.iter().take(MAX_MESSAGES).take_while(|d| int_of(d, "sent") >= oldest).count();
        let gone = all.split_off(keep);
        self.erase(gone.into_iter().map(|d| d.id).collect()).await?;

        let newest = match all.first() {
            Some(d) => {
                self.query(json!({"type": MESSAGE, "where": {"$id": [d.id]}, "limit": 1})).await?.pop()
            }
            None => None,
        };
        // Who answers has read what's before.
        let answered = all.iter().find(|d| mine(d)).map_or(0, |d| int_of(d, "sent"));
        let read = int_of(&conversation, "readUpTo").max(answered);
        let unread = all
            .iter()
            .take_while(|d| int_of(d, "sent") > read)
            .filter(|d| !mine(d) && !is(d, "redacted") && str_of(d, "kind") != "system")
            .count();
        let want = Map::from_iter([
            ("lastMessage".to_owned(), newest.map_or(Value::Null, |d| convert::last(&d.data))),
            ("readUpTo".to_owned(), read.into()),
            ("unread".to_owned(), unread.into()),
            ("pending".to_owned(), Value::Null),
        ]);
        self.set(conversation, want).await?;
        Ok(())
    }

    /// Do what apps asked by changing documents: read and mute, which stay here. Nothing
    /// can be sent.
    pub async fn act(&self) -> Result<()> {
        let of_ours =
            json!({"type": CONVERSATION, "where": {"service": KIND, "pending": true}, "limit": 1000});
        for d in self.query(of_ours).await? {
            self.sum_up(d).await?;
        }
        let q = json!({"type": MESSAGE, "where": {"outbox": true, "sendError": null}, "limit": 100, "fields": ["conversation"]});
        for m in self.query(q).await? {
            let conversation = m.data.get("conversation").map(|c| c["$link"].clone());
            let q =
                json!({"type": CONVERSATION, "where": {"$id": [conversation], "service": KIND}, "limit": 1});
            if !self.query(q).await?.is_empty() {
                let refused = Map::from_iter([("sendError".to_owned(), READ_ONLY.into())]);
                self.set(m, refused).await?;
            }
        }
        Ok(())
    }
}

/// Something said in a conversation, or taken back.
enum Said {
    Message(Box<messages::Message>),
    Gone(Vec<String>),
}

/// Messages still to be made.
#[derive(Default)]
struct New {
    /// What the Mac calls them.
    ids: Vec<String>,
    docs: Vec<Map<String, Value>>,
}

impl New {
    fn has(&self, id: &str) -> bool {
        self.ids.iter().any(|i| i == id)
    }
}
