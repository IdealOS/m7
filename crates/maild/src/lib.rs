//! The `mail` service: keeps a Gmail account, and its Google contacts, in sync
//! as documents (see `protocol::mail`), whether any app is open or not.
//!
//! Apps need only the database: they read mail from it, and change it by
//! changing documents (an email's labels, marked `pending`; a new `Email` with
//! `outbox` set), which maild watches for and tells Gmail ([`sync::Engine::push`]).
//! Contacts and calendar events work the same way ([`contacts::Contacts`],
//! [`calendar::Calendar`]). What maild is doing is
//! in the `MailAccount` document too. Its own methods are
//! for tools and Settings: signing in and out, a sync now, and its status.
//!
//! One sync or push runs at a time: they share the [`sync::Engine`] behind a lock.
//! A sync runs when maild starts, every [`POLL_SECS`] seconds, and when asked; a
//! push as soon as an app changes something, and before each sync. Everything
//! runs on one thread, in a local task set.

pub mod calendar;
pub mod contacts;
pub mod docs;
pub mod fake;
pub mod gcal;
pub mod gmail;
pub mod google;
pub mod html;
pub mod ics;
pub mod login;
pub mod message;
pub mod people;
pub mod pictures;
pub mod sync;
pub mod tally;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use bus_client::{Client, Incoming};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::mail::{
    BackfillParams, ConnectParams, LOGIN_TIMEOUT_SECS, LoginParams, MailState, MailStatus,
    OpenAttachmentParams, POLL_SECS, PicturesParams, code, method,
};
use protocol::{db, import, secrets, session};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify, oneshot, watch};

use crate::calendar::Calendar;
use crate::contacts::Contacts;
use crate::docs::{BusDocs, Docs};
use crate::gcal::Calendars;
use crate::gmail::Gmail;
use crate::people::People;
use crate::sync::Engine;
use bus_client::service::{error, parse};

/// How long to keep asking secretsd for the tokens after startup, while it
/// isn't serving yet, and how long between asks.
const TOKENS_WAIT: Duration = Duration::from_secs(30);
const TOKENS_RETRY: Duration = Duration::from_millis(250);

/// Whether a bus error means the service isn't there (yet), or went.
fn not_there(e: &bus_client::CallError) -> bool {
    matches!(e.code(), bus_code::NO_SUCH_SERVICE | bus_code::TIMEOUT | bus_code::SERVICE_GONE)
}

/// What secretsd's answer to getting the tokens means.
#[derive(Debug)]
enum Tokens {
    /// An answer: the tokens, or None when there are none (signed out).
    Got(Option<ConnectParams>),
    /// secretsd isn't there (yet), or didn't answer in time: ask again.
    NotYet(String),
}

/// Ask secretsd for the tokens again until it answers (for up to
/// [`TOKENS_WAIT`]), and sign in with them if they're there and nothing has
/// signed in meanwhile.
async fn wait_for_tokens(shared: Rc<Shared>) {
    let deadline = std::time::Instant::now() + TOKENS_WAIT;
    loop {
        tokio::time::sleep(TOKENS_RETRY).await;
        match shared.tokens().await {
            Tokens::Got(Some(tokens)) if shared.engine().is_none() => {
                log::info!("maild: secretsd is ready: signing in");
                shared.use_gmail(shared.source.gmail(Some(&tokens))).await;
                shared.wake.notify_one();
                return;
            }
            Tokens::Got(_) => return,
            Tokens::NotYet(why) if std::time::Instant::now() >= deadline => {
                log::warn!("maild: no answer from secretsd ({why}): staying signed out");
                return;
            }
            Tokens::NotYet(_) => {}
        }
    }
}

fn read_tokens(answer: Result<Value, bus_client::CallError>) -> Tokens {
    match answer {
        Ok(v) => {
            Tokens::Got(v.get("value").and_then(Value::as_str).and_then(|t| serde_json::from_str(t).ok()))
        }
        Err(e) if not_there(&e) => Tokens::NotYet(e.to_string()),
        // `not_found`, and anything else secretsd itself says: no tokens.
        Err(e) => {
            if e.code() != "not_found" {
                log::warn!("maild: reading the tokens: {e}");
            }
            Tokens::Got(None)
        }
    }
}

