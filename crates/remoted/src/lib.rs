//! The `remote` service: files on other machines, over SSH, as `TextDocument`s
//! (see [`protocol::remote`] for the methods and how writing back works).
//!
//! [`ssh`] connects and reads and writes files, through `remote-helper` in a
//! sandbox ([`helper`], [`wire`]); [`servers`] keeps the servers
//! and their host keys; [`serve`] answers the bus, follows every remote
//! document through a live query, and writes changed ones back, one at a
//! time.

pub mod helper;
pub mod servers;
pub mod ssh;
pub mod wire;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bus_client::service::{bad_request, error, parse, to_value};
use bus_client::{CallError, Client, Incoming};
use protocol::bus::{BusError, Sender, code as bus_code, valid_app_id};
use protocol::db::{self, Doc, WatchEvent};
use protocol::remote::{
    AddRemoteServerParams, RETRY_MS, RemoteDocParams, RemoteKeep, RemoteKeyResult, RemoteListParams,
    RemoteListResult, RemoteOpenParams, RemoteOpenResult, RemoteProbeParams, RemoteProbeResult,
    RemoteResolveParams, RemoteServerParams, RemoteServersResult, RemoteSignInParams, RemoteSignInResult,
    RemoteSource, RemoteState, RemoteStatus, RemoteTheirsResult, WRITE_AFTER_MS, code, method,
};
use russh::keys::PrivateKey;
use russh::keys::ssh_key::LineEnding;
use russh::keys::ssh_key::private::Ed25519Keypair;
use serde_json::{Value, json};
use tokio::sync::Notify;

pub use servers::Servers;
pub use ssh::Helper;
use ssh::{Conn, Failure};

/// The document type remote files become.
pub const TYPE: &str = "TextDocument";

/// The name of the device's SSH key among remoted's secrets.
pub const KEY_SECRET: &str = "ssh-key";

/// How remoted paces its writes.
#[derive(Clone)]
pub struct Config {
    /// How long after a document last changed it's written back.
    pub write_after: Duration,
    /// How long after a write couldn't reach its server it's tried again.
    pub retry: Duration,
    /// The program that speaks SSH, and whether to sandbox it.
    pub helper: Helper,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            write_after: Duration::from_millis(WRITE_AFTER_MS),
            retry: Duration::from_millis(RETRY_MS),
            helper: Helper::beside_me(),
        }
    }
}

/// A remote document remoted follows.
struct Tracked {
    source: RemoteSource,
    body: String,
    /// The hash of the file as remoted last read or wrote it: the document's
    /// `remote.hash`, but known here before the database says so.
    base: String,
    state: RemoteState,
    error: Option<String>,
    /// When to write it: a moment after it last changed, or when to try again.
    due: Instant,
    /// Being written now.
    writing: bool,
}

struct Remote {
    bus: Client,
    config: Config,
    servers: RefCell<Servers>,
    key: RefCell<Option<Arc<PrivateKey>>>,
    conns: RefCell<HashMap<String, Rc<Conn>>>,
    docs: RefCell<HashMap<String, Tracked>>,
    /// Each document's `status` streams.
    listeners: RefCell<HashMap<String, Vec<u64>>>,
    /// Wakes the writer when a document changes.
    wake: Notify,
}

/// Who asked: the app a new document is made for (its own id, or the one a
/// tool or system service names in `as`), if any.
fn who(from: Option<&Sender>, params: &mut Value) -> Result<Option<String>, BusError> {
    let on_behalf = params.as_object_mut().and_then(|p| p.remove("as"));
    match (from, on_behalf) {
        (Some(Sender::App { app, .. }), None) => Ok(Some(app.clone())),
        (Some(Sender::App { .. }), Some(_)) => {
            Err(error(bus_code::PERMISSION_DENIED, "apps can't act for other apps"))
        }
        (_, Some(Value::String(app))) if valid_app_id(&app) => Ok(Some(app)),
        (_, Some(_)) => Err(bad_request("`as` takes an app id")),
        (Some(_), None) => Ok(None),
        (None, None) => Err(bad_request("requests need a sender")),
    }
}

fn failure(f: Failure) -> BusError {
    error(f.code, f.message)
}

fn db_error(e: CallError) -> BusError {
    match e {
        CallError::Bus(e) => e,
        other => error(code::FAILED, format!("the database: {other}")),
    }
}

