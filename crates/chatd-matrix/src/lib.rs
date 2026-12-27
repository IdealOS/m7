//! `chatd-matrix`: the chat service (`protocol::chat`, `docs/chat-service.md`) for Matrix
//! accounts, through matrix-rust-sdk.
//!
//! Each signed-in account syncs with its homeserver for as long as the service runs. The
//! SDK keeps rooms, messages and encryption keys in stores of its own, under the
//! service's state folder; [`engine`] keeps the documents apps read to what they say,
//! and tells the network what apps change. What signs an account in again, and the key
//! of its stores, is kept in `secretsd` ([`secrets`]).
//!
//! Only [`matrix`], [`signin`] and this file know the SDK.

// The SDK's futures nest deeply; it sets the same for itself.
#![recursion_limit = "256"]

pub mod docs;
pub mod engine;
pub mod html;
pub mod matrix;
pub mod net;
pub mod secrets;
pub mod signin;
pub mod verify;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use bus_client::service::{error, parse, to_value, wait_for_service};
use bus_client::{Client as Bus, Incoming, live};
use futures_util::StreamExt;
use matrix_sdk::encryption::verification::SasVerification;
use matrix_sdk::ruma::RoomId;
use matrix_sdk::ruma::events::typing::SyncTypingEvent;
use matrix_sdk::{Client, Room, SessionChange};
use matrix_sdk_ui::sync_service::{State as SyncState, SyncService};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::chat::{
    AccountParams, AccountStatus, ChatStatus, PresenceEvent, RecoverParams, SignInEvent, SignInParams,
    SignInWith, State, Typing, TypingParams, VerifyAnswerParams, VerifyEvent, code, method,
};
use protocol::db;
use serde_json::{Value, json};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio::sync::{Mutex, Notify};
use tokio::task::{AbortHandle, spawn_local};

use crate::docs::{BusDocs, Docs, changes, patch, query};
use crate::engine::{ACCOUNT, CONVERSATION, Engine, KIND, MESSAGE, cut};
use crate::matrix::MatrixNet;
use crate::net::Person;
use crate::secrets::Secrets;
use crate::signin::Saved;

/// How long until what failed is tried again.
const RETRY: Duration = Duration::from_secs(15);
/// How long news of rooms is gathered before it's looked at: it comes in bursts.
const GATHER: Duration = Duration::from_millis(100);
/// How many of each room's newest messages a sync brings.
const TIMELINE: u32 = 20;

pub struct Config {
    /// Where the SDK's stores go, a folder for each account.
    pub state: PathBuf,
    /// `html-worker`; without it messages keep only their text.
    pub worker: Option<PathBuf>,
}

/// A signed-in account.
struct Account {
    user: String,
    client: Client,
    sync: SyncService,
    engine: Engine<BusDocs, MatrixNet>,
    /// Its name among the secrets, and the secret.
    secret: String,
    saved: RefCell<Saved>,
    state: Cell<State>,
    message: RefCell<Option<String>>,
    last_sync: Cell<Option<i64>>,
    /// Rooms with news to look at.
    news: RefCell<HashSet<String>>,
    /// An app changed something.
    asked: Cell<bool>,
    wake: Notify,
    /// The emoji the user is comparing with another device's.
    comparing: RefCell<Option<SasVerification>>,
    tasks: RefCell<Vec<AbortHandle>>,
}

impl Account {
    fn has_news(&self, room: &str) {
        self.news.borrow_mut().insert(room.to_owned());
        self.wake.notify_one();
    }

    fn look_again(&self) {
        self.news.borrow_mut().extend(self.client.joined_rooms().iter().map(|r| r.room_id().to_string()));
        self.asked.set(true);
        self.wake.notify_one();
    }

    /// Start syncing again, after a while, unless it's signed out by then.
    async fn sync_again(&self) {
        tokio::time::sleep(RETRY).await;
        if self.state.get() != State::SignedOut {
            self.sync.start().await;
        }
    }
}

