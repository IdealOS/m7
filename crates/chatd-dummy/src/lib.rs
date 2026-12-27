//! `chatd-dummy`: a chat service with made-up friends, implementing the chat
//! service interface (`protocol::chat`, `docs/chat-service.md`) so the Chat
//! app can be built and tried without a real network.
//!
//! It keeps one account with a handful of conversations (direct chats, groups,
//! and channels in a space, some "bridged" from other networks) as documents.
//! Friends answer what the user sends after a moment, typing first; now and
//! then one says something out of the blue; and their presence changes. Some
//! sends are refused, so the app's Try again is exercised: any that says
//! `/fail`, and every [`Config::refuse_every`]th. Editing or deleting someone
//! else's message is refused too, and put back.
//!
//! Like maild, it watches the documents apps change (live queries on `outbox`
//! and `pending`), so apps need only the database; its own methods are for
//! the status, signing in and out, and the presence stream.

pub mod docs;
pub mod engine;
pub mod world;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use bus_client::service::{error, parse, to_value};
use bus_client::{Client, Incoming};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::chat::{
    AccountParams, AccountStatus, ChatStatus, Presence, PresenceEvent, RecoverParams, SignInParams,
    SignInWith, State, Typing, TypingParams, UserPresence, VerifyAnswerParams, VerifyEmoji, VerifyEvent,
    code, method,
};
use protocol::db;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify, oneshot, watch};

use crate::docs::{BusDocs, Docs};
use crate::engine::{ACCOUNT, CONVERSATION, Engine, KIND, MESSAGE, Sent};

/// How the dummy behaves.
#[derive(Clone)]
pub struct Config {
    /// The time, in ms since the Unix epoch.
    pub clock: Rc<dyn Fn() -> i64>,
    /// How long a friend takes to answer (half of it typing), plus up to as
    /// much again at random.
    pub reply_after: Duration,
    /// How often someone says something unprompted; never with none.
    pub chatter_every: Option<Duration>,
    /// How often someone's presence changes; never with none.
    pub presence_every: Option<Duration>,
    /// Refuse every this many sends (0: only those that say `/fail`).
    pub refuse_every: u32,
    /// Seeds its choices.
    pub seed: u64,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            clock: Rc::new(now_ms),
            reply_after: Duration::from_millis(1500),
            chatter_every: Some(Duration::from_secs(90)),
            presence_every: Some(Duration::from_secs(20)),
            refuse_every: 10,
            seed: now_ms() as u64,
        }
    }
}

