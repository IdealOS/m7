//! The `jellyfin` service: keeps a Jellyfin server's video library as documents
//! (see `protocol::jellyfin`), so the Videos app needs only the database.
//!
//! Signing in ([`method::LOGIN`]) checks the address is a Jellyfin server, signs
//! in with the user and password, and keeps the access token (never the
//! password) in secretsd, with the id this device signs in as, which stays
//! the same from one sign-in to the next so the server lists it once. Then
//! [`sync`] runs: when signed in, every [`SYNC_SECS`], and when asked. One sync
//! runs at a time, on this thread in a local task set. Signing out stops a sync
//! that's running, tells the server, and deletes the documents.

pub mod api;
pub mod docs;
pub mod fake;
pub mod sync;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bus_client::service::{error, parse, to_value};
use bus_client::{CallError, Client, Incoming};
use protocol::BusError;
use protocol::Sender;
use protocol::audio::SoundParams;
use protocol::bus::code as bus_code;
use protocol::db::{Doc, Query};
use protocol::jellyfin::{
    DescribeParams, ITEM_TYPE, Live, LoginParams, PlayParams, PlayResult, ProgressParams, RedeemParams,
    RedeemResult, SERVER_TYPE, SYNC_SECS, Status, TICKET_SECS, code, method,
};
use protocol::progress::Progress;
use protocol::secrets;
use protocol::video::{self, Decodes, VideoInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, Notify, watch};

use crate::api::{Api, Convert, Report, Session};
use crate::docs::{BusDocs, Docs};
use crate::sync::{Stop, blocking};

/// The secret holding the sign-in: a [`Kept`] as JSON.
pub const SESSION_SECRET: &str = "session";
/// The secret holding the id this device signs in as.
pub const DEVICE_SECRET: &str = "device";

/// How long videod gets to say what it decodes, before a film is played.
const ASK_VIDEOD: Duration = Duration::from_secs(3);

/// What's kept of a sign-in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub address: String,
    pub token: String,
    pub user_id: String,
    pub user: String,
    pub device_id: String,
    #[serde(default)]
    pub server_name: String,
}