struct Service {
    bus: Bus,
    docs: BusDocs,
    secrets: Secrets,
    /// The folders of stores there were when it started, until they're tidied.
    left: RefCell<Vec<String>>,
    config: Config,
    /// By their `ChatAccount` documents. A signed-out account isn't here.
    accounts: RefCell<HashMap<String, Rc<Account>>>,
    /// Held while accounts come and go.
    changing: Mutex<()>,
    status_watchers: RefCell<Vec<u64>>,
    presence_watchers: RefCell<Vec<u64>>,
    /// Sign-ins and verifications under way, by request.
    streaming: RefCell<HashMap<u64, AbortHandle>>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn no_db(e: String) -> BusError {
    error(code::UNAVAILABLE, e)
}

impl Service {
    async fn status(&self) -> Result<ChatStatus, String> {
        let q = json!({"type": ACCOUNT, "where": {"service": KIND}, "limit": 1000});
        let mut accounts = Vec::new();
        for d in self.docs.query(query(q)).await? {
            let user = d.data.get("user").and_then(Value::as_str).unwrap_or("").to_owned();
            let live = self.accounts.borrow().get(&d.id).cloned();
            accounts.push(match live {
                Some(a) => AccountStatus {
                    account: d.id,
                    user,
                    state: a.state.get(),
                    message: a.message.borrow().clone(),
                    last_sync: a.last_sync.get(),
                    verified: verify::verified(&a.client),
                },
                None => AccountStatus {
                    account: d.id,
                    user,
                    state: State::SignedOut,
                    message: None,
                    last_sync: d.data.get("lastSync").and_then(Value::as_i64),
                    verified: None,
                },
            });
        }
        Ok(ChatStatus { service: KIND.into(), sign_in: SignInWith::Server, accounts })
    }

    async fn tell_status(&self) {
        let watchers = self.status_watchers.borrow().clone();
        if watchers.is_empty() {
            return;
        }
        let Ok(status) = self.status().await else { return };
        for id in watchers {
            if self.bus.stream(id, to_value(&status)).await.is_err() {
                self.status_watchers.borrow_mut().retain(|w| *w != id);
            }
        }
    }

    async fn tell_presence(&self, e: PresenceEvent) {
        let watchers = self.presence_watchers.borrow().clone();
        for id in watchers {
            if self.bus.stream(id, to_value(&e)).await.is_err() {
                self.presence_watchers.borrow_mut().retain(|w| *w != id);
            }
        }
    }

    /// Change account `id`'s document, writing only what differs.
    async fn note(&self, id: &str, fields: Value) -> Result<(), String> {
        let q = json!({"type": ACCOUNT, "where": {"$id": [id]}, "limit": 1});
        let Some(d) = self.docs.query(query(q)).await?.pop() else { return Ok(()) };
        let p = changes(&d.data, patch(fields));
        if !p.is_empty() {
            self.docs.update(id, p).await?;
        }
        Ok(())
    }

    /// Say what account `id` is doing, in its document and to whoever watches.
    async fn doing(&self, id: &str, state: State, message: Option<String>) {
        let Some(a) = self.accounts.borrow().get(id).cloned() else { return };
        if a.state.get() == state && *a.message.borrow() == message {
            return;
        }
        a.state.set(state);
        *a.message.borrow_mut() = message.clone();
        let mut fields = json!({
            "syncing": (state == State::Syncing).then_some(true),
            "error": message.map(|m| cut(&m, 1024)),
            "signedOut": (state == State::SignedOut).then_some(true),
        });
        if state == State::Idle {
            a.last_sync.set(Some(now_ms()));
            fields["lastSync"] = now_ms().into();
        }
        if let Err(e) = self.note(id, fields).await {
            log::warn!("chatd-matrix: couldn't note what {id} is doing: {e}");
        }
        self.tell_status().await;
    }

    /// The server ended `a`'s sign-in: the user has to sign in again.
    async fn ended(&self, id: &str, a: &Account) {
        if a.state.get() != State::SignedOut {
            log::warn!("chatd-matrix: the server ended an account's sign-in");
            self.doing(id, State::SignedOut, None).await;
            a.sync.stop().await;
        }
    }