impl Config {
    /// Still: a fixed clock, nobody chatting or coming and going, no send
    /// refused unasked (pictures of the app).
    pub fn still(now: i64) -> Config {
        Config {
            clock: Rc::new(move || now),
            chatter_every: None,
            presence_every: None,
            refuse_every: 0,
            seed: 1,
            ..Config::default()
        }
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

struct Shared {
    bus: Client,
    config: Config,
    engine: Engine<BusDocs>,
    status: watch::Sender<ChatStatus>,
    signed_in: Cell<bool>,
    /// The user has compared the emoji, or typed a recovery key.
    verified: Cell<bool>,
    /// Takes whether the emoji shown now are the same.
    comparing: RefCell<Option<oneshot::Sender<bool>>>,
    /// Held by a push, so one runs at a time.
    busy: Mutex<()>,
    /// An app changed something: push now.
    push: Notify,
    status_watchers: RefCell<Vec<u64>>,
    presence_watchers: RefCell<Vec<u64>>,
    /// Everyone's presence now, by id.
    presence: RefCell<HashMap<&'static str, Presence>>,
}

impl Shared {
    fn status_now(&self) -> ChatStatus {
        let accounts = match self.engine.account() {
            Some(account) => vec![AccountStatus {
                account,
                user: world::ME.into(),
                state: if self.signed_in.get() { State::Idle } else { State::SignedOut },
                message: None,
                last_sync: Some(self.engine.now()),
                verified: Some(self.verified.get()),
            }],
            None => Vec::new(),
        };
        ChatStatus { service: KIND.into(), sign_in: SignInWith::User, accounts }
    }

    async fn tell_status(&self) {
        self.status.send_replace(self.status_now());
    }

    async fn sign_in(&self, yes: bool) {
        self.signed_in.set(yes);
        let fields = if yes { json!({"signedOut": null, "error": null}) } else { json!({"signedOut": true}) };
        if let Err(e) = self.engine.note(fields).await {
            log::warn!("chatd-dummy: couldn't note the sign-in: {e}");
        }
        self.tell_status().await;
        if yes {
            self.push.notify_one();
        }
    }

    /// Everyone who follows `presence` hears `e`.
    async fn tell_presence(&self, e: PresenceEvent) {
        let v = to_value(&e);
        let ids: Vec<u64> = self.presence_watchers.borrow().clone();
        for id in ids {
            if self.bus.stream(id, v.clone()).await.is_err() {
                self.presence_watchers.borrow_mut().retain(|w| *w != id);
            }
        }
    }

    /// Send what's in the outbox and apply what apps changed; friends answer
    /// what was sent.
    async fn run_push(self: &Rc<Self>) {
        if !self.signed_in.get() {
            return;
        }
        let sent = {
            let _busy = self.busy.lock().await;
            let sent = match self.engine.send_outbox().await {
                Ok(sent) => sent,
                Err(e) => {
                    log::info!("chatd-dummy: sending waits: {e}");
                    Vec::new()
                }
            };
            if let Err(e) = self.engine.push_messages().await {
                log::info!("chatd-dummy: message changes wait: {e}");
            }
            if let Err(e) = self.engine.push_conversations().await {
                log::info!("chatd-dummy: conversation changes wait: {e}");
            }
            sent
        };
        for s in sent {
            tokio::task::spawn_local(answer(self.clone(), s));
        }
    }

    /// Fails unless `account` is the one account, signed in.
    fn is_mine(&self, account: &str) -> Result<(), BusError> {
        if self.signed_in.get() && self.engine.account().as_deref() == Some(account) {
            return Ok(());
        }
        Err(error(code::NOT_FOUND, "no such chat account is signed in"))
    }

    /// Verify the device over the stream `id`: another device that isn't there accepts at
    /// once, and always shows these.
    async fn verify(&self, params: Value, id: u64) -> Result<Value, BusError> {
        let p: AccountParams = parse(params)?;
        self.is_mine(&p.account)?;
        let (tell, told) = oneshot::channel();
        *self.comparing.borrow_mut() = Some(tell);
        let emoji =
            world::EMOJI.map(|(symbol, name)| VerifyEmoji { symbol: symbol.into(), name: name.into() });
        let _ = self.bus.stream(id, to_value(VerifyEvent::Compare { emoji: emoji.into() })).await;
        match told.await {
            Ok(true) => {
                self.verified.set(true);
                self.tell_status().await;
                Ok(Value::Null)
            }
            _ => Err(error(code::REFUSED, "The emoji weren't the same, so the other device isn't trusted.")),
        }
    }

    async fn handle(&self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::STATUS => Ok(to_value(self.status_now())),
            method::SIGN_IN => {
                let p: SignInParams = parse(params)?;
                if p.user.trim().is_empty() || p.user.len() > 256 {
                    return Err(error(bus_code::BAD_REQUEST, "a user to sign in as"));
                }
                // The dummy takes anyone, and keeps its one account.
                self.sign_in(true).await;
                Ok(to_value(self.status_now()))
            }
            method::VERIFY_ANSWER => {
                let p: VerifyAnswerParams = parse(params)?;
                self.is_mine(&p.account)?;
                let comparing = self.comparing.take();
                let comparing =
                    comparing.ok_or_else(|| error(code::NOT_FOUND, "nothing is being compared"))?;
                let _ = comparing.send(p.same);
                Ok(Value::Null)
            }
            method::RECOVER => {
                let p: RecoverParams = parse(params)?;
                self.is_mine(&p.account)?;
                // Any key is right but this one.
                if p.key.trim() == "wrong" {
                    return Err(error(code::REFUSED, "That isn't this account's recovery key."));
                }
                self.verified.set(true);
                self.tell_status().await;
                Ok(Value::Null)
            }
            method::SIGN_OUT => {
                let p: AccountParams = parse(params)?;
                if self.engine.account().as_deref() != Some(p.account.as_str()) {
                    return Err(error(code::NOT_FOUND, "no such chat account"));
                }
                self.sign_in(false).await;
                Ok(Value::Null)
            }
            method::SYNC => {
                if !self.signed_in.get() {
                    return Err(error(code::NOT_SIGNED_IN, "no chat account is signed in"));
                }
                let _busy = self.busy.lock().await;
                self.engine.start().await.map_err(|e| error(bus_code::SERVICE_GONE, e))?;
                let _ = self.engine.note(json!({"lastSync": self.engine.now()})).await;
                self.tell_status().await;
                self.push.notify_one();
                Ok(Value::Null)
            }
            method::TYPING => {
                let p: TypingParams = parse(params)?;
                if self.engine.convo(&p.conversation).is_none() {
                    return Err(error(code::NOT_FOUND, "no such conversation"));
                }
                if !self.signed_in.get() {
                    return Err(error(code::NOT_SIGNED_IN, "no chat account is signed in"));
                }
                Ok(Value::Null)
            }
            other => Err(error(bus_code::BAD_REQUEST, format!("chat has no method {other:?}"))),
        }
    }
}

/// A friend answers `s`: typing for a while, then saying something.
async fn answer(s: Rc<Shared>, sent: Sent) {
    let Some(who) = s.engine.replier(&sent.conversation) else { return };
    let wait = s.config.reply_after / 2;
    tokio::time::sleep(wait).await;
    let typing =
        |users: Vec<String>| PresenceEvent::Typing(Typing { conversation: sent.conversation.clone(), users });
    s.tell_presence(typing(vec![who.name.into()])).await;
    tokio::time::sleep(wait).await;
    if s.signed_in.get() {
        let _busy = s.busy.lock().await;
        if let Err(e) = s.engine.answer(&sent.conversation, who, Some(&sent)).await {
            log::info!("chatd-dummy: {} couldn't answer: {e}", who.name);
        }
    }
    s.tell_presence(typing(Vec::new())).await;
}

/// Follow the documents apps change for the service to act on (`q`), waking the
/// push when they do. Started again if db goes away.
async fn follow(s: Rc<Shared>, q: Value, what: &str) {
    loop {
        match s.bus.request_stream(db::SERVICE, db::method::WATCH, q.clone()).await {
            Ok(mut parts) => {
                while let Some(Ok(_)) = parts.next().await {
                    s.push.notify_one();
                }
            }
            Err(e) => log::info!("chatd-dummy: can't follow {what} yet: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Now and then someone's presence changes, or someone says something.
async fn liven(s: Rc<Shared>) {
    let mut rng = engine::Rng::new(s.config.seed ^ 0x5eed);
    let far = Duration::from_secs(365 * 24 * 3600);
    let mut next_presence = tokio::time::Instant::now() + s.config.presence_every.unwrap_or(far);
    let mut next_chatter = tokio::time::Instant::now() + s.config.chatter_every.unwrap_or(far);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(next_presence) => {
                next_presence += s.config.presence_every.unwrap_or(far);
                let p = rng.pick(world::PEOPLE);
                let state = *rng.pick(&[Presence::Online, Presence::Unavailable, Presence::Offline]);
                s.presence.borrow_mut().insert(p.id, state);
                let last_active = (state != Presence::Online).then(|| s.engine.now());
                s.tell_presence(PresenceEvent::Presence(UserPresence { user: p.id.into(), state, last_active })).await;
            }
            _ = tokio::time::sleep_until(next_chatter) => {
                next_chatter += s.config.chatter_every.unwrap_or(far);
                if s.signed_in.get() {
                    let _busy = s.busy.lock().await;
                    if let Err(e) = s.engine.chatter().await {
                        log::info!("chatd-dummy: chatter waits: {e}");
                    }
                }
            }
        }
    }
}

/// Serve on `bus`, which must already have claimed `chat-dummy`, until it closes.
/// Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let engine =
        Engine::new(BusDocs { bus: bus.clone() }, config.clock.clone(), config.seed, config.refuse_every);
    let (status, _) =
        watch::channel(ChatStatus { service: KIND.into(), sign_in: SignInWith::User, accounts: Vec::new() });
    let shared = Rc::new(Shared {
        bus: bus.clone(),
        config,
        engine,
        status,
        signed_in: Cell::new(true),
        verified: Cell::new(false),
        comparing: RefCell::default(),
        busy: Mutex::new(()),
        push: Notify::new(),
        status_watchers: RefCell::new(Vec::new()),
        presence_watchers: RefCell::new(Vec::new()),
        presence: RefCell::new(world::PEOPLE.iter().map(|p| (p.id, p.presence)).collect()),
    });

    // The world, once db answers; signed in unless the account says otherwise.
    let s = shared.clone();
    tokio::task::spawn_local(async move {
        loop {
            match s.engine.start().await {
                Ok(account) => {
                    let signed_out = s
                        .engine
                        .docs()
                        .query(docs::query(json!({"type": ACCOUNT, "where": {"$id": [account], "signedOut": true}, "limit": 1})))
                        .await
                        .map(|d| !d.is_empty())
                        .unwrap_or(false);
                    s.signed_in.set(!signed_out);
                    let _ = s
                        .engine
                        .note(json!({"lastSync": s.engine.now(), "syncing": null, "error": null}))
                        .await;
                    s.tell_status().await;
                    log::info!("chatd-dummy: chatting as {}", world::ME);
                    break;
                }
                Err(e) => log::info!("chatd-dummy: waiting for db: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        s.push.notify_one();
        loop {
            s.push.notified().await;
            s.run_push().await;
        }
    });
    let outbox = json!({"type": MESSAGE, "where": {"outbox": true}, "limit": 1000, "fields": ["sendError"]});
    let changed = json!({"type": MESSAGE, "where": {"pending": true}, "limit": 1000, "fields": ["pending"]});
    let read =
        json!({"type": CONVERSATION, "where": {"pending": true}, "limit": 1000, "fields": ["pending"]});
    tokio::task::spawn_local(follow(shared.clone(), outbox, "messages to send"));
    tokio::task::spawn_local(follow(shared.clone(), changed, "changed messages"));
    tokio::task::spawn_local(follow(shared.clone(), read, "changed conversations"));
    tokio::task::spawn_local(liven(shared.clone()));

    // Each status change goes to every watcher.
    let s = shared.clone();
    let mut changes = shared.status.subscribe();
    tokio::task::spawn_local(async move {
        while changes.changed().await.is_ok() {
            let now = to_value(changes.borrow_and_update().clone());
            let ids: Vec<u64> = s.status_watchers.borrow().clone();
            for id in ids {
                if s.bus.stream(id, now.clone()).await.is_err() {
                    s.status_watchers.borrow_mut().retain(|w| *w != id);
                }
            }
        }
    });

    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, params, stream, .. } => {
                let s = shared.clone();
                tokio::task::spawn_local(async move {
                    if [method::WATCH, method::PRESENCE, method::VERIFY].contains(&method.as_str()) {
                        if !stream {
                            let e = error(
                                bus_code::BAD_REQUEST,
                                format!("{method} must be sent as a streamed request"),
                            );
                            let _ = s.bus.respond(id, Err(e)).await;
                            return;
                        }
                        if method == method::VERIFY {
                            let answer = s.verify(params, id).await;
                            let _ = s.bus.respond(id, answer).await;
                            return;
                        }
                        if method == method::WATCH {
                            if s.bus.stream(id, to_value(s.status_now())).await.is_ok() {
                                s.status_watchers.borrow_mut().push(id);
                            }
                            return;
                        }
                        // Everyone's presence now, then each change.
                        let now: Vec<(&str, Presence)> =
                            s.presence.borrow().iter().map(|(k, v)| (*k, *v)).collect();
                        for (user, state) in now {
                            let e = PresenceEvent::Presence(UserPresence {
                                user: user.into(),
                                state,
                                last_active: None,
                            });
                            if s.bus.stream(id, to_value(e)).await.is_err() {
                                return;
                            }
                        }
                        s.presence_watchers.borrow_mut().push(id);
                        return;
                    }
                    let answer = s.handle(&method, params).await;
                    let _ = s.bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => {
                shared.status_watchers.borrow_mut().retain(|w| *w != id);
                shared.presence_watchers.borrow_mut().retain(|w| *w != id);
            }
        }
    }
    Ok(())
}