/// How a sync ended (see [`Shared::run_sync`]).
#[derive(PartialEq)]
enum Synced {
    Done,
    /// It couldn't reach dbd, which isn't up.
    DbDown,
}

/// The secret holding the account's tokens: a [`ConnectParams`] as JSON.
pub const TOKENS_SECRET: &str = "gmail";

/// Where maild's Gmail comes from.
pub enum Source {
    /// A pretend account, always signed in (development and tests).
    Fake(Arc<fake::Fake>),
    /// Google, with the tokens `connect` stored.
    Google,
}

/// The account's mail, contacts and calendars.
type Account = (Arc<dyn Gmail>, Arc<dyn People>, Arc<dyn Calendars>);

impl Source {
    /// Gmail and contacts for `tokens` (ignored by a pretend account).
    fn gmail(&self, tokens: Option<&ConnectParams>) -> Option<Account> {
        match (self, tokens) {
            (Source::Fake(f), _) => Some((f.clone(), f.clone(), f.clone())),
            (Source::Google, None) => None,
            (Source::Google, Some(t)) => {
                let g = Arc::new(google::Google::new(t.clone()));
                Some((g.clone(), g.clone(), g))
            }
        }
    }
}

struct Shared {
    bus: Client,
    source: Source,
    engine: RefCell<Option<Rc<Engine<BusDocs>>>>,
    contacts: RefCell<Option<Rc<Contacts<BusDocs>>>>,
    calendar: RefCell<Option<Rc<Calendar<BusDocs>>>>,
    /// Held by a sync or a push, so one runs at a time.
    busy: Mutex<()>,
    status: watch::Sender<MailStatus>,
    /// Sync now.
    wake: Notify,
    /// An app changed mail: push now.
    push: Notify,
    /// The contacts have synced: fetch their photos.
    photos: Notify,
    watchers: RefCell<Vec<u64>>,
    /// How each email's pictures are coming, while they're fetched (or asked
    /// after with `pictures`): by Email id.
    pictures: RefCell<HashMap<String, pictures::Told>>,
    /// The OAuth client `login` signs in with when it's given none (`maild
    /// --client FILE`): its id and secret.
    client: Option<(String, String)>,
    /// Ends the `login` still waiting, if one is.
    login: RefCell<Option<oneshot::Sender<()>>>,
}

fn signed_out() -> MailStatus {
    MailStatus { state: MailState::SignedOut, account: None, message: None, last_sync: None, progress: None }
}

impl Shared {
    /// Where how email `id`'s pictures are coming is told.
    fn told(&self, id: &str) -> pictures::Told {
        self.pictures.borrow_mut().entry(id.to_owned()).or_insert_with(|| pictures::Told::new(None)).clone()
    }

    /// `pictures` for stream `id`: how email `p.email`'s pictures are coming,
    /// until they're written (at most every 100 ms).
    async fn follow_pictures_of(&self, id: u64, params: Value) -> Result<Value, BusError> {
        let p: PicturesParams = parse(params)?;
        let docs = BusDocs { bus: self.bus.clone() };
        let waiting = protocol::db::Query {
            limit: Some(500),
            fields: vec!["showWebImages".into()],
            ..pictures::waiting()
        };
        let still = docs
            .query(waiting)
            .await
            .map_err(|e| error(bus_code::SERVICE_GONE, e))?
            .iter()
            .any(|d| d.id == p.email);
        if !still {
            return Ok(json!({}));
        }
        let mut heard = self.told(&p.email).subscribe();
        loop {
            let now = heard.borrow_and_update().clone();
            if let Some(now) = now
                && self
                    .bus
                    .stream(id, bus_client::service::to_value(protocol::progress::Part::from(now)))
                    .await
                    .is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            if heard.changed().await.is_err() {
                break;
            }
        }
        Ok(json!({}))
    }

    /// The time: a pretend account's, or the real one.
    fn now(&self) -> i64 {
        match &self.source {
            Source::Fake(f) => f.now(),
            Source::Google => sync::now_ms(),
        }
    }

