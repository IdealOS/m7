//! The HTTP API. Plain HTTP/1.1 on a local port: the web server in front of it ends TLS.
//!
//! ```text
//! GET    /v1/status                  no signature: the service and its version
//! POST   /v1/enrol                   {"code", "name"?}: trade an invite code for a credential (the signing key)
//! POST   /v1/rotate                  {"new_key", "proof"}: move the caller's credential to a new key (a new recovery code)
//! GET    /v1/vault                   the caller's vault: quota, bytes used, counts, the caller's role
//! HEAD   /v1/objects/NAME            200 with Content-Length if stored, else 404
//! GET    /v1/objects/NAME            the bytes
//! PUT    /v1/objects/NAME            store: 201 stored, 200 already there (never overwritten)
//! DELETE /v1/objects/NAME            admin only
//! GET    /v1/objects?after=&limit=   names, sizes and times, in order, 1000 at a time
//!        /v1/manifests/...           the same for manifests (names: letters, digits, . _ -)
//! PUT    /v1/removals/NAME           ask for object NAME to go after the wait (`removals`): {"due"}, or
//!                                    {"stored": false}. With a body, that takes its place instead;
//!                                    ?over=SHA256 is the waiting replacement it was made from
//! GET    /v1/removals/NAME           {"pending": [...], "removed"?: {"at", "replaced"}}
//! GET    /v1/removals/NAME/replacement   the newest replacement waiting
//! POST   /v1/sync/logs/LOG           append a sealed sync record to log LOG (64 hex digits): {"seq"}
//! GET    /v1/sync/changes?after=&limit=   the vault's sync records after a sequence number,
//!                                    binary (`sync::encode`), with the last number in `x-sync-last`
//! ```
//!
//! Sync records (`sync`, #150) count toward the vault's quota with its objects.
//!
//! An upload needs Content-Length (no chunked bodies) and the body's SHA-256 in its
//! signature; it's refused before the body is read if it's too big or over quota, and
//! after if its length or hash don't match. Errors are `{"error": "..."}`.

use crate::audit::Audit;
use crate::auth::{self, Signed};
use crate::registry::{self, Credential, Registry, RegistryCache, RegistryFile, Role, UpdateError};
use crate::removals::{Asked, Removals, Replacement, Step};
use crate::store::{Kind, Store, TmpFile};
use crate::sync::{self, SyncLogs};
use bytes::Bytes;
use http_body::{Frame, SizeHint};
use http_body_util::{BodyExt, Empty, Full, combinators::BoxBody};
use hyper::body::Incoming;
use hyper::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};
use tokio::net::TcpListener;

pub type Body = BoxBody<Bytes, io::Error>;

#[derive(Clone, Debug)]
pub struct Config {
    pub data: PathBuf,
    /// The largest object accepted. Packs are 8–16 MB; big blobs go up alone.
    pub max_object: u64,
    pub max_manifest: u64,
    /// Requests a second each credential may make, on average, and in a burst.
    pub rate: f64,
    pub burst: f64,
    /// How long an upload may go without sending anything before it's dropped.
    pub body_timeout: Duration,
    /// How long an object a device asked to have removed stays first.
    pub removal_wait: Duration,
    /// How often to look for ones whose time has come.
    pub sweep_every: Duration,
}

impl Config {
    pub fn new(data: PathBuf) -> Config {
        Config {
            data,
            max_object: 256 << 20,
            max_manifest: 64 << 20,
            rate: 50.0,
            burst: 500.0,
            body_timeout: Duration::from_secs(60),
            removal_wait: Duration::from_secs(30 * 86_400),
            sweep_every: Duration::from_secs(3600),
        }
    }
}

pub struct Server {
    config: Config,
    registry: RegistryCache,
    store: Store,
    sync: SyncLogs,
    removals: Removals,
    audit: Audit,
    limiter: Limiter,
}