/// The Editor's format for a file, by its extension.
pub fn format_for(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "md" | "markdown" => "markdown",
        "rs" => "rust",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" | "tsx" => "typescript",
        "py" => "python",
        "json" => "json",
        "sh" | "bash" | "zsh" => "shell",
        "css" => "css",
        "c" | "h" => "c",
        "go" => "go",
        _ => "plain",
    }
}

fn hash(text: &str) -> String {
    protocol::sha256::hex(text.as_bytes())
}

/// A new ed25519 key, in OpenSSH form.
fn new_key() -> Result<String, String> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("no randomness: {e}"))?;
    let mut key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
    key.set_comment("idealos");
    key.to_openssh(LineEnding::LF).map(|s| s.to_string()).map_err(|e| e.to_string())
}

impl Remote {
    /// The device's key, made and kept in secretsd the first time.
    async fn key(&self) -> Result<Arc<PrivateKey>, BusError> {
        if let Some(k) = self.key.borrow().clone() {
            return Ok(k);
        }
        let secrets = protocol::secrets::SERVICE;
        let text = match self.bus.request(secrets, "get", json!({"name": KEY_SECRET})).await {
            Ok(v) => v["value"].as_str().unwrap_or_default().to_owned(),
            Err(e) if e.code() == db::code::NOT_FOUND => {
                let text = new_key().map_err(|e| error(code::FAILED, e))?;
                self.bus
                    .request(secrets, "put", json!({"name": KEY_SECRET, "value": text}))
                    .await
                    .map_err(|e| error(code::FAILED, format!("couldn't keep the key: {e}")))?;
                log::info!("remoted: made this device's SSH key");
                text
            }
            Err(e) => return Err(error(code::FAILED, format!("couldn't get the key: {e}"))),
        };
        let key =
            PrivateKey::from_openssh(&text).map_err(|e| error(code::FAILED, format!("the kept key: {e}")))?;
        let key = Arc::new(key);
        *self.key.borrow_mut() = Some(key.clone());
        Ok(key)
    }

    /// A connection to server `id`, reusing an open one.
    async fn conn(&self, id: &str) -> Result<Rc<Conn>, Failure> {
        if let Some(c) = self.conns.borrow().get(id).filter(|c| !c.is_closed()) {
            return Ok(c.clone());
        }
        let server = self
            .servers
            .borrow()
            .get(id)
            .cloned()
            .ok_or_else(|| Failure::new(code::NO_SUCH_SERVER, format!("there's no server {id}")))?;
        let key = self.key().await.map_err(|e| Failure::new(code::UNREACHABLE, e.message))?;
        let conn = Rc::new(Conn::open(&self.config.helper, &server, &key).await?);
        log::info!("remoted: connected to {}@{}:{}", server.user, server.host, server.port);
        self.conns.borrow_mut().insert(id.to_owned(), conn.clone());
        Ok(conn)
    }

    /// Run `op` on a connection to `server`, connecting again once if the
    /// one kept had gone stale.
    async fn with_conn<T, F, Fut>(&self, server: &str, op: F) -> Result<T, Failure>
    where
        F: Fn(Rc<Conn>) -> Fut,
        Fut: std::future::Future<Output = Result<T, Failure>>,
    {
        let had = self.conns.borrow().contains_key(server);
        let result = op(self.conn(server).await?).await;
        match result {
            Err(f) if f.is_offline() => {
                self.conns.borrow_mut().remove(server);
                if had { op(self.conn(server).await?).await } else { Err(f) }
            }
            other => other,
        }
    }

    async fn db(&self, method: &str, params: Value) -> Result<Value, BusError> {
        self.bus.request(db::SERVICE, method, params).await.map_err(db_error)
    }

    /// Patch a document, for `app` if given.
    async fn patch(&self, id: &str, patch: Value, app: Option<&str>) -> Result<(), BusError> {
        let mut params = json!({"id": id, "patch": patch});
        if let Some(app) = app {
            params["as"] = json!(app);
        }
        self.db(db::method::UPDATE, params).await.map(|_| ())
    }

    /// The remote document `id`, as `app` may see it.
    async fn remote_doc(&self, id: &str, app: Option<&str>) -> Result<(Doc, RemoteSource), BusError> {
        let mut params = json!({"id": id});
        if let Some(app) = app {
            params["as"] = json!(app);
        }
        let doc: Doc = serde_json::from_value(self.db(db::method::GET, params).await?)
            .map_err(|e| error(code::FAILED, format!("the database answered oddly: {e}")))?;
        let source = doc
            .data
            .get("remote")
            .and_then(|v| serde_json::from_value::<RemoteSource>(v.clone()).ok())
            .ok_or_else(|| error(code::NOT_REMOTE, format!("{id} isn't a remote file")))?;
        Ok((doc, source))
    }