    /// Sign in every account whose sign-in was kept.
    async fn restore(self: &Rc<Self>) -> Result<(), String> {
        let _changing = self.changing.lock().await;
        let names = self.secrets.list().await?;
        let mut folders = HashSet::new();
        for name in names {
            let Some(kept) = self.secrets.get(&name).await? else { continue };
            let Ok(saved) = serde_json::from_str::<Saved>(&kept) else {
                log::warn!("chatd-matrix: a sign-in is kept oddly");
                continue;
            };
            folders.insert(saved.folder.clone());
            if self.accounts.borrow().values().any(|a| a.secret == name) {
                continue;
            }
            match signin::restore(&saved, &self.config.state).await {
                Ok(client) => self.start(client, saved, name).await?,
                Err(e) => log::warn!("chatd-matrix: an account can't be signed in again: {e}"),
            }
        }
        self.tidy(&folders);
        self.tell_status().await;
        Ok(())
    }

    /// Remove stores left from before that no sign-in goes with: of one that never
    /// finished, say. Newer ones may be of a sign-in that's going on.
    fn tidy(&self, folders: &HashSet<String>) {
        for name in self.left.take() {
            if !folders.contains(&name) {
                let _ = std::fs::remove_dir_all(self.config.state.join(name));
            }
        }
    }

    /// Follow `client`'s account from now on.
    async fn start(self: &Rc<Self>, client: Client, saved: Saved, secret: String) -> Result<(), String> {
        let user = client.user_id().ok_or("the sign-in names nobody")?.to_owned();
        let q = json!({"type": ACCOUNT, "where": {"service": KIND, "user": user.as_str()}, "limit": 1});
        let found = self.docs.query(query(q)).await?.pop();
        let mut name = user.localpart().to_owned();
        let id = match found {
            Some(d) => {
                if let Some(known) = d.data.get("name").and_then(Value::as_str) {
                    name = known.to_owned();
                }
                d.id
            }
            None => {
                let d =
                    json!({"service": KIND, "user": user.as_str(), "server": saved.server, "syncing": true});
                self.docs.create(ACCOUNT, patch(d)).await?.id
            }
        };
        self.note(&id, json!({"server": saved.server, "signedOut": null, "error": null, "syncing": true}))
            .await?;
        // From before it asks the server anything, so that no new token is missed.
        let changes = client.subscribe_to_session_changes();
        let sync = SyncService::builder(client.clone())
            .with_offline_mode()
            .with_room_list_timeline_limit(TIMELINE)
            .build()
            .await
            .map_err(|e| e.to_string())?;
        let engine = Engine::new(
            BusDocs { bus: self.bus.clone() },
            MatrixNet { client: client.clone() },
            id.clone(),
            Person { id: user.to_string(), name },
            self.config.worker.clone(),
        );
        engine.load().await?;
        let account = Rc::new(Account {
            user: user.to_string(),
            client,
            sync,
            engine,
            secret,
            saved: RefCell::new(saved),
            state: Cell::new(State::Syncing),
            message: RefCell::new(None),
            last_sync: Cell::new(None),
            news: RefCell::default(),
            asked: Cell::new(true),
            wake: Notify::new(),
            comparing: RefCell::default(),
            tasks: RefCell::default(),
        });
        self.accounts.borrow_mut().insert(id.clone(), account.clone());
        let tasks = [
            spawn_local(work(account.clone())),
            spawn_local(listen(account.clone())),
            spawn_local(watch_sync(self.clone(), id.clone(), account.clone())),
            spawn_local(keep_session(self.clone(), id.clone(), account.clone(), changes)),
            spawn_local(watch_verified(self.clone(), account.clone())),
            spawn_local(watch_typing(self.clone(), account.clone())),
            spawn_local(learn_name(self.clone(), id, account.clone())),
        ];
        *account.tasks.borrow_mut() = tasks.iter().map(|t| t.abort_handle()).collect();
        account.look_again();
        account.sync.start().await;
        Ok(())
    }