impl Server {
    pub fn open(config: Config) -> io::Result<Server> {
        std::fs::create_dir_all(&config.data)?;
        Ok(Server {
            registry: RegistryCache::new(RegistryFile::new(&config.data))?,
            store: Store::open(&config.data)?,
            sync: SyncLogs::new(&config.data),
            removals: Removals::new(&config.data),
            audit: Audit::open(&config.data)?,
            limiter: Limiter::default(),
            config,
        })
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Remove the objects whose wait is over.
    fn sweep(&self) {
        let swept = self.store.vaults().and_then(|vaults| {
            vaults.iter().try_for_each(|vault| {
                self.removals.sweep(&self.store, vault, crate::now(), |name, step, size| {
                    let what = if step.replacement.is_some() { "replaced" } else { "deleted" };
                    log::info!(
                        "{what} object {name}, as asked {} days ago",
                        (step.due - step.asked) / 86_400
                    );
                    self.audit.record(json!({"action": "remove", "outcome": what, "key": step.by,
                        "vault": vault, "name": name, "size": size, "asked": step.asked}));
                })
            })
        });
        if let Err(e) = swept {
            log::error!("removing what's due: {e}");
        }
    }
}

/// Serve connections from `listener` until `shutdown` finishes, then give open
/// connections up to ten seconds to finish their requests.
pub async fn run(listener: TcpListener, server: Arc<Server>, shutdown: impl Future<Output = ()>) {
    let graceful = hyper_util::server::graceful::GracefulShutdown::new();
    let mut shutdown = std::pin::pin!(shutdown);
    let mut sweep = tokio::time::interval(server.config.sweep_every);
    loop {
        tokio::select! {
            _ = sweep.tick() => {
                let server = server.clone();
                tokio::task::spawn_blocking(move || server.sweep());
            }
            accepted = listener.accept() => {
                let stream = match accepted {
                    Ok((stream, _)) => stream,
                    Err(e) => {
                        // Out of file descriptors, say: wait rather than spin.
                        log::warn!("accept: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let server = server.clone();
                let service = hyper::service::service_fn(move |request| {
                    let server = server.clone();
                    async move { Ok::<_, Infallible>(server.handle(request).await) }
                });
                let connection = hyper::server::conn::http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(Duration::from_secs(30))
                    .serve_connection(TokioIo::new(stream), service);
                let connection = graceful.watch(connection);
                tokio::spawn(async move {
                    if let Err(e) = connection.await {
                        log::debug!("connection: {e}");
                    }
                });
            }
            () = &mut shutdown => break,
        }
    }
    drop(listener);
    tokio::select! {
        () = graceful.shutdown() => {}
        () = tokio::time::sleep(Duration::from_secs(10)) => log::warn!("connections still open after 10 s; stopping anyway"),
    }
}

/// Who is asking, once their signature and credential have checked out.
struct Caller {
    key: String,
    credential: Credential,
    quota: u64,
    content_sha256: String,
}

impl Server {
    pub async fn handle(&self, request: Request<Incoming>) -> Response<Body> {
        let method = request.method().clone();
        let path = request.uri().path().to_string();
        if method == Method::GET && path == "/v1/status" {
            return json_response(
                StatusCode::OK,
                json!({"service": "backup-server", "version": env!("CARGO_PKG_VERSION"), "api": 1}),
            );
        }
        let path_and_query = request.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/").to_string();
        let signed = match auth::verify(method.as_str(), &path_and_query, crate::now(), |name| {
            request.headers().get(name).and_then(|v| v.to_str().ok())
        }) {
            Ok(signed) => signed,
            Err(e) => return error(StatusCode::UNAUTHORIZED, &e.to_string()),
        };
        if path == "/v1/enrol" {
            return match method {
                Method::POST => self.enrol(signed, request).await,
                _ => error(StatusCode::METHOD_NOT_ALLOWED, "POST to enrol"),
            };
        }

        let registry = self.registry.current();
        let Some((credential, vault)) = registry.credential(&signed.key) else {
            return error(StatusCode::UNAUTHORIZED, "unknown or revoked key");
        };
        let caller = Caller {
            key: signed.key.clone(),
            credential: credential.clone(),
            quota: vault.quota,
            content_sha256: signed.content_sha256,
        };
        drop(registry);
        if !self.limiter.allow(&caller.key, self.config.rate, self.config.burst) {
            let mut response = error(StatusCode::TOO_MANY_REQUESTS, "slow down");
            response.headers_mut().insert(RETRY_AFTER, HeaderValue::from_static("1"));
            return response;
        }

        let query = request.uri().query().unwrap_or("").to_string();
        let (kind, name) = match path.strip_prefix("/v1/") {
            Some("vault") if method == Method::GET => return self.vault(&caller),
            Some("rotate") if method == Method::POST => return self.rotate(&caller, request).await,
            Some("leave") if method == Method::POST => return self.leave(&caller).await,
            Some("sync/changes") if method == Method::GET => return self.sync_changes(&caller, &query),
            Some(rest) if rest.starts_with("sync/") => {
                return match (rest.strip_prefix("sync/logs/"), &method) {
                    (Some(log), &Method::POST) => self.sync_append(&caller, log, request).await,
                    (Some(_), _) => error(StatusCode::METHOD_NOT_ALLOWED, "POST to a log"),
                    (None, _) => error(StatusCode::NOT_FOUND, "no such endpoint"),
                };
            }
            Some(rest) if rest.starts_with("removals/") => {
                let rest = rest["removals/".len()..].to_string();
                return self.removal(&caller, &rest, &query, request).await;
            }
            Some("objects") => (Kind::Object, None),
            Some("manifests") => (Kind::Manifest, None),
            Some(rest) => match rest.split_once('/') {
                Some(("objects", name)) => (Kind::Object, Some(name.to_string())),
                Some(("manifests", name)) => (Kind::Manifest, Some(name.to_string())),
                _ => return error(StatusCode::NOT_FOUND, "no such endpoint"),
            },
            None => return error(StatusCode::NOT_FOUND, "no such endpoint"),
        };
        let Some(name) = name else {
            return match method {
                Method::GET => self.list(&caller, kind, &query).await,
                _ => error(StatusCode::METHOD_NOT_ALLOWED, "GET to list"),
            };
        };
        if !kind.valid_name(&name) {
            return error(StatusCode::BAD_REQUEST, &format!("not a valid {} name", kind.as_str()));
        }
        match method {
            Method::HEAD => self.head(&caller, kind, &name).await,
            Method::GET => self.get(&caller, kind, &name).await,
            Method::PUT => self.put(&caller, kind, &name, request).await,
            Method::DELETE => self.delete(&caller, kind, &name).await,
            _ => error(StatusCode::METHOD_NOT_ALLOWED, "HEAD, GET, PUT or DELETE"),
        }
    }

    async fn enrol(&self, signed: Signed, request: Request<Incoming>) -> Response<Body> {
        // Invite codes carry 100 bits, so guessing is hopeless; this keeps anyone from
        // making the server hash and lock its registry thousands of times a second.
        if !self.limiter.allow("enrol", 1.0, 20.0) {
            return error(StatusCode::TOO_MANY_REQUESTS, "slow down");
        }
        let body = match read_small_body(request, &signed.content_sha256, 4096).await {
            Ok(body) => body,
            Err((status, why)) => return error(status, &why),
        };
        #[derive(serde::Deserialize)]
        struct Enrol {
            code: String,
            name: Option<String>,
        }
        let Ok(enrol) = serde_json::from_slice::<Enrol>(&body) else {
            return error(StatusCode::BAD_REQUEST, r#"expected {"code": "...", "name": "..."}"#);
        };
        let code = registry::code_sha256(&enrol.code);
        let key = signed.key.clone();
        let file = self.registry.file().clone();
        let result = tokio::task::spawn_blocking(move || {
            file.update(crate::now(), |r: &mut Registry| {
                if r.credentials.contains_key(&key) {
                    return Err("this key is already enrolled".to_string());
                }
                let Some(at) = r.invites.iter().position(|invite| invite.code_sha256 == code) else {
                    return Err("unknown or expired invite code".to_string());
                };
                let invite = r.invites.remove(at);
                let name = enrol.name.filter(|n| !n.trim().is_empty()).unwrap_or(invite.name);
                let credential = Credential {
                    vault: invite.vault,
                    role: invite.role,
                    name: name.chars().take(100).collect(),
                    created: crate::now(),
                    revoked: None,
                };
                r.credentials.insert(key, credential.clone());
                Ok(credential)
            })
        })
        .await
        .unwrap_or_else(|e| Err(UpdateError::Io(io::Error::other(e))));
        match result {
            Ok(credential) => {
                log::info!(
                    "enrolled {} ({}) in vault {}",
                    credential.name,
                    credential.role.as_str(),
                    credential.vault
                );
                self.audit.record(json!({"action": "enrol", "key": signed.key, "vault": credential.vault,
                    "role": credential.role.as_str(), "name": credential.name}));
                json_response(
                    StatusCode::CREATED,
                    json!({"vault": credential.vault, "role": credential.role.as_str(), "name": credential.name}),
                )
            }
            Err(UpdateError::Refused(why)) => {
                self.audit.record(json!({"action": "enrol", "key": signed.key, "refused": why}));
                let status =
                    if why.contains("already") { StatusCode::CONFLICT } else { StatusCode::FORBIDDEN };
                error(status, &why)
            }
            Err(UpdateError::Io(e)) => internal(&e),
        }
    }

    /// Move the caller's credential to a new key, as changing the recovery code does
    /// (the signing key comes from the code). The new key proves it's held by signing
    /// the pair; the old one is revoked in the same change, so a key can't multiply.
    async fn rotate(&self, caller: &Caller, request: Request<Incoming>) -> Response<Body> {
        let body = match read_small_body(request, &caller.content_sha256, 4096).await {
            Ok(body) => body,
            Err((status, why)) => return error(status, &why),
        };
        #[derive(serde::Deserialize)]
        struct Rotate {
            new_key: String,
            proof: String,
        }
        let Ok(rotate) = serde_json::from_slice::<Rotate>(&body) else {
            return error(StatusCode::BAD_REQUEST, r#"expected {"new_key": "...", "proof": "..."}"#);
        };
        let new_key = rotate.new_key.to_ascii_lowercase();
        if !auth::verify_rotation(&caller.key, &new_key, &rotate.proof) {
            self.audit.record(
                json!({"action": "rotate", "key": caller.key, "new_key": new_key, "refused": "bad proof"}),
            );
            return error(StatusCode::FORBIDDEN, "the proof isn't the new key's signature");
        }
        let (old, file) = (caller.key.clone(), self.registry.file().clone());
        let new = new_key.clone();
        let result = tokio::task::spawn_blocking(move || {
            file.update(crate::now(), |r: &mut Registry| {
                if r.credentials.contains_key(&new) {
                    return Err("the new key is already enrolled".to_string());
                }
                let Some(credential) = r.credentials.get_mut(&old).filter(|c| c.revoked.is_none()) else {
                    return Err("this key was revoked meanwhile".to_string());
                };
                credential.revoked = Some(crate::now());
                let moved = Credential { revoked: None, created: crate::now(), ..credential.clone() };
                r.credentials.insert(new, moved);
                Ok(())
            })
        })
        .await
        .unwrap_or_else(|e| Err(UpdateError::Io(io::Error::other(e))));
        match result {
            Ok(()) => {
                log::info!("{} moved to a new key", caller.credential.name);
                self.audit.record(json!({"action": "rotate", "key": caller.key, "new_key": new_key,
                    "vault": caller.credential.vault}));
                json_response(StatusCode::OK, json!({"rotated": true}))
            }
            Err(UpdateError::Refused(why)) => {
                self.audit.record(
                    json!({"action": "rotate", "key": caller.key, "new_key": new_key, "refused": why}),
                );
                error(StatusCode::CONFLICT, &why)
            }
            Err(UpdateError::Io(e)) => internal(&e),
        }
    }

    /// Revoke the caller's own credential, as a device leaving the vault asks. What it
    /// stored stays: the vault's other devices use it.
    async fn leave(&self, caller: &Caller) -> Response<Body> {
        let (key, file) = (caller.key.clone(), self.registry.file().clone());
        let result = tokio::task::spawn_blocking(move || {
            file.update(crate::now(), |r: &mut Registry| {
                let Some(credential) = r.credentials.get_mut(&key).filter(|c| c.revoked.is_none()) else {
                    return Err("this key was revoked meanwhile".to_string());
                };
                credential.revoked = Some(crate::now());
                Ok(())
            })
        })
        .await
        .unwrap_or_else(|e| Err(UpdateError::Io(io::Error::other(e))));
        match result {
            Ok(()) => {
                log::info!("{} left vault {}", caller.credential.name, caller.credential.vault);
                self.audit
                    .record(json!({"action": "leave", "key": caller.key, "vault": caller.credential.vault}));
                json_response(StatusCode::OK, json!({"left": true}))
            }
            Err(UpdateError::Refused(why)) => error(StatusCode::UNAUTHORIZED, &why),
            Err(UpdateError::Io(e)) => internal(&e),
        }
    }

    fn vault(&self, caller: &Caller) -> Response<Body> {
        let usage = self.store.usage(&caller.credential.vault);
        let synced = match self.sync.bytes(&caller.credential.vault) {
            Ok(bytes) => bytes,
            Err(e) => return internal(&e),
        };
        json_response(
            StatusCode::OK,
            json!({
                "vault": caller.credential.vault,
                "credential": {"name": caller.credential.name, "role": caller.credential.role.as_str()},
                "quota": caller.quota,
                "used": usage.bytes + synced,
                "sync": synced,
                "objects": usage.objects,
                "manifests": usage.manifests,
                "max_object": self.config.max_object,
                "max_manifest": self.config.max_manifest,
            }),
        )
    }

    async fn list(&self, caller: &Caller, kind: Kind, query: &str) -> Response<Body> {
        let mut after = None;
        let mut limit = 1000usize;
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            match pair.split_once('=') {
                Some(("after", value)) if kind.valid_name(value) => after = Some(value.to_string()),
                Some(("limit", value)) => match value.parse::<usize>() {
                    Ok(n) if (1..=10_000).contains(&n) => limit = n,
                    _ => return error(StatusCode::BAD_REQUEST, "limit is 1 to 10000"),
                },
                _ => return error(StatusCode::BAD_REQUEST, &format!("unexpected query: {pair}")),
            }
        }
        let vault = caller.credential.vault.clone();
        let store = &self.store;
        // Listing reads directories: quick, but off the async threads all the same.
        let listed = tokio::task::block_in_place(|| store.list(&vault, kind, after.as_deref(), limit));
        match listed {
            Ok((entries, next)) => json_response(StatusCode::OK, json!({"entries": entries, "next": next})),
            Err(e) => internal(&e),
        }
    }

    async fn head(&self, caller: &Caller, kind: Kind, name: &str) -> Response<Body> {
        match self.store.size(&caller.credential.vault, kind, name) {
            Ok(Some(size)) => {
                let mut response = Response::new(empty());
                response.headers_mut().insert(CONTENT_LENGTH, HeaderValue::from(size));
                response
            }
            Ok(None) => status_only(StatusCode::NOT_FOUND),
            Err(e) => internal(&e),
        }
    }

    async fn get(&self, caller: &Caller, kind: Kind, name: &str) -> Response<Body> {
        self.stream(&self.store.path(&caller.credential.vault, kind, name)).await
    }

    async fn stream(&self, path: &std::path::Path) -> Response<Body> {
        let file = match tokio::fs::File::open(path).await {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return error(StatusCode::NOT_FOUND, "not stored");
            }
            Err(e) => return internal(&e),
        };
        let size = match file.metadata().await {
            Ok(meta) => meta.len(),
            Err(e) => return internal(&e),
        };
        let body = FileBody { file, remaining: size, buf: vec![0; 64 << 10].into_boxed_slice() };
        let mut response = Response::new(body.boxed());
        response.headers_mut().insert(CONTENT_LENGTH, HeaderValue::from(size));
        response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
        response
    }

    /// Reads and drops a request body of at most `length` bytes, each read
    /// within the body timeout: says whether it all came.
    async fn drain(&self, mut body: Incoming, length: u64) -> bool {
        let mut received = 0u64;
        loop {
            match tokio::time::timeout(self.config.body_timeout, body.frame()).await {
                Ok(None) => return true,
                Ok(Some(Ok(frame))) => {
                    if let Ok(data) = frame.into_data() {
                        received += data.len() as u64;
                        if received > length {
                            return false;
                        }
                    }
                }
                Err(_) | Ok(Some(Err(_))) => return false,
            }
        }
    }

    async fn put(
        &self,
        caller: &Caller,
        kind: Kind,
        name: &str,
        request: Request<Incoming>,
    ) -> Response<Body> {
        let vault = &caller.credential.vault;
        let declared_hash = caller.content_sha256.clone();
        if declared_hash.is_empty() {
            return closing(error(StatusCode::BAD_REQUEST, "an upload's signature must include its SHA-256"));
        }
        let Some(length) = request
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
        else {
            return closing(error(StatusCode::LENGTH_REQUIRED, "Content-Length is required"));
        };
        let max = match kind {
            Kind::Object => self.config.max_object,
            Kind::Manifest => self.config.max_manifest,
        };
        if length > max {
            return closing(error(
                StatusCode::PAYLOAD_TOO_LARGE,
                &format!("{} limit is {max} bytes", kind.as_str()),
            ));
        }
        let audit = |outcome: &str, extra: Value| {
            let mut event = json!({"action": "put", "kind": kind.as_str(), "key": caller.key, "vault": vault,
                "name": name, "size": length, "outcome": outcome});
            if let (Value::Object(event), Value::Object(extra)) = (&mut event, extra) {
                event.extend(extra);
            }
            self.audit.record(event);
        };
        // Uploading it again says it's needed: it isn't to be removed after all. First, so
        // it can't go between being found here and being kept.
        match self.keep(vault, kind, name).and_then(|()| self.store.size(vault, kind, name)) {
            Ok(Some(_)) => {
                audit("exists", json!({}));
                // Read the body we don't need, up to the size limit just checked,
                // so the client can send its next request on this connection.
                let response = json_response(StatusCode::OK, json!({"stored": false}));
                return if self.drain(request.into_body(), length).await {
                    response
                } else {
                    closing(response)
                };
            }
            Ok(None) => {}
            Err(e) => return closing(internal(&e)),
        }
        let quota = match self.sync.bytes(vault) {
            Ok(synced) => caller.quota.saturating_sub(synced),
            Err(e) => return closing(internal(&e)),
        };
        let reservation = match self.store.reserve(vault, kind, length, quota) {
            Ok(reservation) => reservation,
            Err(usage) => {
                audit("over-quota", json!({}));
                return closing(error_with(
                    StatusCode::INSUFFICIENT_STORAGE,
                    "quota exceeded",
                    json!({"quota": caller.quota, "used": usage.bytes + usage.reserved}),
                ));
            }
        };

        let (tmp, hash) = match self.receive(request.into_body(), length, &declared_hash, &audit).await {
            Ok(received) => received,
            Err(refused) => return refused,
        };
        let placed = tokio::task::block_in_place(|| self.store.put_in_place(tmp, vault, kind, name));
        match placed {
            Ok(true) => {
                reservation.commit();
                audit("stored", json!({"sha256": hash}));
                json_response(StatusCode::CREATED, json!({"stored": true, "size": length}))
            }
            Ok(false) => {
                audit("exists", json!({}));
                json_response(StatusCode::OK, json!({"stored": false}))
            }
            Err(e) => internal(&e),
        }
    }

    /// Read an upload of `length` bytes into a synced temporary file, checking it against
    /// the hash `declared`. Returns it and its SHA-256, or the refusal to answer with.
    async fn receive(
        &self,
        mut body: Incoming,
        length: u64,
        declared: &str,
        audit: &(impl Fn(&str, Value) + Sync),
    ) -> Result<(TmpFile, String), Response<Body>> {
        let tmp = self.store.tmp_file();
        let mut file = match tokio::fs::File::create(tmp.path()).await {
            Ok(file) => file,
            Err(e) => return Err(closing(internal(&e))),
        };
        let mut hasher = protocol::sha256::Sha256::default();
        let mut received = 0u64;
        loop {
            let frame = match tokio::time::timeout(self.config.body_timeout, body.frame()).await {
                Err(_) => {
                    audit("timed-out", json!({"received": received}));
                    return Err(error(StatusCode::REQUEST_TIMEOUT, "upload stalled"));
                }
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    // The client went away mid-upload: `tmp` cleans up, and so does the
                    // caller's reservation.
                    audit("interrupted", json!({"received": received}));
                    return Err(error(StatusCode::BAD_REQUEST, &format!("upload interrupted: {e}")));
                }
                Ok(Some(Ok(frame))) => frame,
            };
            let Ok(data) = frame.into_data() else { continue }; // trailers
            received += data.len() as u64;
            if received > length {
                return Err(error(StatusCode::BAD_REQUEST, "body longer than Content-Length"));
            }
            hasher.update(&data);
            if let Err(e) = file.write_all(&data).await {
                return Err(internal(&e));
            }
        }
        if received != length {
            audit("short", json!({"received": received}));
            return Err(error(StatusCode::BAD_REQUEST, "body shorter than Content-Length"));
        }
        let hash = hasher.hex();
        if hash != declared {
            audit("hash-mismatch", json!({"received_sha256": hash}));
            return Err(error(StatusCode::UNPROCESSABLE_ENTITY, "body doesn't match its declared SHA-256"));
        }
        if let Err(e) = async {
            file.flush().await?;
            file.sync_all().await
        }
        .await
        {
            return Err(internal(&e));
        }
        Ok((tmp, hash))
    }

    /// Call off removing an object that's being uploaded.
    fn keep(&self, vault: &str, kind: Kind, name: &str) -> io::Result<()> {
        if kind == Kind::Object && tokio::task::block_in_place(|| self.removals.keep(vault, name))? {
            log::info!("object {name} was uploaded again, so it stays");
            self.audit.record(json!({"action": "keep", "vault": vault, "name": name}));
        }
        Ok(())
    }

    /// `/v1/removals/REST`: ask for an object to go, or how that stands.
    async fn removal(
        &self,
        caller: &Caller,
        rest: &str,
        query: &str,
        request: Request<Incoming>,
    ) -> Response<Body> {
        let vault = &caller.credential.vault;
        let (name, replacement) = match rest.strip_suffix("/replacement") {
            Some(name) => (name, true),
            None => (rest, false),
        };
        if !Kind::Object.valid_name(name) {
            return closing(error(StatusCode::BAD_REQUEST, "not a valid object name"));
        }
        match *request.method() {
            Method::GET if replacement => match self.removals.newest(vault, name) {
                Ok(Some(path)) => self.stream(&path).await,
                Ok(None) => error(StatusCode::NOT_FOUND, "nothing is waiting to replace it"),
                Err(e) => internal(&e),
            },
            Method::GET => match self.removals.get(vault, name) {
                Ok(removal) => json_response(StatusCode::OK, json!(removal)),
                Err(e) => internal(&e),
            },
            Method::PUT if !replacement => self.ask_removal(caller, name, query, request).await,
            _ => closing(error(StatusCode::METHOD_NOT_ALLOWED, "GET, or PUT to ask")),
        }
    }

    async fn ask_removal(
        &self,
        caller: &Caller,
        name: &str,
        query: &str,
        request: Request<Incoming>,
    ) -> Response<Body> {
        let vault = &caller.credential.vault;
        let over = query.strip_prefix("over=").unwrap_or(query);
        if !over.is_empty() && !auth::is_sha256_hex(over) {
            return closing(error(StatusCode::BAD_REQUEST, "over is a SHA-256"));
        }
        let length = request.headers().get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        let length = length.unwrap_or(0);
        let audit = |outcome: &str, extra: Value| {
            let event = json!({"action": "ask-removal", "key": caller.key, "vault": vault, "name": name,
                "size": length, "outcome": outcome});
            self.audit.record(with(event, "detail", extra));
        };
        // A replacement is the object's size, so that's all the room it can take.
        match self.store.size(vault, Kind::Object, name) {
            Ok(Some(size)) if length == 0 || length == size => {}
            Ok(Some(_)) => {
                return closing(error(
                    StatusCode::BAD_REQUEST,
                    "a replacement is the same size as the object",
                ));
            }
            Ok(None) => return closing(json_response(StatusCode::OK, json!({"stored": false}))),
            Err(e) => return closing(internal(&e)),
        }
        let replacement = if length == 0 {
            None
        } else {
            let used =
                match self.sync.bytes(vault).and_then(|b| Ok(b + self.removals.waiting_bytes(vault)?)) {
                    Ok(bytes) => bytes,
                    Err(e) => return closing(internal(&e)),
                };
            if self.store.usage(vault).bytes + used + length > caller.quota {
                return closing(error(StatusCode::INSUFFICIENT_STORAGE, "no room for the replacement"));
            }
            match self.receive(request.into_body(), length, &caller.content_sha256, &audit).await {
                Ok((file, sha256)) => Some(Replacement { file, sha256, over: over.to_string() }),
                Err(refused) => return refused,
            }
        };
        let what = if replacement.is_some() { "replace" } else { "delete" };
        let now = crate::now();
        let due = now + self.config.removal_wait.as_secs();
        let step = Step { asked: now, due, by: caller.key.clone(), replacement: None };
        let asked =
            tokio::task::block_in_place(|| self.removals.ask(&self.store, vault, name, step, replacement));
        match asked {
            Ok(Asked::Due(due)) => {
                log::info!("{} asked to {what} object {name}", caller.credential.name);
                audit(what, json!({"due": due}));
                json_response(StatusCode::OK, json!({"stored": true, "due": due}))
            }
            Ok(Asked::NotStored) => json_response(StatusCode::OK, json!({"stored": false})),
            Ok(Asked::Stale) => error(StatusCode::CONFLICT, "another replacement came first"),
            Ok(Asked::WrongSize) => {
                error(StatusCode::BAD_REQUEST, "a replacement is the same size as the object")
            }
            Err(e) => internal(&e),
        }
    }

    async fn delete(&self, caller: &Caller, kind: Kind, name: &str) -> Response<Body> {
        let vault = &caller.credential.vault;
        let event = json!({"action": "delete", "kind": kind.as_str(), "key": caller.key, "vault": vault, "name": name});
        if caller.credential.role != Role::Admin {
            self.audit.record(with(event, "outcome", "refused"));
            return error(StatusCode::FORBIDDEN, "only an admin credential can delete");
        }
        match tokio::task::block_in_place(|| self.store.delete(vault, kind, name)) {
            Ok(Some(size)) => {
                log::info!("{} deleted {} {name} ({size} bytes)", caller.credential.name, kind.as_str());
                self.audit.record(with(with(event, "outcome", "deleted"), "size", size));
                status_only(StatusCode::NO_CONTENT)
            }
            Ok(None) => error(StatusCode::NOT_FOUND, "not stored"),
            Err(e) => internal(&e),
        }
    }
}

impl Server {
    async fn sync_append(&self, caller: &Caller, log: &str, request: Request<Incoming>) -> Response<Body> {
        if !auth::is_sha256_hex(log) {
            return error(StatusCode::BAD_REQUEST, "a log name is 64 lowercase hex digits");
        }
        let record = match read_small_body(request, &caller.content_sha256, sync::MAX_RECORD).await {
            Ok(record) if !record.is_empty() => record,
            Ok(_) => return error(StatusCode::BAD_REQUEST, "an empty record"),
            Err((status, why)) => return error(status, &why),
        };
        let vault = &caller.credential.vault;
        let appended = tokio::task::block_in_place(|| {
            let usage = self.store.usage(vault);
            let used = usage.bytes + usage.reserved + self.sync.bytes(vault)?;
            if used + record.len() as u64 > caller.quota {
                return Ok(Err(used));
            }
            self.sync.append(vault, log, &record).map(Ok)
        });
        match appended {
            Ok(Ok(seq)) => {
                log::debug!("{} appended sync record {seq} ({} bytes)", caller.credential.name, record.len());
                json_response(StatusCode::CREATED, json!({"seq": seq}))
            }
            Ok(Err(used)) => error_with(
                StatusCode::INSUFFICIENT_STORAGE,
                "quota exceeded",
                json!({"quota": caller.quota, "used": used}),
            ),
            Err(e) => internal(&e),
        }
    }

    fn sync_changes(&self, caller: &Caller, query: &str) -> Response<Body> {
        let (mut after, mut limit) = (0u64, 1000usize);
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            match pair.split_once('=') {
                Some(("after", value)) => match value.parse() {
                    Ok(n) => after = n,
                    Err(_) => return error(StatusCode::BAD_REQUEST, "after is a sequence number"),
                },
                Some(("limit", value)) => match value.parse::<usize>() {
                    Ok(n) if (1..=10_000).contains(&n) => limit = n,
                    _ => return error(StatusCode::BAD_REQUEST, "limit is 1 to 10000"),
                },
                _ => return error(StatusCode::BAD_REQUEST, &format!("unexpected query: {pair}")),
            }
        }
        let vault = &caller.credential.vault;
        let read = tokio::task::block_in_place(|| {
            Ok::<_, io::Error>((self.sync.read(vault, after, limit)?, self.sync.last(vault)?))
        });
        let (entries, last) = match read {
            Ok(read) => read,
            Err(e) => return internal(&e),
        };
        let body = sync::encode(&entries);
        let mut response =
            Response::new(Full::new(Bytes::from(body)).map_err(|never| match never {}).boxed());
        response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
        response.headers_mut().insert("x-sync-last", HeaderValue::from(last));
        response
    }
}

fn with(mut event: Value, field: &str, value: impl Into<Value>) -> Value {
    if let Value::Object(fields) = &mut event {
        fields.insert(field.into(), value.into());
    }
    event
}

/// A small JSON body, checked against the hash its signature declared.
async fn read_small_body(
    request: Request<Incoming>,
    declared_hash: &str,
    max: usize,
) -> Result<Vec<u8>, (StatusCode, String)> {
    let mut body = request.into_body();
    let mut bytes = Vec::new();
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(30), body.frame())
        .await
        .map_err(|_| (StatusCode::REQUEST_TIMEOUT, "request stalled".to_string()))?
    {
        let frame = frame.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        if let Ok(data) = frame.into_data() {
            bytes.extend_from_slice(&data);
            if bytes.len() > max {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "request too large".into()));
            }
        }
    }
    if protocol::sha256::hex(&bytes) != declared_hash {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, "body doesn't match its declared SHA-256".into()));
    }
    Ok(bytes)
}