    fn base(&self, id: &str, source: &RemoteSource) -> String {
        self.docs.borrow().get(id).map_or_else(|| source.hash.clone(), |t| t.base.clone())
    }

    fn set_base(&self, id: &str, hash: &str) {
        if let Some(t) = self.docs.borrow_mut().get_mut(id) {
            t.base = hash.to_owned();
        }
    }

    async fn open(&self, p: RemoteOpenParams, app: Option<&str>) -> Result<Value, BusError> {
        let server = p.server.clone();
        let (path, text, mtime) = self
            .with_conn(&server, |c| {
                let path = p.path.clone();
                async move {
                    let path = c.full_path(&path).await?;
                    let (text, mtime) = c.read(&path).await?;
                    Ok((path, text, mtime))
                }
            })
            .await
            .map_err(failure)?;
        let h = hash(&text);
        let mut query = json!({
            "type": TYPE,
            "where": {"remote.server": server, "remote.path": path},
            "limit": 1,
        });
        if let Some(app) = app {
            query["as"] = json!(app);
        }
        let found: db::DocsResult = serde_json::from_value(self.db(db::method::QUERY, query).await?)
            .map_err(|e| error(code::FAILED, format!("the database answered oddly: {e}")))?;
        if let Some(doc) = found.docs.into_iter().next() {
            // Opened before: bring it up to date, unless both sides changed.
            let source: RemoteSource = serde_json::from_value(doc.data["remote"].clone())
                .map_err(|e| error(code::FAILED, format!("{}'s remote field: {e}", doc.id)))?;
            let base = self.base(&doc.id, &source);
            let body = doc.data.get("body").and_then(Value::as_str).unwrap_or_default();
            if h != base && source.conflict.is_none() {
                if hash(body) == base {
                    self.set_base(&doc.id, &h);
                    let remote = json!({"hash": h, "mtime": mtime, "conflict": null});
                    self.patch(&doc.id, json!({"body": text, "remote": remote}), app).await?;
                } else {
                    self.patch(&doc.id, json!({"remote": {"conflict": h}}), app).await?;
                }
            }
            return Ok(to_value(RemoteOpenResult { doc: doc.id }));
        }
        let title = path.rsplit('/').next().unwrap_or(&path).to_owned();
        let source = RemoteSource { server, path: path.clone(), hash: h, mtime, conflict: None };
        let mut create = json!({
            "type": TYPE,
            "data": {"title": title, "body": text, "format": format_for(&path), "remote": source},
        });
        if let Some(app) = app {
            create["as"] = json!(app);
        }
        let doc: Doc = serde_json::from_value(self.db(db::method::CREATE, create).await?)
            .map_err(|e| error(code::FAILED, format!("the database answered oddly: {e}")))?;
        log::info!("remoted: opened {path} as {}", doc.id);
        Ok(to_value(RemoteOpenResult { doc: doc.id }))
    }

    async fn theirs(&self, p: RemoteDocParams, app: Option<&str>) -> Result<Value, BusError> {
        let (_, source) = self.remote_doc(&p.doc, app).await?;
        let path = source.path.clone();
        let (text, _) = self
            .with_conn(&source.server, |c| {
                let path = path.clone();
                async move { c.read(&path).await }
            })
            .await
            .map_err(failure)?;
        Ok(to_value(RemoteTheirsResult { text }))
    }

    async fn resolve(&self, p: RemoteResolveParams, app: Option<&str>) -> Result<Value, BusError> {
        let (_, source) = self.remote_doc(&p.doc, app).await?;
        match p.keep {
            RemoteKeep::Mine => {
                // Write over theirs: what's there now becomes what the next
                // write expects to find.
                let path = source.path.clone();
                let theirs = match source.conflict.clone() {
                    Some(h) => h,
                    None => {
                        let (text, _) = self
                            .with_conn(&source.server, |c| {
                                let path = path.clone();
                                async move { c.read(&path).await }
                            })
                            .await
                            .map_err(failure)?;
                        hash(&text)
                    }
                };
                self.set_base(&p.doc, &theirs);
                if let Some(t) = self.docs.borrow_mut().get_mut(&p.doc) {
                    t.source.conflict = None;
                    t.due = Instant::now();
                }
                self.patch(&p.doc, json!({"remote": {"hash": theirs, "conflict": null}}), app).await?;
            }
            RemoteKeep::Theirs => {
                let path = source.path.clone();
                let (text, mtime) = self
                    .with_conn(&source.server, |c| {
                        let path = path.clone();
                        async move { c.read(&path).await }
                    })
                    .await
                    .map_err(failure)?;
                let h = hash(&text);
                self.set_base(&p.doc, &h);
                let remote = json!({"hash": h, "mtime": mtime, "conflict": null});
                self.patch(&p.doc, json!({"body": text, "remote": remote}), app).await?;
            }
        }
        self.wake.notify_one();
        Ok(Value::Null)
    }