    /// Stop following account `id` and forget its sign-in and its stores. `tell` has the
    /// server forget this device too.
    async fn stop(&self, id: &str, tell: bool) -> Result<(), BusError> {
        let Some(a) = self.accounts.borrow().get(id).cloned() else { return Ok(()) };
        self.secrets
            .delete(&a.secret)
            .await
            .map_err(|e| error(code::UNAVAILABLE, format!("couldn't forget the sign-in: {e}")))?;
        self.accounts.borrow_mut().remove(id);
        for t in a.tasks.borrow_mut().drain(..) {
            t.abort();
        }
        a.sync.stop().await;
        if tell && let Ok(Err(e)) = tokio::time::timeout(RETRY, a.client.logout()).await {
            log::info!("chatd-matrix: the server wasn't told of a sign-out: {e}");
        }
        let folder = self.config.state.join(&a.saved.borrow().folder);
        if let Err(e) = std::fs::remove_dir_all(&folder) {
            log::warn!("chatd-matrix: {}: {e}", folder.display());
        }
        Ok(())
    }

    async fn sign_in(self: &Rc<Self>, p: SignInParams, stream: Option<u64>) -> Result<Value, BusError> {
        let long = p.user.len() > 256
            || p.server.as_ref().is_some_and(|s| s.len() > 2048)
            || p.password.as_ref().is_some_and(|s| s.len() > 4096);
        if long {
            return Err(error(bus_code::BAD_REQUEST, "a server, and a user name and a password if it asks"));
        }
        let say = stream.map(|id| {
            let bus = self.bus.clone();
            move |e: SignInEvent| {
                let bus = bus.clone();
                async move { _ = bus.stream(id, to_value(e)).await }
            }
        });
        let (client, saved) = signin::sign_in(&p, &self.config.state, say).await?;
        // From here on it's signed in, whether or not anyone still listens.
        if let Some(id) = stream {
            self.streaming.borrow_mut().remove(&id);
        }
        let _changing = self.changing.lock().await;
        let user = client.user_id().map(ToString::to_string).unwrap_or_default();
        let before = self.accounts.borrow().iter().find(|(_, a)| a.user == user).map(|(id, _)| id.clone());
        if let Some(id) = before {
            self.stop(&id, true).await?;
        }
        let secret = format!("account/{}", saved.folder);
        let kept = serde_json::to_string(&saved).expect("a sign-in is JSON");
        self.secrets
            .put(&secret, &kept)
            .await
            .map_err(|e| error(code::UNAVAILABLE, format!("couldn't keep the sign-in: {e}")))?;
        self.start(client, saved, secret).await.map_err(no_db)?;
        self.tell_status().await;
        Ok(to_value(self.status().await.map_err(no_db)?))
    }

    fn signed_in(&self, account: &str) -> Result<Rc<Account>, BusError> {
        let found = self.accounts.borrow().get(account).cloned();
        found.ok_or_else(|| error(code::NOT_FOUND, "no such chat account is signed in"))
    }