    fn engine(&self) -> Option<Rc<Engine<BusDocs>>> {
        self.engine.borrow().clone()
    }

    fn contacts(&self) -> Option<Rc<Contacts<BusDocs>>> {
        self.contacts.borrow().clone()
    }

    fn calendar(&self) -> Option<Rc<Calendar<BusDocs>>> {
        self.calendar.borrow().clone()
    }

    /// Use `account`, or with none be signed out.
    async fn use_gmail(&self, account: Option<Account>) {
        let calendar = account.as_ref().map(|(_, _, c)| {
            let cal = Calendar::new(BusDocs { bus: self.bus.clone() }, c.clone());
            Rc::new(match &self.source {
                Source::Fake(f) => {
                    let f = f.clone();
                    cal.with_clock(move || f.now())
                }
                Source::Google => cal,
            })
        });
        *self.calendar.borrow_mut() = calendar;
        let contacts = account.as_ref().map(|(_, p, _)| {
            let c = Contacts::new(BusDocs { bus: self.bus.clone() }, p.clone());
            Rc::new(match &self.source {
                Source::Fake(f) => {
                    let f = f.clone();
                    c.with_clock(move || f.now())
                }
                Source::Google => c,
            })
        });
        *self.contacts.borrow_mut() = contacts;
        let engine = account.map(|(g, _, _)| {
            let engine = Engine::new(BusDocs { bus: self.bus.clone() }, g);
            Rc::new(match &self.source {
                Source::Fake(f) => {
                    let f = f.clone();
                    engine.with_clock(move || f.now()).with_pace(Duration::ZERO)
                }
                Source::Google => engine,
            })
        });
        let connected = engine.is_some();
        *self.engine.borrow_mut() = engine;
        let docs = BusDocs { bus: self.bus.clone() };
        if connected {
            self.status.send_modify(|s| s.state = MailState::Syncing);
            let _ = sync::note(&docs, json!({"signedOut": null})).await;
            self.wake.notify_one();
        } else {
            self.status.send_replace(signed_out());
            let _ = sync::note(&docs, json!({"signedOut": true, "syncing": null, "progress": null})).await;
        }
    }

    /// Keep the tokens `p` in secretsd and sign in with them.
    async fn keep(&self, p: ConnectParams) -> Result<(), BusError> {
        let value = serde_json::to_string(&p).expect("serializes");
        self.secret(secrets::method::PUT, json!({"name": TOKENS_SECRET, "value": value}))
            .await
            .map_err(|e| error(bus_code::SERVICE_GONE, format!("couldn't keep the sign-in: {e}")))?;
        self.use_gmail(self.source.gmail(Some(&p))).await;
        Ok(())
    }