    /// Note a remote document as the live query shows it.
    fn saw(&self, doc: &Doc) {
        let Some(source) =
            doc.data.get("remote").and_then(|v| serde_json::from_value::<RemoteSource>(v.clone()).ok())
        else {
            self.forget(&doc.id);
            return;
        };
        let body = doc.data.get("body").and_then(Value::as_str).unwrap_or_default().to_owned();
        let now = Instant::now();
        let changed = {
            let mut docs = self.docs.borrow_mut();
            let t = docs.entry(doc.id.clone()).or_insert_with(|| Tracked {
                base: source.hash.clone(),
                source: source.clone(),
                body: String::new(),
                state: RemoteState::Saved,
                error: None,
                due: now,
                writing: false,
            });
            let edited = t.body != body;
            t.source = source;
            t.body = body;
            let before = t.state;
            if t.source.conflict.is_some() {
                t.state = RemoteState::Conflict;
            } else if t.writing {
                // Its state is set when the write ends.
            } else if hash(&t.body) != t.base {
                if t.state != RemoteState::Offline || edited {
                    t.due = now + self.config.write_after;
                }
                if t.state != RemoteState::Offline {
                    t.state = RemoteState::Unsaved;
                }
            } else {
                t.state = RemoteState::Saved;
                t.error = None;
            }
            t.state != before
        };
        if changed {
            self.tell(&doc.id);
        }
        self.wake.notify_one();
    }

    fn forget(&self, id: &str) {
        self.docs.borrow_mut().remove(id);
    }

    fn status(&self, id: &str) -> Option<RemoteStatus> {
        self.docs.borrow().get(id).map(|t| RemoteStatus { state: t.state, error: t.error.clone() })
    }

    /// Send a document's status to whoever listens.
    fn tell(&self, id: &str) {
        let Some(status) = self.status(id) else { return };
        let ids = self.listeners.borrow().get(id).cloned().unwrap_or_default();
        for stream in ids {
            let bus = self.bus.clone();
            let part = to_value(&status);
            tokio::task::spawn_local(async move {
                let _ = bus.stream(stream, part).await;
            });
        }
    }

    /// The document due to be written soonest, and when.
    fn next_write(&self) -> Option<(String, Instant)> {
        self.docs
            .borrow()
            .iter()
            .filter(|(_, t)| !t.writing && matches!(t.state, RemoteState::Unsaved | RemoteState::Offline))
            .min_by_key(|(_, t)| t.due)
            .map(|(id, t)| (id.clone(), t.due))
    }

    /// Write document `id` back, if the file is still as remoted left it.
    async fn write(&self, id: &str) {
        let (source, body, base) = {
            let mut docs = self.docs.borrow_mut();
            let Some(t) = docs.get_mut(id) else { return };
            t.writing = true;
            t.state = RemoteState::Saving;
            (t.source.clone(), t.body.clone(), t.base.clone())
        };
        self.tell(id);
        let path = source.path.clone();
        let outcome = self
            .with_conn(&source.server, |c| {
                let (path, body, base) = (path.clone(), body.clone(), base.clone());
                async move {
                    if c.exists(&path).await? {
                        let (theirs, _) = c.read(&path).await?;
                        let theirs = hash(&theirs);
                        if theirs != base {
                            return Ok(Err(theirs));
                        }
                    }
                    Ok(Ok(c.write(&path, &body).await?))
                }
            })
            .await;
        let now = Instant::now();
        let patch = {
            let mut docs = self.docs.borrow_mut();
            let Some(t) = docs.get_mut(id) else { return };
            t.writing = false;
            match outcome {
                Ok(Ok(mtime)) => {
                    let h = hash(&body);
                    t.base = h.clone();
                    t.error = None;
                    t.state = if hash(&t.body) == h { RemoteState::Saved } else { RemoteState::Unsaved };
                    log::info!("remoted: wrote {}", source.path);
                    Some(json!({"remote": {"hash": h, "mtime": mtime}}))
                }
                Ok(Err(theirs)) => {
                    log::info!("remoted: {} changed on the server; stopped writing it", source.path);
                    t.state = RemoteState::Conflict;
                    t.source.conflict = Some(theirs.clone());
                    Some(json!({"remote": {"conflict": theirs}}))
                }
                Err(f) => {
                    log::info!("remoted: couldn't write {}: {f}", source.path);
                    t.state = RemoteState::Offline;
                    t.error = Some(f.message);
                    t.due = now + self.config.retry;
                    None
                }
            }
        };
        self.tell(id);
        if let Some(patch) = patch
            && let Err(e) = self.patch(id, patch, None).await
        {
            log::warn!("remoted: couldn't note {id}'s write: {e:?}");
        }
    }