    /// Verify this device from another one, over the stream `id`.
    async fn verify(&self, p: AccountParams, id: u64) -> Result<Value, BusError> {
        let a = self.signed_in(&p.account)?;
        let say = async |e: VerifyEvent| _ = self.bus.stream(id, to_value(e)).await;
        let done = verify::verify(&a.client, say, &a.comparing).await;
        a.comparing.take();
        done.map(|()| Value::Null)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::STATUS => Ok(to_value(self.status().await.map_err(no_db)?)),
            method::VERIFY_ANSWER => {
                let p: VerifyAnswerParams = parse(params)?;
                let sas = self.signed_in(&p.account)?.comparing.borrow().clone();
                let sas = sas.ok_or_else(|| error(code::NOT_FOUND, "nothing is being compared"))?;
                verify::answer(sas, p.same).await?;
                Ok(Value::Null)
            }
            method::RECOVER => {
                let p: RecoverParams = parse(params)?;
                if p.key.len() > 1024 {
                    return Err(error(bus_code::BAD_REQUEST, "a recovery key"));
                }
                verify::recover(&self.signed_in(&p.account)?.client, &p.key).await?;
                Ok(Value::Null)
            }
            method::SIGN_OUT => {
                let AccountParams { account } = parse(params)?;
                let _changing = self.changing.lock().await;
                let status = self.status().await.map_err(no_db)?;
                if !status.accounts.iter().any(|a| a.account == account) {
                    return Err(error(code::NOT_FOUND, "no such chat account"));
                }
                self.stop(&account, true).await?;
                let fields = json!({"signedOut": true, "syncing": null, "error": null});
                self.note(&account, fields).await.map_err(no_db)?;
                self.tell_status().await;
                Ok(Value::Null)
            }
            method::SYNC => {
                let accounts: Vec<_> = self.accounts.borrow().values().cloned().collect();
                if accounts.is_empty() {
                    return Err(error(code::NOT_SIGNED_IN, "no chat account is signed in"));
                }
                for a in accounts {
                    a.look_again();
                    a.sync.start().await;
                }
                Ok(Value::Null)
            }
            method::TYPING => {
                let p: TypingParams = parse(params)?;
                let accounts: Vec<_> = self.accounts.borrow().values().cloned().collect();
                let found = accounts.iter().find_map(|a| {
                    a.client.get_room(&RoomId::parse(a.engine.room_of(&p.conversation)?).ok()?)
                });
                let room = found.ok_or_else(|| error(code::NOT_FOUND, "no such conversation"))?;
                // Whether it was told makes no difference to anyone.
                let _ = room.typing_notice(p.typing).await;
                Ok(Value::Null)
            }
            other => Err(error(bus_code::BAD_REQUEST, format!("chat has no method {other:?}"))),
        }
    }
}

/// Bring the account's documents up to date, and tell the network what apps changed,
/// whenever there's something to do.
async fn work(a: Rc<Account>) {
    let mut again = false;
    loop {
        if again {
            let _ = tokio::time::timeout(RETRY, a.wake.notified()).await;
            a.asked.set(true);
        } else {
            a.wake.notified().await;
        }
        tokio::time::sleep(GATHER).await;
        again = false;
        if a.asked.replace(false) {
            for done in [a.engine.send_outbox().await, a.engine.push().await] {
                again |= done.unwrap_or_else(|e| {
                    log::info!("chatd-matrix: what an app changed waits: {e}");
                    true
                });
            }
        }
        let news: Vec<String> = a.news.borrow_mut().drain().collect();
        for room in news {
            if let Err(e) = a.engine.refresh(&room).await {
                log::info!("chatd-matrix: a room's news waits: {e}");
                a.news.borrow_mut().insert(room);
                again = true;
            }
        }
    }
}

/// Hear which rooms have news: messages, and anything else about them.
async fn listen(a: Rc<Account>) {
    let Some(cache) = a.client.event_cache() else { return };
    let mut messages = cache.subscribe_to_room_generic_updates();
    let mut rooms = a.client.room_info_notable_update_receiver();
    loop {
        let room = tokio::select! {
            m = messages.recv() => m.map(|m| m.room_id),
            r = rooms.recv() => r.map(|r| r.room_id),
        };
        match room {
            Ok(room) => a.has_news(room.as_str()),
            // Too much came at once to say what it was.
            Err(RecvError::Lagged(_)) => a.look_again(),
            Err(RecvError::Closed) => return,
        }
    }
}

