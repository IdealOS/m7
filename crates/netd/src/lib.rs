//! The `net` service: Wi-Fi and connection status, over NetworkManager ([`nm`])
//! or, for development and tests, a pretend network ([`fake`]).
//!
//! Requests run in their own tasks (joining a network can take seconds). `watch`
//! streams the status when it starts and whenever it changes: netd checks every
//! [`POLL`], and at once after anything it was asked to change.
//!
//! It also turns signing in over SSH on and off ([`ssh`]), for tools, services and the
//! apps granted `remote_login` (Settings): `service:net` alone doesn't open the device.

pub mod fake;
pub mod link;
pub mod nm;
pub mod ssh;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use bus_client::service::{parse, to_value};
use bus_client::{Client, Incoming};
use protocol::BusError;
use protocol::bus::{Sender, code as bus_code};
use protocol::net::{
    BandParams, ConnectParams, NetState, NetStatus, NetworksParams, NetworksResult, SsidParams, WifiParams,
    code, method,
};
use protocol::perm::{self, capability};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify};

/// How often `watch` checks for changes nobody asked netd for.
pub const POLL: Duration = Duration::from_secs(3);

/// Why a request failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn unavailable(m: impl Into<String>) -> Error {
        Error { code: code::UNAVAILABLE, message: m.into() }
    }
    pub fn failed(m: impl Into<String>) -> Error {
        Error { code: code::CONNECT_FAILED, message: m.into() }
    }
    pub fn not_found(m: impl Into<String>) -> Error {
        Error { code: code::NOT_FOUND, message: m.into() }
    }
}

impl From<Error> for BusError {
    fn from(e: Error) -> BusError {
        BusError { code: e.code.into(), message: e.message }
    }
}

/// Where netd gets its network from.
pub enum Backend {
    Nm(nm::Nm),
    Fake(fake::Fake),
    /// No NetworkManager: every status says so.
    None,
}

impl Backend {
    /// Turn Wi-Fi off and on again, a few seconds apart: what brings back a radio
    /// that has gone deaf (see [`link`]).
    async fn reset_wifi(&self) -> Result<(), Error> {
        let Backend::Nm(nm) = self else { return Ok(()) };
        nm.set_wifi(false).await?;
        tokio::time::sleep(Duration::from_secs(5)).await;
        nm.set_wifi(true).await
    }

    pub async fn status(&self) -> Result<NetStatus, Error> {
        match self {
            Backend::Nm(nm) => nm.status().await,
            Backend::Fake(f) => Ok(f.status()),
            Backend::None => Ok(NetStatus {
                state: NetState::Unavailable,
                connections: Vec::new(),
                wifi_enabled: false,
                wifi_present: false,
            }),
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::STATUS => Ok(to_value(self.status().await?)),
            method::NETWORKS => {
                let p: NetworksParams = parse(if params.is_null() { serde_json::json!({}) } else { params })?;
                let networks = match self {
                    Backend::Nm(nm) => nm.networks(p.rescan).await?,
                    Backend::Fake(f) => f.networks()?,
                    Backend::None => Vec::new(),
                };
                Ok(to_value(NetworksResult { networks }))
            }
            method::CONNECT => {
                let p: ConnectParams = parse(params)?;
                match self {
                    Backend::Nm(nm) => nm.connect_wifi(&p.ssid, p.password.as_deref()).await?,
                    Backend::Fake(f) => f.connect(&p.ssid, p.password.as_deref())?,
                    Backend::None => return Err(Error::unavailable("no NetworkManager").into()),
                }
                log::info!("netd: joined {:?}", p.ssid);
                Ok(Value::Null)
            }
            method::DISCONNECT => {
                match self {
                    Backend::Nm(nm) => nm.disconnect().await?,
                    Backend::Fake(f) => f.disconnect(),
                    Backend::None => return Err(Error::unavailable("no NetworkManager").into()),
                }
                Ok(Value::Null)
            }
            method::FORGET => {
                let p: SsidParams = parse(params)?;
                match self {
                    Backend::Nm(nm) => nm.forget(&p.ssid).await?,
                    Backend::Fake(f) => f.forget(&p.ssid)?,
                    Backend::None => return Err(Error::unavailable("no NetworkManager").into()),
                }
                Ok(Value::Null)
            }
            method::SET_WIFI => {
                let p: WifiParams = parse(params)?;
                match self {
                    Backend::Nm(nm) => nm.set_wifi(p.enabled).await?,
                    Backend::Fake(f) => f.set_wifi(p.enabled),
                    Backend::None => return Err(Error::unavailable("no NetworkManager").into()),
                }
                Ok(Value::Null)
            }
            method::SET_BAND => {
                let p: BandParams = parse(params)?;
                match self {
                    Backend::Nm(nm) => nm.set_band(&p.ssid, p.band).await?,
                    Backend::Fake(f) => f.set_band(&p.ssid, p.band)?,
                    Backend::None => return Err(Error::unavailable("no NetworkManager").into()),
                }
                log::info!("netd: {:?} is joined by {:?}", p.ssid, p.band);
                Ok(Value::Null)
            }
            other => Err(BusError {
                code: bus_code::BAD_REQUEST.into(),
                message: format!("net has no method {other:?}"),
            }),
        }
    }
}