impl Kept {
    fn session(&self) -> Session {
        Session {
            address: self.address.clone(),
            token: self.token.clone(),
            user_id: self.user_id.clone(),
            device_id: self.device_id.clone(),
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// The session the server gave for playing, or one made up.
fn play_session(given: Option<String>) -> String {
    given.unwrap_or_else(|| uuid::Uuid::now_v7().simple().to_string())
}

/// A ticket from `play`, until videod redeems it.
struct Ticket {
    url: String,
    /// The sound converted, when the file's can't be played.
    sound: Option<SoundParams>,
    /// The picture converted too.
    live: Option<Live>,
    until: Instant,
}

/// An item being played, for telling the server.
struct Playing {
    media_source: String,
    play_session: String,
    /// The server converts its sound, or its picture.
    converted: bool,
    audio: Option<i64>,
    subtitle: Option<i64>,
    /// The server has been told it started.
    started: bool,
}

struct Shared {
    bus: Client,
    tickets: RefCell<HashMap<String, Ticket>>,
    playing: RefCell<HashMap<String, Playing>>,
    docs: BusDocs,
    api: Arc<dyn Api>,
    kept: RefCell<Option<Kept>>,
    /// Counts sign-ins and sign-outs: a sync started under another stops.
    generation: Cell<u64>,
    /// Held by a sync, and by signing in and out, so they take turns.
    busy: Mutex<()>,
    /// Sync now.
    wake: Notify,
    syncing: Cell<bool>,
    last_sync: Cell<Option<i64>>,
    error: RefCell<Option<String>>,
    /// How far the sync under way has got, in libraries.
    progress: RefCell<Option<Progress>>,
    /// Pinged whenever the status changes, for `watch`, with the sync's
    /// progress (for the Activity Monitor).
    changed: watch::Sender<Option<Progress>>,
}

fn bus_error(e: CallError) -> BusError {
    match e {
        CallError::Bus(e) => e,
        CallError::Disconnected => error(code::UNREACHABLE, "the bus closed the connection"),
    }
}

fn api_error(e: api::Error) -> BusError {
    match e {
        api::Error::Denied => error(code::DENIED, "The server turned down that user name and password."),
        api::Error::Unreachable(why) => error(code::UNREACHABLE, why),
    }
}

impl Shared {
    fn status(&self) -> Status {
        let kept = self.kept.borrow();
        Status {
            signed_in: kept.is_some(),
            address: kept.as_ref().map(|k| k.address.clone()),
            server_name: kept.as_ref().map(|k| k.server_name.clone()).filter(|n| !n.is_empty()),
            user: kept.as_ref().map(|k| k.user.clone()),
            syncing: self.syncing.get(),
            last_sync: self.last_sync.get(),
            error: self.error.borrow().clone(),
            progress: self.progress.borrow().clone(),
        }
    }

    /// The status changed: tell `watch`ers.
    fn tell(&self) {
        self.changed.send_replace(self.progress.borrow().clone());
    }

    /// `watch` for stream `id`: the status now, then as it changes (at most
    /// every 100 ms), until the requester goes.
    async fn watch(&self, id: u64) {
        let mut changes = self.changed.subscribe();
        loop {
            changes.borrow_and_update();
            if self.bus.stream(id, to_value(self.status())).await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            if changes.changed().await.is_err() {
                break;
            }
        }
    }

    async fn secret(&self, name: &str) -> Result<Option<String>, BusError> {
        match self.bus.request(secrets::SERVICE, secrets::method::GET, json!({"name": name})).await {
            Ok(v) => Ok(v.get("value").and_then(Value::as_str).map(str::to_owned)),
            Err(CallError::Bus(e)) if e.code == "not_found" => Ok(None),
            Err(e) => Err(bus_error(e)),
        }
    }

    async fn put_secret(&self, name: &str, value: &str) -> Result<(), BusError> {
        let put = json!({"name": name, "value": value});
        self.bus.request(secrets::SERVICE, secrets::method::PUT, put).await.map(|_| ()).map_err(bus_error)
    }

    /// The sign-in kept from before, if any.
    async fn load(&self) -> Result<(), BusError> {
        if let Some(json) = self.secret(SESSION_SECRET).await? {
            match serde_json::from_str::<Kept>(&json) {
                Ok(k) => *self.kept.borrow_mut() = Some(k),
                Err(e) => log::warn!("jellyfind: the kept sign-in can't be read ({e}), so it's signed out"),
            }
        }
        Ok(())
    }

    /// The id this device signs in as, made the first time.
    async fn device_id(&self) -> Result<String, BusError> {
        if let Some(id) = self.secret(DEVICE_SECRET).await?.filter(|id| !id.is_empty()) {
            return Ok(id);
        }
        let id = uuid::Uuid::now_v7().simple().to_string();
        self.put_secret(DEVICE_SECRET, &id).await?;
        Ok(id)
    }

    /// The `JellyfinServer` document, if there is one; any more are deleted.
    async fn server_doc(&self) -> Result<Option<Doc>, String> {
        let mut docs = self.docs.query(Query::all(SERVER_TYPE)).await?.into_iter();
        let first = docs.next();
        for extra in docs {
            self.docs.delete(&extra.id).await?;
        }
        Ok(first)
    }

    /// Change the `JellyfinServer` document by `patch`, making it if there's none.
    async fn note(&self, patch: Value) -> Result<(), String> {
        self.tell();
        let Value::Object(patch) = patch else { return Ok(()) };
        match self.server_doc().await? {
            Some(d) => self.docs.update(&d.id, patch).await.map(|_| ()),
            None => {
                let Some(k) = self.kept.borrow().clone() else { return Ok(()) };
                let mut data = Map::new();
                data.insert("address".into(), json!(k.address));
                data.insert("user".into(), json!(k.user));
                if !k.server_name.is_empty() {
                    data.insert("serverName".into(), json!(k.server_name));
                }
                for (key, v) in patch {
                    if !v.is_null() {
                        data.insert(key, v);
                    }
                }
                self.docs.create(SERVER_TYPE, data).await.map(|_| ())
            }
        }
    }

    /// Delete every document jellyfind keeps.
    async fn clear(&self) -> Result<(), String> {
        for d in sync::all_items(&self.docs).await? {
            self.docs.delete(&d.id).await?;
        }
        while let Some(d) = self.server_doc().await? {
            self.docs.delete(&d.id).await?;
        }
        Ok(())
    }

    async fn login(&self, p: LoginParams) -> Result<Status, BusError> {
        let Some(address) = api::address(&p.address) else {
            return Err(error(bus_code::BAD_REQUEST, "That isn't a server address."));
        };
        if p.user.trim().is_empty() {
            return Err(error(bus_code::BAD_REQUEST, "Type the user name you use on the server."));
        }
        let device_id = self.device_id().await?;
        let (a, at) = (self.api.clone(), address.clone());
        let server_name = blocking(move || a.server_name(&at)).await.map_err(api_error)?;
        let (a, at, user, password, dev) =
            (self.api.clone(), address.clone(), p.user.trim().to_owned(), p.password, device_id.clone());
        let auth = blocking(move || a.authenticate(&at, &user, &password, &dev)).await.map_err(api_error)?;
        let kept = Kept {
            address,
            token: auth.token,
            user_id: auth.user_id,
            user: auth.user_name,
            device_id,
            server_name,
        };
        // Stop a sync under the last sign-in, and wait for it.
        self.generation.set(self.generation.get() + 1);
        let _busy = self.busy.lock().await;
        let before = self.kept.borrow().clone();
        if let Some(old) = &before
            && (old.address != kept.address || old.user_id != kept.user_id)
        {
            let (a, s) = (self.api.clone(), old.session());
            let _ = blocking(move || a.logout(&s)).await;
            self.clear().await.map_err(|e| error(code::UNREACHABLE, e))?;
        }
        let json = serde_json::to_string(&kept).expect("a sign-in as JSON");
        self.put_secret(SESSION_SECRET, &json).await?;
        log::info!("jellyfind: signed in to {} as {}", kept.server_name, kept.user);
        *self.kept.borrow_mut() = Some(kept.clone());
        *self.error.borrow_mut() = None;
        let server = json!({
            "address": kept.address, "user": kept.user, "serverName": kept.server_name, "error": null,
        });
        self.note(server).await.map_err(|e| error(code::UNREACHABLE, e))?;
        self.wake.notify_one();
        Ok(self.status())
    }

    async fn logout(&self) -> Result<Status, BusError> {
        self.generation.set(self.generation.get() + 1);
        let _busy = self.busy.lock().await;
        let taken = self.kept.borrow_mut().take();
        if let Some(k) = taken {
            // Tell the server, so the token stops working; signed out here either way.
            let (a, s) = (self.api.clone(), k.session());
            if let Err(e) = blocking(move || a.logout(&s)).await {
                log::info!("jellyfind: the server didn't hear the sign-out: {e}");
            }
            log::info!("jellyfind: signed out of {}", k.server_name);
        }
        match self
            .bus
            .request(secrets::SERVICE, secrets::method::DELETE, json!({"name": SESSION_SECRET}))
            .await
        {
            Ok(_) => {}
            Err(CallError::Bus(e)) if e.code == "not_found" => {}
            Err(e) => return Err(bus_error(e)),
        }
        self.last_sync.set(None);
        *self.error.borrow_mut() = None;
        self.tickets.borrow_mut().clear();
        self.playing.borrow_mut().clear();
        self.clear().await.map_err(|e| error(code::UNREACHABLE, e))?;
        Ok(self.status())
    }

    /// The item `jid`'s document.
    async fn item(&self, jid: &str) -> Result<Option<Doc>, BusError> {
        let mut q = Query::all(ITEM_TYPE);
        q.filter.insert("jid".into(), json!(jid));
        q.limit = Some(1);
        let docs = self.docs.query(q).await.map_err(|e| error(code::UNREACHABLE, e))?;
        Ok(docs.into_iter().next())
    }

    fn kept(&self) -> Result<Kept, BusError> {
        self.kept
            .borrow()
            .clone()
            .ok_or_else(|| error(code::SIGNED_OUT, "Not signed in to a Jellyfin server."))
    }

    /// `play`: a ticket for videod to open item `p.item` with.
    async fn play(&self, p: PlayParams) -> Result<PlayResult, BusError> {
        let kept = self.kept()?;
        let doc =
            self.item(&p.item).await?.ok_or_else(|| error(bus_code::BAD_REQUEST, "There's no such item."))?;
        let (a, s, id) = (self.api.clone(), kept.session(), p.item.clone());
        let info = blocking(move || a.playback_info(&s, &id)).await.map_err(api_error)?;
        let how = api::playable(&info, self.decodes().await, p.convert, p.audio, p.subtitle)
            .map_err(|why| error(code::NOT_PLAYABLE, why))?;
        let source = how.source;
        let start = p.start.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(0.0);
        let (url, play_session, live) = if how.convert {
            let c =
                Convert { media_source: source.id.clone(), audio: how.audio, subtitle: how.subtitle, start };
            let (url, session) = self.converted(&kept, &p.item, c).await?;
            (url, session, Some(Live { start, sound: how.audio.is_some() }))
        } else {
            let session = play_session(info.play_session_id.clone());
            (self.api.stream_url(&kept.session(), &p.item, &source.id, &session), session, None)
        };
        let sound = how.audio.filter(|_| how.convert_sound).map(|index| {
            // A session of its own beside a converted picture: the server stops every
            // conversion of a session when a seek has it start the picture over.
            let session = if live.is_some() { format!("{play_session}-sound") } else { play_session.clone() };
            let (url, start) = self.api.sound_url(&kept.session(), &p.item, &source.id, &session, index);
            // videod says where the sound starts: it reads the picture's stream.
            SoundParams { url, start, first: None }
        });
        let ticket = uuid::Uuid::now_v7().simple().to_string();
        let now = Instant::now();
        let converted = live.is_some();
        let sound_converted = sound.is_some().then(|| api::SOUND_CONVERTED.to_owned());
        self.playing.borrow_mut().insert(
            p.item.clone(),
            Playing {
                media_source: source.id.clone(),
                play_session,
                converted: converted || sound.is_some(),
                audio: how.audio,
                subtitle: how.subtitle,
                started: false,
            },
        );
        let mut tickets = self.tickets.borrow_mut();
        tickets.retain(|_, t| t.until > now);
        let until = now + Duration::from_secs(TICKET_SECS);
        tickets.insert(ticket.clone(), Ticket { url, sound, live, until });
        let position = doc.data.get("position").and_then(Value::as_f64).filter(|&p| p > 0.0);
        Ok(PlayResult {
            ticket,
            position,
            warning: None,
            audio_tracks: source.tracks("Audio"),
            subtitle_tracks: source.tracks("Subtitle"),
            audio: how.audio,
            subtitle: how.subtitle,
            converted,
            sound_converted,
        })
    }

    /// What this device's decoder takes, as videod says. The Pi 4's if it doesn't say; or if
    /// it has none, as converting wouldn't help and videod has the words for that.
    async fn decodes(&self) -> Decodes {
        let asked = self.bus.request(video::SERVICE, video::method::DECODES, Value::Null);
        let said = match tokio::time::timeout(ASK_VIDEOD, asked).await {
            Ok(Ok(v)) => serde_json::from_value(v).map_err(|e| e.to_string()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("no answer".into()),
        };
        match said {
            Ok(d) if d != Decodes::default() => d,
            Ok(_) => Decodes::PI_4,
            Err(e) => {
                log::warn!("jellyfind: videod didn't say what it decodes: {e}");
                Decodes::PI_4
            }
        }
    }

    /// `describe`: what the file `play` would play of item `p.item` holds.
    async fn describe(&self, p: DescribeParams) -> Result<VideoInfo, BusError> {
        let kept = self.kept()?;
        self.item(&p.item).await?.ok_or_else(|| error(bus_code::BAD_REQUEST, "There's no such item."))?;
        let (a, s) = (self.api.clone(), kept.session());
        let info = blocking(move || a.playback_info(&s, &p.item)).await.map_err(api_error)?;
        let how = api::playable(&info, self.decodes().await, false, None, None)
            .map_err(|why| error(code::NOT_PLAYABLE, why))?;
        Ok(how.source.describe())
    }

    /// Have the server convert `item` as `c` says: the playlist's address, and the
    /// session it's played in.
    async fn converted(&self, kept: &Kept, item: &str, c: Convert) -> Result<(String, String), BusError> {
        let (a, s, id) = (self.api.clone(), kept.session(), item.to_owned());
        let info = blocking(move || a.convert(&s, &id, &c)).await.map_err(api_error)?;
        let path = info.media_sources.iter().find_map(|m| m.transcoding_url.as_deref());
        match path.filter(|p| p.starts_with('/') && !p.starts_with("//")) {
            Some(path) => Ok((format!("{}{path}", kept.address), play_session(info.play_session_id))),
            None => {
                log::info!("jellyfind: the server won't convert an item: {:?}", info.error_code);
                let why = match info.error_code.as_deref() {
                    Some("NotAllowed") => "the server doesn't let this user have videos converted",
                    _ => "the server can't convert it",
                };
                Err(error(code::NOT_PLAYABLE, format!("This device can't play it as it is, and {why}.")))
            }
        }
    }

    /// `redeem`: the stream's address for a ticket, for videod alone.
    fn redeem(&self, from: Option<&Sender>, p: RedeemParams) -> Result<RedeemResult, BusError> {
        if !matches!(from, Some(Sender::Service(name)) if name == protocol::video::SERVICE) {
            return Err(error(bus_code::PERMISSION_DENIED, "tickets are redeemed by videod"));
        }
        match self.tickets.borrow_mut().remove(&p.ticket) {
            Some(t) if t.until > Instant::now() => {
                Ok(RedeemResult { url: t.url, sound: t.sound, live: t.live })
            }
            _ => Err(error(bus_code::BAD_REQUEST, "That ticket has run out: ask for another.")),
        }
    }

    /// `progress` and `stopped`: tell the server where playing is.
    async fn progress(&self, p: ProgressParams, stopped: bool) -> Result<(), BusError> {
        let kept = self.kept()?;
        let (what, body) = {
            let mut playing = self.playing.borrow_mut();
            let Some(pl) = playing.get_mut(&p.item) else {
                return Err(error(bus_code::BAD_REQUEST, "That item isn't playing."));
            };
            let body = json!({
                "ItemId": p.item,
                "MediaSourceId": pl.media_source,
                "PlaySessionId": pl.play_session,
                "PositionTicks": (p.position.max(0.0) * 10_000_000.0) as i64,
                "IsPaused": p.paused,
                // (The picture may still come as it is, and only the sound be converted.)
                "PlayMethod": if pl.converted { "Transcode" } else { "DirectPlay" },
                "AudioStreamIndex": pl.audio,
                "SubtitleStreamIndex": pl.subtitle,
                "CanSeek": true,
            });
            let what = if stopped {
                Report::Stopped
            } else if pl.started {
                Report::Progress
            } else {
                Report::Started
            };
            pl.started = true;
            if stopped {
                playing.remove(&p.item);
            }
            (what, body)
        };
        let (a, s) = (self.api.clone(), kept.session());
        // The server not hearing it doesn't stop the video: the next sync catches up.
        if let Err(e) = blocking(move || a.report(&s, what, &body)).await {
            log::info!("jellyfind: the server didn't hear where playing is: {e}");
        }
        if stopped && let Some(doc) = self.item(&p.item).await? {
            let runtime = doc.data.get("runtime").and_then(Value::as_f64);
            let mut patch = Map::new();
            if runtime.is_some_and(|r| r > 0.0 && p.position >= r * 0.9) {
                patch.insert("played".into(), json!(true));
                patch.insert("position".into(), Value::Null);
            } else if p.position > 0.0 {
                patch.insert("position".into(), json!((p.position * 1000.0).round() / 1000.0));
            }
            if !patch.is_empty() {
                self.docs.update(&doc.id, patch).await.map_err(|e| error(code::UNREACHABLE, e))?;
            }
            // The show has moved on: what's next up now?
            if doc.data.get("kind").and_then(Value::as_str) == Some("episode") {
                self.next_up_changed(&kept).await;
            }
        }
        Ok(())
    }

    /// Read what's next up again. A sync under way may have read it already, so
    /// another follows it instead.
    async fn next_up_changed(&self, kept: &Kept) {
        let Ok(_busy) = self.busy.try_lock() else {
            self.wake.notify_one();
            return;
        };
        if self.kept.borrow().as_ref() != Some(kept) {
            return;
        }
        if let Err(e) = sync::refresh_next_up(&self.docs, self.api.clone(), &kept.session()).await {
            log::info!("jellyfind: couldn't read what's next up: {e}");
        }
    }

    async fn handle(&self, from: Option<&Sender>, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::PLAY => self.play(parse(params)?).await.map(to_value),
            method::DESCRIBE => self.describe(parse(params)?).await.map(to_value),
            method::REDEEM => self.redeem(from, parse(params)?).map(to_value),
            method::PROGRESS => self.progress(parse(params)?, false).await.map(|()| Value::Null),
            method::STOPPED => self.progress(parse(params)?, true).await.map(|()| Value::Null),
            method::LOGIN => self.login(parse(params)?).await.map(to_value),
            method::LOGOUT => self.logout().await.map(to_value),
            method::SYNC => {
                if self.kept.borrow().is_none() {
                    return Err(error(code::SIGNED_OUT, "Not signed in to a Jellyfin server."));
                }
                self.wake.notify_one();
                Ok(to_value(self.status()))
            }
            method::STATUS => Ok(to_value(self.status())),
            other => Err(error(bus_code::BAD_REQUEST, format!("jellyfin has no method {other:?}"))),
        }
    }

    /// Sync now, if signed in.
    async fn run_sync(self: &Rc<Self>) {
        let _busy = self.busy.lock().await;
        let Some(kept) = self.kept.borrow().clone() else { return };
        let generation = self.generation.get();
        self.syncing.set(true);
        *self.progress.borrow_mut() = Some(Progress::items(0, None));
        self.tell();
        let _ = self.note(json!({"syncing": true})).await;
        let me = self.clone();
        let cancelled = move || me.generation.get() != generation;
        // Progress goes to `watch`ers, not into the document.
        let me = self.clone();
        let mut progress = move |done: u64, total: u64| {
            *me.progress.borrow_mut() = Some(Progress::items(done, Some(total)));
            me.tell();
        };
        let started = std::time::Instant::now();
        let result =
            sync::sync(&self.docs, self.api.clone(), &kept.session(), now_ms(), &cancelled, &mut progress)
                .await;
        self.syncing.set(false);
        *self.progress.borrow_mut() = None;
        self.tell();
        let outcome = match result {
            Ok(s) => {
                log::info!(
                    "jellyfind: synced in {:.1}s: {} new, {} changed, {} gone, {} posters",
                    started.elapsed().as_secs_f64(),
                    s.created,
                    s.changed,
                    s.deleted,
                    s.posters
                );
                self.last_sync.set(Some(now_ms()));
                *self.error.borrow_mut() = None;
                json!({"syncing": null, "progress": null, "lastSync": now_ms(), "error": null})
            }
            Err(Stop::Cancelled) => return,
            Err(e) => {
                let why = match &e {
                    Stop::Server(api::Error::Denied) => {
                        "The server no longer accepts this sign-in. Sign in again.".to_owned()
                    }
                    other => format!("Couldn't sync: {other}."),
                };
                log::info!("jellyfind: sync failed: {e}");
                *self.error.borrow_mut() = Some(why.clone());
                json!({"syncing": null, "progress": null, "error": why})
            }
        };
        if self.generation.get() == generation {
            let _ = self.note(outcome).await;
        }
    }
}

/// Serve on `bus`, which must already have claimed `jellyfin`, until it closes,
/// talking to servers with `api`. Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, api: Arc<dyn Api>) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let shared = Rc::new(Shared {
        bus: bus.clone(),
        tickets: RefCell::new(HashMap::new()),
        playing: RefCell::new(HashMap::new()),
        docs: BusDocs { bus: bus.clone() },
        api,
        kept: RefCell::new(None),
        generation: Cell::new(0),
        busy: Mutex::new(()),
        wake: Notify::new(),
        syncing: Cell::new(false),
        last_sync: Cell::new(None),
        error: RefCell::new(None),
        progress: RefCell::new(None),
        changed: watch::Sender::new(None),
    });
    let activity = bus_client::activity::follow(
        bus.clone(),
        protocol::jellyfin::SERVICE,
        "sync",
        shared.changed.subscribe(),
        |p: &Option<Progress>| {
            p.as_ref().map(|p| {
                bus_client::activity::Work::new(
                    "Syncing Jellyfin libraries",
                    Some(p.clone()).filter(|p| p.total.is_some()),
                )
            })
        },
    );
    let s = shared.clone();
    tokio::task::spawn_local(async move {
        // secretsd may still be starting.
        for _ in 0..30 {
            match s.load().await {
                Ok(()) => break,
                Err(e) => {
                    log::info!("jellyfind: can't read the kept sign-in yet: {}", e.message);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
        loop {
            s.run_sync().await;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(SYNC_SECS)) => {}
                _ = s.wake.notified() => {}
            }
        }
    });
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, from, method, params, stream, .. } = incoming {
            let s = shared.clone();
            if method == method::WATCH {
                tokio::task::spawn_local(async move {
                    if stream {
                        s.watch(id).await;
                    } else {
                        let e = error(bus_code::BAD_REQUEST, "watch must be sent as a streamed request");
                        let _ = s.bus.respond(id, Err(e)).await;
                    }
                });
                continue;
            }
            tokio::task::spawn_local(async move {
                let answer = s.handle(from.as_ref(), &method, params).await;
                let _ = s.bus.respond(id, answer).await;
            });
        }
    }
    activity.abort();
    Ok(())
}