/// Say how syncing goes, and start it again when it stops.
async fn watch_sync(s: Rc<Service>, id: String, a: Rc<Account>) {
    let mut states = a.sync.state();
    let list = a.sync.room_list_service();
    let mut lists = list.state();
    loop {
        use matrix_sdk_ui::room_list_service::State as List;
        match states.get() {
            SyncState::Running if matches!(lists.get(), List::Running) => {
                if a.state.get() != State::Idle {
                    a.look_again();
                }
                s.doing(&id, State::Idle, None).await;
            }
            SyncState::Offline => {
                s.doing(&id, State::Error, Some("The server can't be reached.".into())).await;
            }
            SyncState::Error(e) => {
                log::warn!("chatd-matrix: syncing stopped: {e}");
                // The SDK says so too, but not every time.
                if signin::ended(&a.client).await {
                    s.ended(&id, &a).await;
                }
                if a.state.get() != State::SignedOut {
                    s.doing(&id, State::Error, Some(format!("Syncing stopped: {e}"))).await;
                }
                a.sync_again().await;
            }
            SyncState::Terminated => a.sync_again().await,
            _ => {}
        }
        tokio::select! {
            s = states.next() => if s.is_none() { return },
            l = lists.next() => if l.is_none() { return },
        }
    }
}