/// The apps granted `remote_login`. Until the grants are known, none are.
type Granted = Arc<std::sync::Mutex<HashSet<String>>>;

/// Keep `granted` up with permd's table.
async fn follow_grants(bus: Client, granted: Granted) {
    let mut sub = match bus.subscribe(perm::GRANTS_TOPIC).await {
        Ok(sub) => sub,
        Err(e) => return log::error!("netd: can't follow grants: {e}"),
    };
    let mut newest = -1;
    let mut take = |table: Value| match serde_json::from_value::<perm::GrantsResult>(table) {
        Ok(table) if table.version < newest => {}
        Ok(table) => {
            newest = table.version;
            let rule = perm::Rule::capability(capability::REMOTE_LOGIN);
            *granted.lock().unwrap() =
                table.grants.into_iter().filter(|g| g.rule == rule).map(|g| g.app).collect();
        }
        Err(e) => log::warn!("netd: ignored grants that make no sense: {e}"),
    };
    match bus.request(perm::SERVICE, perm::method::GRANTS, json!({})).await {
        Ok(table) => take(table),
        Err(e) => log::warn!("netd: can't read the grants yet: {e}"),
    }
    while let Some(p) = sub.next().await {
        if p.from == Some(Sender::Service(perm::SERVICE.into())) {
            take(p.data);
        }
    }
}

/// The `ssh_*` methods.
async fn call_ssh(
    ssh: &ssh::Ssh,
    from: Option<&Sender>,
    granted: &Granted,
    method: &str,
) -> Result<Value, BusError> {
    if let Some(Sender::App { app, .. }) = from
        && !granted.lock().unwrap().contains(app)
    {
        return Err(BusError {
            code: bus_code::PERMISSION_DENIED.into(),
            message: format!("{app} may not turn SSH on or off"),
        });
    }
    match method {
        method::SSH_ON => {
            let on = ssh.on().await?;
            log::info!("netd: SSH turned on");
            Ok(to_value(on))
        }
        method::SSH_OFF => {
            ssh.off().await?;
            log::info!("netd: SSH turned off");
            Ok(Value::Null)
        }
        _ => Ok(to_value(ssh.status().await?)),
    }
}

/// Serve `backend` and `ssh` on `bus`, which must already have claimed `net`.
pub async fn serve(bus: Client, backend: Backend, ssh: ssh::Ssh) -> Result<(), String> {
    serve_every(bus, backend, ssh, POLL).await
}