/// A token bucket per key: `rate` a second, up to `burst` saved up.
#[derive(Default)]
struct Limiter {
    buckets: Mutex<HashMap<String, (f64, Instant)>>,
}

impl Limiter {
    fn allow(&self, key: &str, rate: f64, burst: f64) -> bool {
        let now = Instant::now();
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if buckets.len() > 10_000 {
            // Forget buckets that have refilled: they'd start full again anyway.
            buckets.retain(|_, (tokens, at)| *tokens + now.duration_since(*at).as_secs_f64() * rate < burst);
        }
        let (tokens, at) = buckets.entry(key.to_string()).or_insert((burst, now));
        *tokens = (*tokens + now.duration_since(*at).as_secs_f64() * rate).min(burst);
        *at = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// A file streamed as a response body.
struct FileBody {
    file: tokio::fs::File,
    remaining: u64,
    buf: Box<[u8]>,
}

impl http_body::Body for FileBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let this = self.get_mut();
        if this.remaining == 0 {
            return Poll::Ready(None);
        }
        let mut read = ReadBuf::new(&mut this.buf);
        match Pin::new(&mut this.file).poll_read(cx, &mut read) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(e)) => Poll::Ready(Some(Err(e))),
            Poll::Ready(Ok(())) => {
                let filled = read.filled();
                if filled.is_empty() {
                    return Poll::Ready(Some(Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "file shrank",
                    ))));
                }
                let n = filled.len().min(this.remaining as usize);
                this.remaining -= n as u64;
                Poll::Ready(Some(Ok(Frame::data(Bytes::copy_from_slice(&filled[..n])))))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.remaining == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}