    async fn handle(&self, method: &str, params: Value, app: Option<&str>) -> Result<Value, BusError> {
        match method {
            method::KEY => {
                let key = self.key().await?;
                Ok(to_value(RemoteKeyResult {
                    public_key: key.public_key().to_openssh().unwrap_or_default(),
                }))
            }
            method::SERVERS => {
                Ok(to_value(RemoteServersResult { servers: self.servers.borrow().list().to_vec() }))
            }
            method::PROBE => {
                let p: RemoteProbeParams = parse(params)?;
                let key = ssh::probe(
                    &self.config.helper,
                    p.host.trim(),
                    p.port.unwrap_or(protocol::remote::DEFAULT_PORT),
                )
                .await
                .map_err(failure)?;
                Ok(to_value(RemoteProbeResult {
                    host_key: ssh::openssh(&key),
                    fingerprint: ssh::fingerprint(&key),
                }))
            }
            method::ADD => {
                let p: AddRemoteServerParams = parse(params)?;
                let server = self.servers.borrow_mut().add(p).map_err(failure)?;
                // A new host key means a new connection.
                self.conns.borrow_mut().remove(&server.id);
                log::info!("remoted: added {}@{}:{}", server.user, server.host, server.port);
                Ok(to_value(server))
            }
            method::REMOVE => {
                let p: RemoteServerParams = parse(params)?;
                self.servers.borrow_mut().remove(&p.server);
                self.conns.borrow_mut().remove(&p.server);
                Ok(Value::Null)
            }
            method::SIGN_IN => {
                let p: RemoteSignInParams = parse(params)?;
                let server =
                    self.servers.borrow().get(&p.server).cloned().ok_or_else(|| {
                        error(code::NO_SUCH_SERVER, format!("there's no server {}", p.server))
                    })?;
                let add_key = match p.add_key {
                    true => Some(self.key().await?.public_key().to_openssh().unwrap_or_default()),
                    false => None,
                };
                let (conn, key_added) = Conn::sign_in(&self.config.helper, &server, p.password, add_key)
                    .await
                    .map_err(failure)?;
                log::info!(
                    "remoted: signed in to {}@{}:{} with a password{}",
                    server.user,
                    server.host,
                    server.port,
                    if key_added { ", and added this device's key" } else { "" }
                );
                self.conns.borrow_mut().insert(server.id.clone(), Rc::new(conn));
                Ok(to_value(RemoteSignInResult { key_added }))
            }
            method::LIST => {
                let p: RemoteListParams = parse(params)?;
                let asked = p.path.unwrap_or_default();
                let (path, entries) = self
                    .with_conn(&p.server, |c| {
                        let asked = asked.clone();
                        async move {
                            let path = c.full_path(&asked).await?;
                            let entries = c.list(&path).await?;
                            Ok((path, entries))
                        }
                    })
                    .await
                    .map_err(failure)?;
                Ok(to_value(RemoteListResult { path, entries }))
            }
            method::OPEN => self.open(parse(params)?, app).await,
            method::THEIRS => self.theirs(parse(params)?, app).await,
            method::RESOLVE => self.resolve(parse(params)?, app).await,
            other => Err(bad_request(format!("remote has no method {other}"))),
        }
    }
}