/// [`serve`], looking for changes every `poll` while something watches.
pub async fn serve_every(bus: Client, backend: Backend, ssh: ssh::Ssh, poll: Duration) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let backend = Arc::new(backend);
    // One at a time: turning it on and off at once would leave it half done.
    let ssh = Arc::new(Mutex::new(ssh));
    let granted = Granted::default();
    let grants_task = tokio::spawn(follow_grants(bus.clone(), granted.clone()));
    let watchers: Arc<Mutex<Vec<u64>>> = Arc::default();
    let changed = Arc::new(Notify::new());
    // Push the status to watchers when it changes.
    let watch_task = {
        let (bus, backend, watchers, changed) =
            (bus.clone(), backend.clone(), watchers.clone(), changed.clone());
        tokio::spawn(async move {
            let mut last: Option<NetStatus> = backend.status().await.ok();
            loop {
                // Reading the status is some twenty calls to NetworkManager.
                // With nobody watching there is nobody to tell, so no poll:
                // netd sleeps until a watcher comes or a request changes
                // something (#1806).
                let watched = !watchers.lock().await.is_empty();
                tokio::select! {
                    _ = tokio::time::sleep(poll), if watched => {}
                    _ = changed.notified() => {}
                }
                let Ok(now) = backend.status().await else { continue };
                if last.as_ref() != Some(&now) {
                    let v = to_value(&now);
                    for &w in watchers.lock().await.iter() {
                        let _ = bus.stream(w, v.clone()).await;
                    }
                    last = Some(now);
                }
            }
        })
    };
    // A Wi-Fi link that has gone deaf is turned off and on (see `link`). Only with
    // NetworkManager: a pretend network has no radio.
    let link_task = matches!(*backend, Backend::Nm(_)).then(|| {
        let (backend, changed) = (backend.clone(), changed.clone());
        tokio::spawn(async move {
            let mut watch = link::Watch::default();
            loop {
                tokio::time::sleep(link::EVERY).await;
                let Some(alive) = link::check().await else { continue };
                if watch.saw(alive, tokio::time::Instant::now()) {
                    log::warn!(
                        "netd: the router hasn't answered for {} checks: turning Wi-Fi off and on",
                        link::FAILS
                    );
                    if let Err(e) = backend.reset_wifi().await {
                        log::warn!("netd: turning Wi-Fi off and on failed: {}", e.message);
                    }
                    changed.notify_one();
                }
            }
        })
    });
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, stream: true, .. } if method == method::WATCH => {
                let status = backend.status().await.map(to_value);
                match status {
                    Ok(v) => {
                        let _ = bus.stream(id, v).await;
                        watchers.lock().await.push(id);
                        // Start the poll, if this is the first.
                        changed.notify_one();
                    }
                    Err(e) => {
                        let _ = bus.respond(id, Err(e.into())).await;
                    }
                }
            }
            Incoming::Request { id, method, .. } if method == method::WATCH => {
                let e = BusError {
                    code: bus_code::BAD_REQUEST.into(),
                    message: "watch must be sent as a streamed request".into(),
                };
                let _ = bus.respond(id, Err(e)).await;
            }
            Incoming::Request { id, method, from, .. }
                if matches!(method.as_str(), method::SSH_STATUS | method::SSH_ON | method::SSH_OFF) =>
            {
                let (bus, ssh, granted) = (bus.clone(), ssh.clone(), granted.clone());
                tokio::spawn(async move {
                    let answer = call_ssh(&*ssh.lock().await, from.as_ref(), &granted, &method).await;
                    let _ = bus.respond(id, answer).await;
                });
            }
            Incoming::Request { id, method, params, .. } => {
                let (bus, backend, changed) = (bus.clone(), backend.clone(), changed.clone());
                tokio::spawn(async move {
                    let changes = !matches!(method.as_str(), method::STATUS | method::NETWORKS);
                    let answer = backend.call(&method, params).await;
                    let _ = bus.respond(id, answer).await;
                    if changes {
                        changed.notify_one();
                    }
                });
            }
            Incoming::Cancel { id } => watchers.lock().await.retain(|w| *w != id),
        }
    }
    watch_task.abort();
    if let Some(t) = link_task {
        t.abort();
    }
    grants_task.abort();
    Ok(())
}