fn empty() -> Body {
    Empty::new().map_err(|never| match never {}).boxed()
}

fn status_only(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(empty());
    *response.status_mut() = status;
    response
}

fn json_response(status: StatusCode, value: Value) -> Response<Body> {
    let mut response =
        Response::new(Full::new(Bytes::from(value.to_string())).map_err(|never| match never {}).boxed());
    *response.status_mut() = status;
    response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

/// `response`, saying the connection closes after it: for a reply sent before
/// the request's body was read. hyper closes such a connection once the reply
/// is out, unless the body happened to have arrived already; without the
/// header a client may send its next request down the closed connection.
fn closing(mut response: Response<Body>) -> Response<Body> {
    response.headers_mut().insert(hyper::header::CONNECTION, HeaderValue::from_static("close"));
    response
}

fn error(status: StatusCode, message: &str) -> Response<Body> {
    json_response(status, json!({"error": message}))
}

fn error_with(status: StatusCode, message: &str, extra: Value) -> Response<Body> {
    json_response(status, with(extra, "error", message))
}

fn internal(e: &io::Error) -> Response<Body> {
    log::error!("{e}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "the server couldn't do that; see its log")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limiter_allows_a_burst_then_the_rate() {
        let limiter = Limiter::default();
        assert!((0..5).all(|_| limiter.allow("k", 0.001, 5.0)));
        assert!(!limiter.allow("k", 0.001, 5.0));
        assert!(limiter.allow("other", 0.001, 5.0));
    }
}