/// Keep the sign-in as its tokens change: the old ones stop working at once.
async fn keep_session(s: Rc<Service>, id: String, a: Rc<Account>, mut changes: Receiver<SessionChange>) {
    loop {
        let change = match changes.recv().await {
            Ok(change) => change,
            // Some were missed: the tokens it has now are the ones to keep.
            Err(RecvError::Lagged(_)) => SessionChange::TokensRefreshed,
            Err(RecvError::Closed) => return,
        };
        match change {
            SessionChange::TokensRefreshed => {
                let Some(session) = signin::session_of(&a.client) else { continue };
                a.saved.borrow_mut().session = session;
                let kept = serde_json::to_string(&*a.saved.borrow()).expect("a sign-in is JSON");
                while let Err(e) = s.secrets.put(&a.secret, &kept).await {
                    log::warn!("chatd-matrix: couldn't keep the sign-in's new tokens: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
            SessionChange::UnknownToken(_) => s.ended(&id, &a).await,
        }
    }
}

/// Say when the device is verified, or no longer is.
async fn watch_verified(s: Rc<Service>, a: Rc<Account>) {
    let mut states = a.client.encryption().verification_state();
    while states.next().await.is_some() {
        s.tell_status().await;
        // Keys may have come for messages that couldn't be read.
        a.look_again();
    }
}

/// Pass on who is typing.
async fn watch_typing(s: Rc<Service>, a: Rc<Account>) {
    let events = a.client.observe_events::<SyncTypingEvent, Room>();
    let mut events = events.subscribe();
    while let Some((event, room)) = events.next().await {
        let Some(conversation) = a.engine.convo_of(room.room_id().as_str()) else { continue };
        let mut users = Vec::new();
        for user in event.content.user_ids.iter().filter(|u| **u != a.user).take(20) {
            let name = match room.get_member_no_sync(user).await {
                Ok(Some(m)) => m.name().to_owned(),
                _ => user.localpart().to_owned(),
            };
            users.push(cut(&name, 256));
        }
        s.tell_presence(PresenceEvent::Typing(Typing { conversation, users })).await;
    }
}

/// Ask the server the account's display name.
async fn learn_name(s: Rc<Service>, id: String, a: Rc<Account>) {
    if let Ok(name) = a.client.account().get_display_name().await {
        let _ = s.note(&id, json!({"name": name.map(|n| cut(&n, 256))})).await;
    }
}

/// Wake every account whenever the documents `q` finds change.
async fn follow(s: Rc<Service>, q: Value) {
    live::follow(&s.bus, q, |_| {
        for a in s.accounts.borrow().values() {
            a.asked.set(true);
            a.wake.notify_one();
        }
        std::ops::ControlFlow::Continue(())
    })
    .await;
}

/// The folders of stores in `state`.
fn stores(state: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(state).into_iter().flatten().flatten();
    let names = entries.map(|e| e.file_name().to_string_lossy().into_owned());
    names.filter(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit())).collect()
}

/// Serve on `bus`, which must already have claimed `chat-matrix`, until it closes. Call it
/// inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Bus, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    bus_client::paths::private_dir(&config.state)?;
    wait_for_service(&bus, "chatd-matrix", db::SERVICE).await?;
    let service = Rc::new(Service {
        bus: bus.clone(),
        docs: BusDocs { bus: bus.clone() },
        secrets: Secrets(bus.clone()),
        left: RefCell::new(stores(&config.state)),
        config,
        accounts: RefCell::default(),
        changing: Mutex::new(()),
        status_watchers: RefCell::default(),
        presence_watchers: RefCell::default(),
        streaming: RefCell::default(),
    });
    let s = service.clone();
    let restoring = spawn_local(async move {
        while let Err(e) = s.restore().await {
            log::info!("chatd-matrix: signing in again waits: {e}");
            tokio::time::sleep(RETRY).await;
        }
    });
    let outbox = json!({"type": MESSAGE, "where": {"outbox": true}, "limit": 1000, "fields": ["sendError"]});
    let changed = json!({"type": MESSAGE, "where": {"pending": true}, "limit": 1000, "fields": ["pending"]});
    let read =
        json!({"type": CONVERSATION, "where": {"pending": true}, "limit": 1000, "fields": ["pending"]});
    let following = [outbox, changed, read].map(|q| spawn_local(follow(service.clone(), q)));

    while let Some(incoming) = requests.next().await {
        let s = service.clone();
        match incoming {
            // The server doesn't say who is around: only who types.
            Incoming::Request { id, method, stream: true, .. } if method == method::PRESENCE => {
                s.presence_watchers.borrow_mut().push(id);
            }
            Incoming::Request { id, method, stream: true, .. } if method == method::WATCH => {
                spawn_local(async move {
                    s.status_watchers.borrow_mut().push(id);
                    let _ = match s.status().await {
                        Ok(status) => s.bus.stream(id, to_value(status)).await,
                        Err(e) => s.bus.respond(id, Err(no_db(e))).await,
                    };
                });
            }
            Incoming::Request { id, method, params, stream: true, .. } if method == method::VERIFY => {
                let task = spawn_local(async move {
                    let answer = match parse(params) {
                        Ok(p) => s.verify(p, id).await,
                        Err(e) => Err(e),
                    };
                    s.streaming.borrow_mut().remove(&id);
                    let _ = s.bus.respond(id, answer).await;
                });
                service.streaming.borrow_mut().insert(id, task.abort_handle());
            }
            Incoming::Request { id, method, .. }
                if [method::WATCH, method::PRESENCE, method::VERIFY].contains(&method.as_str()) =>
            {
                let e = error(bus_code::BAD_REQUEST, format!("{method} must be sent as a streamed request"));
                let _ = bus.respond(id, Err(e)).await;
            }
            Incoming::Request { id, method, params, stream, .. } if method == method::SIGN_IN => {
                let task = spawn_local(async move {
                    let answer = match parse(params) {
                        Ok(p) => s.sign_in(p, stream.then_some(id)).await,
                        Err(e) => Err(e),
                    };
                    s.streaming.borrow_mut().remove(&id);
                    let _ = s.bus.respond(id, answer).await;
                });
                service.streaming.borrow_mut().insert(id, task.abort_handle());
            }
            Incoming::Request { id, method, params, .. } => {
                spawn_local(async move {
                    let answer = s.call(&method, params).await;
                    let _ = s.bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => {
                s.status_watchers.borrow_mut().retain(|w| *w != id);
                s.presence_watchers.borrow_mut().retain(|w| *w != id);
                if let Some(task) = s.streaming.borrow_mut().remove(&id) {
                    task.abort();
                }
            }
        }
    }
    restoring.abort();
    following.iter().for_each(|f| f.abort());
    let accounts: Vec<_> = service.accounts.borrow_mut().drain().map(|(_, a)| a).collect();
    for a in accounts {
        a.tasks.borrow_mut().drain(..).for_each(|t| t.abort());
        a.sync.stop().await;
    }
    Ok(())
}