    /// `login`: sign in to Google in the Web app (see [`login`]), with the
    /// client in `p`, or maild's own, or the one kept from the last sign-in.
    async fn login(&self, p: LoginParams) -> Result<(), BusError> {
        if matches!(self.source, Source::Fake(_)) {
            return Ok(()); // a pretend account is always signed in
        }
        let kept = || async {
            match self.tokens().await {
                Tokens::Got(Some(t)) => Some((t.client_id, t.client_secret)),
                _ => None,
            }
        };
        let client = match (p.client_id, p.client_secret) {
            (Some(id), Some(secret)) if !id.is_empty() && !secret.is_empty() => Some((id, secret)),
            _ => match self.client.clone() {
                Some(c) => Some(c),
                None => kept().await,
            },
        };
        let Some((id, secret)) = client else {
            return Err(error(
                code::NO_CLIENT,
                "no Google OAuth client to sign in with: start maild with --client FILE, or connect once with osctl mail login",
            ));
        };
        let (stop, cancel) = oneshot::channel();
        if let Some(earlier) = self.login.borrow_mut().replace(stop) {
            let _ = earlier.send(());
        }
        let bus = self.bus.clone();
        let open = |url: String| async move {
            let params = json!({ "url": url });
            bus.request(protocol::session::SERVICE, protocol::session::method::OPEN_URL, params)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        let wait = Duration::from_secs(LOGIN_TIMEOUT_SECS);
        let signed_in = login::sign_in(id, secret, google::TOKEN_URL, wait, open, cancel).await;
        let tokens = signed_in.map_err(|e| {
            log::info!("maild: signing in didn't work: {e}");
            let c = match e {
                login::Failed::Rejected(_) => code::REJECTED,
                login::Failed::Unreachable(_) => code::UNREACHABLE,
                login::Failed::Abandoned(_) => code::ABANDONED,
            };
            error(c, e.to_string())
        })?;
        log::info!("maild: signed in on this device");
        self.keep(tokens).await
    }

    async fn secret(&self, method: &str, params: Value) -> Result<Value, String> {
        self.bus.request(secrets::SERVICE, method, params).await.map_err(|e| e.to_string())
    }

    /// Whether dbd is on the bus. If the bus itself won't say, as if it is:
    /// the sync's own error stands then.
    async fn db_up(&self) -> bool {
        bus_client::service::is_up(&self.bus, db::SERVICE).await.unwrap_or(true)
    }

    /// Wait until dbd is on the bus: maild has nothing to do without it.
    async fn wait_for_db(&self) {
        if let Err(e) = bus_client::service::wait_for_service(&self.bus, "maild", db::SERVICE).await {
            log::warn!("maild: {e}");
        }
    }

    /// Ask secretsd for the tokens kept there.
    async fn tokens(&self) -> Tokens {
        read_tokens(
            self.bus.request(secrets::SERVICE, secrets::method::GET, json!({"name": TOKENS_SECRET})).await,
        )
    }

    /// Tell Gmail what apps changed, then bring the documents up to date: the
    /// contacts and calendars first, which are quick, so a new account's show
    /// in a minute rather than after its first mail (2,000 emails, about 20
    /// minutes of Gmail's quota).
    /// [`Self::sync_once`], again each time it couldn't for want of dbd, once
    /// dbd is back.
    async fn run_sync(&self) {
        while self.sync_once().await == Synced::DbDown {
            self.wait_for_db().await;
        }
    }

    async fn sync_once(&self) -> Synced {
        let Some(engine) = self.engine() else { return Synced::Done };
        let _busy = self.busy.lock().await;
        self.status.send_modify(|s| s.state = MailState::Syncing);
        let pushed = engine.push().await;
        // The contacts: their own errors go in MailAccount.contacts.
        if let Some(contacts) = self.contacts() {
            let synced = match contacts.push().await {
                Ok(()) => contacts.sync().await,
                Err(e) => Err(e),
            };
            if let Err(e) = synced {
                log::info!("maild: contacts sync failed: {e}");
            }
            self.photos.notify_one();
        }
        // And the calendars, whose errors go in MailAccount.calendar.
        if let Some(calendar) = self.calendar() {
            let synced = match calendar.push().await {
                Ok(()) => calendar.sync().await.map(|_| ()),
                Err(e) => Err(e),
            };
            if let Err(e) = synced {
                log::info!("maild: calendar sync failed: {e}");
            }
        }
        if self.engine().is_none() {
            return Synced::Done; // signed out meanwhile
        }
        let progress = |p| self.status.send_modify(|s| s.progress = Some(p));
        let result = match pushed {
            Ok(()) => engine.sync(&progress).await,
            Err(e) => Err(e),
        };
        if self.engine().is_none() {
            return Synced::Done; // signed out meanwhile
        }
        // dbd not up yet (maild started first) isn't a failed sync: it's
        // tried again once dbd answers, still syncing meanwhile.
        if result.is_err() && !self.db_up().await {
            log::info!("maild: db isn't up; syncing once it is");
            self.status.send_modify(|s| s.progress = None);
            return Synced::DbDown;
        }
        // Then a step back through older mail, and how much is stored now.
        if result.is_ok() {
            if let Err(e) = engine.backfill().await {
                log::info!("maild: older mail waits: {e}");
            }
            if let Err(e) = engine.prune().await {
                log::info!("maild: removing old mail waits: {e}");
            }
            if let Err(e) = engine.read_old_invites().await {
                log::info!("maild: reading older invites waits: {e}");
            }
            let _ = engine.note_stored().await;
        }
        let problem = result.as_ref().err().map(|e| e.to_string());
        if let Some(why) = &problem {
            log::warn!("maild: sync failed: {why}");
        }
        let _ = engine.note(json!({"error": problem})).await;
        let now = self.now();
        self.status.send_modify(|s| {
            s.progress = None;
            match result {
                Ok(address) => {
                    s.state = MailState::Idle;
                    s.account = Some(address);
                    s.message = None;
                    s.last_sync = Some(now);
                }
                Err(e) => {
                    s.state = MailState::Error;
                    s.message = Some(e.to_string());
                }
            }
        });
        Synced::Done
    }

    /// Tell Google what apps changed. With no network it waits for the next sync.
    async fn run_push(&self) {
        let Some(engine) = self.engine() else { return };
        let _busy = self.busy.lock().await;
        if let Err(e) = engine.push().await {
            log::info!("maild: changes wait for Gmail: {e}");
        }
        if let Some(contacts) = self.contacts()
            && let Err(e) = contacts.push().await
        {
            log::info!("maild: contact changes wait for Google: {e}");
        }
        if let Some(calendar) = self.calendar()
            && let Err(e) = calendar.push().await
        {
            log::info!("maild: event changes wait for Google: {e}");
        }
    }

    async fn handle(&self, method: &str, params: Value) -> Result<Value, BusError> {
        let status = |s: &Shared| serde_json::to_value(s.status.borrow().clone()).expect("serializes");
        match method {
            method::STATUS => Ok(status(self)),
            method::CONNECT => {
                let p: ConnectParams = parse(params)?;
                if [&p.client_id, &p.client_secret, &p.refresh_token]
                    .iter()
                    .any(|s| s.is_empty() || s.len() > 4096)
                {
                    return Err(error(
                        bus_code::BAD_REQUEST,
                        "a client id, a client secret and a refresh token",
                    ));
                }
                self.keep(p).await?;
                Ok(status(self))
            }
            method::LOGIN => {
                let p: LoginParams = parse(params)?;
                self.login(p).await?;
                Ok(status(self))
            }
            method::DISCONNECT => {
                let _ = self.secret(secrets::method::DELETE, json!({"name": TOKENS_SECRET})).await;
                if !matches!(self.source, Source::Fake(_)) {
                    self.use_gmail(None).await;
                }
                Ok(Value::Null)
            }
            method::SYNC => {
                if self.engine().is_none() {
                    return Err(error(code::NOT_CONNECTED, "no mail account is connected"));
                }
                self.wake.notify_one();
                Ok(Value::Null)
            }
            method::BACKFILL => {
                let p: BackfillParams = parse(params)?;
                let Some(engine) = self.engine() else {
                    return Err(error(code::NOT_CONNECTED, "no mail account is connected"));
                };
                let _busy = self.busy.lock().await;
                // Turned on or reaching further back, it has more to do. With
                // neither a day nor a number of days, all mail is kept (`all`),
                // not the default year.
                let all = p.since.is_none() && p.days.is_none();
                let fields = json!({
                    "off": if p.on { Value::Null } else { true.into() },
                    "since": p.since,
                    "keepDays": p.days,
                    "all": if all { true.into() } else { Value::Null },
                    "done": null,
                });
                engine
                    .set_backfill(fields)
                    .await
                    .map_err(|e| error(bus_code::SERVICE_GONE, e.to_string()))?;
                self.wake.notify_one();
                Ok(Value::Null)
            }
            method::OPEN_ATTACHMENT => {
                let p: OpenAttachmentParams = parse(params)?;
                self.open_attachment(p).await.map(|r| serde_json::to_value(r).expect("serializes"))
            }
            other => Err(error(bus_code::BAD_REQUEST, format!("mail has no method {other:?}"))),
        }
    }

    /// `open_attachment`: the document it was opened as before, opened again;
    /// or else fetched, and imported and opened by importd.
    async fn open_attachment(&self, p: OpenAttachmentParams) -> Result<import::OpenResult, BusError> {
        let Some(engine) = self.engine() else {
            return Err(error(code::NOT_CONNECTED, "no mail account is connected"));
        };
        let failed = |e: sync::Error| match e {
            sync::Error::NotFound(what) => error(code::NOT_FOUND, format!("no {what}")),
            e => error(code::UNREACHABLE, e.to_string()),
        };
        if let Some(doc) = engine.opened_as(&p.email, p.index).await.map_err(failed)? {
            let open = json!({"doc": doc});
            match self.bus.request(session::SERVICE, session::method::OPEN, open).await {
                Ok(_) => return Ok(import::OpenResult { doc }),
                // Gone since (deleted, say): imported anew.
                Err(e) => log::info!(
                    "maild: attachment {} of {} was {doc}, which didn't open: {e}",
                    p.index,
                    p.email
                ),
            }
        }
        let (name, mime, bytes) = engine.attachment(&p.email, p.index).await.map_err(failed)?;
        let fd =
            bus_client::service::memory_file(&bytes).map_err(|e| error(code::UNREACHABLE, e.to_string()))?;
        let params = json!(import::OpenFileParams { name: named(&name, &mime), from: "Mail".into() });
        let reply = self
            .bus
            .request_with(import::SERVICE, import::method::OPEN_FILE, params, vec![fd], Some(OPEN_TIMEOUT))
            .await
            .map_err(|e| match e {
                bus_client::CallError::Bus(e) => e,
                e => error(code::UNREACHABLE, e.to_string()),
            })?;
        let opened: import::OpenResult = serde_json::from_value(reply.result)
            .map_err(|e| error(code::UNREACHABLE, format!("import answered oddly: {e}")))?;
        if let Err(e) = engine.note_opened(&p.email, p.index, &opened.doc).await {
            log::warn!("maild: noting attachment {} of {} as {}: {e}", p.index, p.email, opened.doc);
        }
        Ok(opened)
    }
}

/// How long importd may take to import and open an attachment.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// An attachment's name, with the extension that says its kind if it lacks
/// one (importd goes by the name): a PDF sent as "invoice" is "invoice.pdf", a Word file
/// "invoice.docx", an Excel file "invoice.xlsx", and a CSV file "invoice.csv".
fn named(name: &str, mime: &str) -> String {
    let lower = name.to_ascii_lowercase();
    const WORD: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    if mime.eq_ignore_ascii_case("application/pdf") && !lower.ends_with(".pdf") {
        return format!("{name}.pdf");
    }
    if mime.eq_ignore_ascii_case(WORD) && ![".docx", ".docm"].iter().any(|e| lower.ends_with(e)) {
        return format!("{name}.docx");
    }
    const EXCEL: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
    if mime.eq_ignore_ascii_case(EXCEL) && ![".xlsx", ".xlsm"].iter().any(|e| lower.ends_with(e)) {
        return format!("{name}.xlsx");
    }
    if mime.eq_ignore_ascii_case("text/csv") && !lower.ends_with(".csv") {
        return format!("{name}.csv");
    }
    name.to_owned()
}

/// Follow the emails apps have changed and not yet had told to Gmail, waking
/// the push whenever they change. Started again if db goes away.
///
/// Two live queries, not one with `$or`: SQLite answers each from its field's
/// index, but read every email for the `$or` (74 s on the Pi's 3.5 GB of mail,
/// 2026-12-10, with dbd answering nothing else meanwhile).
async fn follow_changes(s: Rc<Shared>) {
    let pending = json!({"type": "Email", "where": {"pending": true}, "limit": 1000});
    let outbox = json!({"type": "Email", "where": {"outbox": true}, "limit": 1000});
    tokio::join!(follow(s.clone(), pending, "changed mail"), follow(s, outbox, "mail to send"));
}

/// The same for contacts.
async fn follow_contacts(s: Rc<Shared>) {
    let q = json!({"type": contacts::CONTACT, "where": {"pending": true}, "limit": 1000});
    follow(s, q, "changed contacts").await
}

/// The same for events.
async fn follow_events(s: Rc<Shared>) {
    let q = json!({"type": calendar::EVENT, "where": {"pending": true}, "limit": 1000});
    follow(s, q, "changed events").await
}

/// Fetch contacts' photos after each sync of the contacts, which doesn't wait
/// for them.
async fn follow_photos(s: Rc<Shared>) {
    let Some(fetch) = pictures::fetcher() else { return };
    loop {
        s.photos.notified().await;
        if let Some(contacts) = s.contacts()
            && let Err(e) = contacts.fetch_photos(fetch.clone()).await
        {
            log::info!("maild: couldn't fetch contacts' photos: {e}");
        }
    }
}

/// Fetch an email's pictures from the web when the user asks for them (see
/// [`pictures`]). Started again if db goes away.
async fn follow_pictures(s: Rc<Shared>) {
    let q = protocol::db::Query { fields: vec!["showWebImages".into()], ..pictures::waiting() };
    let docs = BusDocs { bus: s.bus.clone() };
    loop {
        match s.bus.request_stream(db::SERVICE, db::method::WATCH, bus_client::service::to_value(&q)).await {
            Ok(mut parts) => {
                while let Some(Ok(_)) = parts.next().await {
                    let told = |id: &str, subject: &str| {
                        let told = s.told(id);
                        // The Activity Monitor hears of it while it loads; the
                        // task ends when the last sender goes, after `done`.
                        let title = match subject.trim() {
                            "" => "Loading pictures in an email".to_owned(),
                            subject => format!("Loading pictures in \u{201c}{subject}\u{201d}"),
                        };
                        bus_client::activity::follow(
                            s.bus.clone(),
                            protocol::mail::SERVICE,
                            &format!("pictures-{id}"),
                            told.subscribe(),
                            move |p: &Option<protocol::progress::Progress>| {
                                p.as_ref()
                                    .map(|p| bus_client::activity::Work::new(title.clone(), Some(p.clone())))
                            },
                        );
                        told
                    };
                    let done = |id: &str| drop(s.pictures.borrow_mut().remove(id));
                    if let Err(e) = pictures::load_waiting(&docs, told, done).await {
                        log::info!("maild: couldn't fetch an email's pictures: {e}");
                    }
                }
            }
            Err(e) => log::info!("maild: can't follow emails' pictures yet: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn follow(s: Rc<Shared>, q: Value, what: &str) {
    loop {
        match s.bus.request_stream(db::SERVICE, db::method::WATCH, q.clone()).await {
            Ok(mut parts) => {
                while let Some(Ok(_)) = parts.next().await {
                    s.push.notify_one();
                }
            }
            Err(e) => log::info!("maild: can't follow {what} yet: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Serve on `bus`, which must already have claimed `mail`, until it closes.
/// Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, source: Source) -> Result<(), String> {
    serve_with(bus, source, None).await
}

/// [`serve`], with the OAuth client (id, secret) `login` signs in with when
/// it's given none.
pub async fn serve_with(bus: Client, source: Source, client: Option<(String, String)>) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let (status, _) = watch::channel(signed_out());
    let shared = Rc::new(Shared {
        bus: bus.clone(),
        source,
        engine: RefCell::new(None),
        contacts: RefCell::new(None),
        calendar: RefCell::new(None),
        busy: Mutex::new(()),
        status,
        wake: Notify::new(),
        push: Notify::new(),
        photos: Notify::new(),
        watchers: RefCell::new(Vec::new()),
        pictures: RefCell::new(HashMap::new()),
        client,
        login: RefCell::new(None),
    });
    // session starts every service at once, so at boot (or after a deploy)
    // secretsd may not be serving yet. Start without the tokens then, and keep
    // asking: only secretsd's own answer that there are none means signed out.
    let tokens = match shared.tokens().await {
        Tokens::Got(tokens) => tokens,
        Tokens::NotYet(why) => {
            log::info!("maild: secretsd isn't ready ({why}); asking again");
            tokio::task::spawn_local(wait_for_tokens(shared.clone()));
            None
        }
    };
    shared.use_gmail(shared.source.gmail(tokens.as_ref())).await;

    // Sync now, then every POLL_SECS or when asked; push when apps change mail.
    let s = shared.clone();
    tokio::task::spawn_local(async move {
        s.wait_for_db().await;
        s.run_sync().await;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(POLL_SECS)) => s.run_sync().await,
                _ = s.wake.notified() => s.run_sync().await,
                _ = s.push.notified() => s.run_push().await,
            }
        }
    });
    tokio::task::spawn_local(follow_changes(shared.clone()));
    tokio::task::spawn_local(follow_contacts(shared.clone()));
    tokio::task::spawn_local(follow_events(shared.clone()));
    tokio::task::spawn_local(follow_pictures(shared.clone()));
    tokio::task::spawn_local(follow_photos(shared.clone()));
    // The Activity Monitor hears of each sync.
    let _activity = bus_client::activity::follow(
        bus.clone(),
        protocol::mail::SERVICE,
        "sync",
        shared.status.subscribe(),
        |s: &MailStatus| {
            (s.state == MailState::Syncing).then(|| {
                let title = match &s.account {
                    Some(address) => format!("Checking mail for {address}"),
                    None => "Checking mail".to_owned(),
                };
                bus_client::activity::Work::new(title, s.progress.clone())
            })
        },
    );
    // Each status change goes to every watcher.
    let s = shared.clone();
    let mut changes = shared.status.subscribe();
    tokio::task::spawn_local(async move {
        while changes.changed().await.is_ok() {
            let now = serde_json::to_value(changes.borrow_and_update().clone()).expect("serializes");
            let ids: Vec<u64> = s.watchers.borrow().clone();
            for id in ids {
                if s.bus.stream(id, now.clone()).await.is_err() {
                    s.watchers.borrow_mut().retain(|w| *w != id);
                }
            }
        }
    });

    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, params, stream, .. } => {
                let s = shared.clone();
                tokio::task::spawn_local(async move {
                    if method == method::PICTURES && stream {
                        let answer = s.follow_pictures_of(id, params).await;
                        let _ = s.bus.respond(id, answer).await;
                        return;
                    }
                    if method == method::WATCH {
                        if !stream {
                            let e = error(bus_code::BAD_REQUEST, "watch must be sent as a streamed request");
                            let _ = s.bus.respond(id, Err(e)).await;
                            return;
                        }
                        let now = serde_json::to_value(s.status.borrow().clone()).expect("serializes");
                        if s.bus.stream(id, now).await.is_ok() {
                            s.watchers.borrow_mut().push(id);
                        }
                        return;
                    }
                    let answer = s.handle(&method, params).await;
                    let _ = s.bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => shared.watchers.borrow_mut().retain(|w| *w != id),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bus_client::CallError;

    fn err(code: &str) -> Result<Value, CallError> {
        Err(CallError::Bus(BusError { code: code.into(), message: "x".into() }))
    }

    #[test]
    fn an_attachments_name_says_its_kind() {
        let word = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
        let excel = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
        for (name, mime, is) in [
            ("invoice", "application/pdf", "invoice.pdf"),
            ("Invoice.PDF", "application/pdf", "Invoice.PDF"),
            ("letter", word, "letter.docx"),
            ("Letter.docm", word, "Letter.docm"),
            ("costs", excel, "costs.xlsx"),
            ("Costs.XLSX", excel, "Costs.XLSX"),
            ("ridge.jpg", "image/jpeg", "ridge.jpg"),
        ] {
            assert_eq!(named(name, mime), is);
        }
    }

    #[test]
    fn secretsd_not_serving_yet_is_asked_again_not_taken_as_signed_out() {
        // At boot session starts maild and secretsd together.
        for code in [bus_code::NO_SUCH_SERVICE, bus_code::TIMEOUT, bus_code::SERVICE_GONE] {
            assert!(matches!(read_tokens(err(code)), Tokens::NotYet(_)), "{code}");
        }
        // secretsd's own answer that there are none: signed out.
        assert!(matches!(read_tokens(err("not_found")), Tokens::Got(None)));
        assert!(matches!(read_tokens(err(bus_code::PERMISSION_DENIED)), Tokens::Got(None)));
        let tokens = json!({"client_id": "id", "client_secret": "s", "refresh_token": "r"}).to_string();
        let Tokens::Got(Some(t)) = read_tokens(Ok(json!({ "value": tokens }))) else { panic!("the tokens") };
        assert_eq!(t.refresh_token, "r");
        assert!(matches!(read_tokens(Ok(json!({"value": "not json"}))), Tokens::Got(None)));
    }
}