/// Follow every remote document, started again if db goes away.
async fn follow(r: Rc<Remote>) {
    let query = json!({
        "type": TYPE,
        "where": {"remote.server": {"$exists": true}},
        "fields": ["body", "remote"],
        "limit": 10000,
    });
    loop {
        match r.bus.request_stream(db::SERVICE, db::method::WATCH, query.clone()).await {
            Ok(mut parts) => {
                while let Some(Ok(part)) = parts.next().await {
                    match serde_json::from_value::<WatchEvent>(part) {
                        Ok(WatchEvent::Initial { docs, .. }) => docs.iter().for_each(|d| r.saw(d)),
                        Ok(WatchEvent::Diff { added, changed, removed, .. }) => {
                            added.iter().chain(&changed).for_each(|d| r.saw(d));
                            removed.iter().for_each(|id| r.forget(id));
                        }
                        Err(e) => log::warn!("remoted: odd live query part: {e}"),
                    }
                }
            }
            Err(e) => log::info!("remoted: can't follow remote documents yet: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Write documents back as they come due, one at a time.
async fn writer(r: Rc<Remote>) {
    loop {
        match r.next_write() {
            Some((id, due)) if due <= Instant::now() => r.write(&id).await,
            Some((_, due)) => {
                tokio::select! {
                    () = tokio::time::sleep_until(due.into()) => {}
                    () = r.wake.notified() => {}
                }
            }
            None => r.wake.notified().await,
        }
    }
}

/// Serve `remote` on `bus` (which has claimed it) until the bus closes. Call
/// it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, servers: Servers, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let r = Rc::new(Remote {
        bus: bus.clone(),
        config,
        servers: RefCell::new(servers),
        key: RefCell::new(None),
        conns: RefCell::new(HashMap::new()),
        docs: RefCell::new(HashMap::new()),
        listeners: RefCell::new(HashMap::new()),
        wake: Notify::new(),
    });
    {
        let r = r.clone();
        tokio::task::spawn_local(async move {
            // session starts every service at once, so dbd may not be up yet.
            if let Err(e) = bus_client::service::wait_for_service(&r.bus, "remoted", db::SERVICE).await {
                log::warn!("remoted: {e}");
            }
            tokio::task::spawn_local(writer(r.clone()));
            follow(r).await;
        });
    }
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, from, method, mut params, .. } => {
                let r = r.clone();
                tokio::task::spawn_local(async move {
                    let app = match who(from.as_ref(), &mut params) {
                        Ok(app) => app,
                        Err(e) => {
                            let _ = r.bus.respond(id, Err(e)).await;
                            return;
                        }
                    };
                    if method == method::STATUS {
                        listen(&r, id, params, app.as_deref()).await;
                        return;
                    }
                    let answer = r.handle(&method, params, app.as_deref()).await;
                    let _ = r.bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => {
                for ids in r.listeners.borrow_mut().values_mut() {
                    ids.retain(|l| *l != id);
                }
                r.listeners.borrow_mut().retain(|_, ids| !ids.is_empty());
            }
        }
    }
    Ok(())
}

/// Start a `status` stream: the caller must be able to see the document.
async fn listen(r: &Rc<Remote>, id: u64, params: Value, app: Option<&str>) {
    let checked = async {
        let p: RemoteDocParams = parse(params)?;
        let (doc, _) = r.remote_doc(&p.doc, app).await?;
        // The live query may not have shown it yet: it's just been opened.
        if r.status(&doc.id).is_none() {
            r.saw(&doc);
        }
        Ok::<_, BusError>(p.doc)
    };
    match checked.await {
        Err(e) => {
            let _ = r.bus.respond(id, Err(e)).await;
        }
        Ok(doc) => {
            r.listeners.borrow_mut().entry(doc.clone()).or_default().push(id);
            if let Some(status) = r.status(&doc) {
                let _ = r.bus.stream(id, to_value(&status)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_follow_the_extension() {
        assert_eq!(format_for("/srv/app/main.rs"), "rust");
        assert_eq!(format_for("notes.MD"), "markdown");
        assert_eq!(format_for("/etc/hosts"), "plain");
        assert_eq!(format_for("/home/j/.bashrc"), "plain");
        assert_eq!(format_for("deploy.sh"), "shell");
        assert_eq!(format_for("a.b/c"), "plain");
    }

    #[test]
    fn a_new_key_is_an_ed25519_key() {
        let key = PrivateKey::from_openssh(new_key().unwrap()).unwrap();
        let public = key.public_key().to_openssh().unwrap();
        assert!(public.starts_with("ssh-ed25519 AAAA"), "{public}");
        assert!(public.ends_with(" idealos"), "{public}");
    }
}
