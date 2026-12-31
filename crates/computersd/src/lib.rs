//! The `computers` service: while it's on, the user's other computers may control this
//! one with their mouse and keyboard (see [`protocol::computers`] for the methods, and
//! `computer-link` for the connection).
//!
//! Three things stand between the network and the desktop. Only addresses of a home
//! network are answered. The handshake needs a key derived from the vault's, which
//! backupd gives this service alone, so only computers that sync with this one get
//! through it. And one that does is only listed, until the user allows it: in the prompt
//! the compositor shows when it first asks, or in Settings.
//! Then the compositor puts it in control ([`protocol::scene`]'s `control_start`), shows
//! that, and lets the user end it.
//!
//! A Mac may also pass on its messages, to be shown here ([`share`]). That's off, and
//! allowed, on its own. chatd-imessage keeps them, and is told which computers' it may.

mod attend;
mod known;
mod share;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use bus_client::service::{bad_request, error, parse, to_value, wait_for_service};
use bus_client::{CallError, Client, Incoming};
use computer_link::relay::{self, Allowed};
use computer_link::{Identity, MDNS_SERVICES, PORT, Peer};
use known::Known;
use mdns::offer::{Offer, Offering};
use protocol::backup::{self, ComputersKey};
use protocol::bus::BusError;
use protocol::computers::{ComputerParams, ComputersStatus, Permission, SetParams, code, method};
use protocol::scene::{self, AskComputerParams, PromptResult};
use protocol::secrets;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::watch;
use zeroize::Zeroizing;

/// The most connections at once, handshakes included.
const MAX_CONNECTIONS: usize = 16;
/// How long until listening is tried again when it couldn't be.
const RETRY: Duration = Duration::from_secs(5);
/// How long until chatd-imessage is told again whose messages it may keep, if it wasn't
/// there to hear it.
const TELL_AGAIN: Duration = Duration::from_secs(10);
/// How long the user is asked about a computer. After that it can be allowed in Settings.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The secret this computer's key pair is kept as.
const IDENTITY: &str = "identity";

/// How computersd runs.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where it keeps `computers.json`: `/data/computers` on the device.
    pub state_dir: PathBuf,
    /// Where it listens while it's on.
    pub listen: SocketAddr,
    /// What this computer calls itself.
    pub name: String,
    /// Whether to answer those looking for it on the network.
    pub offer: bool,
}

impl Config {
    pub fn new(state_dir: PathBuf) -> Config {
        Config { state_dir, listen: (Ipv4Addr::UNSPECIFIED, PORT).into(), name: hostname(), offer: true }
    }
}

pub(crate) struct Service {
    pub bus: Client,
    config: Config,
    identity: Identity,
    pub known: RefCell<Known>,
    /// The key of the computer in control.
    controlling: RefCell<Option<String>>,
    /// How many connections each computer, by key, has for its messages.
    sharing: RefCell<HashMap<String, usize>>,
    /// What the user was asked about since the start, by key: one that's removed asks
    /// again within seconds, and the prompt mustn't come back with it.
    prompted: RefCell<Vec<(String, Permission)>>,
    /// Why it isn't listening although it's on.
    problem: RefCell<Option<String>>,
    /// Bumped whenever any of that changes.
    changed: watch::Sender<u64>,
    connections: Cell<usize>,
}

impl Service {
    pub fn status(&self) -> ComputersStatus {
        let known = self.known.borrow();
        ComputersStatus {
            on: known.on(Permission::Control),
            messages: known.on(Permission::Messages),
            problem: self.problem.borrow().clone(),
            computers: known
                .list(self.controlling.borrow().as_deref(), |key| self.sharing.borrow().contains_key(key)),
        }
    }

    pub fn change(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn set_controlling(&self, key: Option<&str>) {
        *self.controlling.borrow_mut() = key.map(str::to_owned);
        self.change();
    }

    pub fn is_controlling(&self, key: &str) -> bool {
        self.controlling.borrow().as_deref() == Some(key)
    }

    /// `key` is connected for its messages until what this returns is dropped.
    pub fn sharing(self: &Rc<Self>, key: &str) -> Sharing {
        *self.sharing.borrow_mut().entry(key.into()).or_default() += 1;
        self.change();
        Sharing { service: self.clone(), key: key.into() }
    }

    /// Ask the user, on the screen, whether `peer` may do `what`. It's listed in Settings
    /// too, and once that's answered there the prompt goes.
    pub fn ask_user(self: &Rc<Self>, peer: &Peer, what: Permission) {
        let asked = (peer.key.clone(), what);
        if self.prompted.borrow().contains(&asked) {
            return;
        }
        self.prompted.borrow_mut().push(asked);
        let (service, key, name) = (self.clone(), peer.key.clone(), peer.name.clone());
        tokio::task::spawn_local(async move {
            let params = to_value(AskComputerParams { name, permission: what });
            let answer = service.bus.request_timeout(
                scene::SERVICE,
                scene::method::ASK_COMPUTER,
                params,
                PROMPT_TIMEOUT,
            );
            let mut changes = service.changes();
            let settled = async {
                while service.known.borrow().allowed(&key, what) == Some(false) {
                    if changes.changed().await.is_err() {
                        return;
                    }
                }
            };
            tokio::select! {
                answer = answer => match answer {
                    Ok(v) if parse(v.clone()).is_ok_and(|PromptResult { allow }| allow) => {
                        if service.known.borrow_mut().allow(&key, what) {
                            service.change();
                        }
                    }
                    Ok(_) => log::info!("computersd: the user turned a computer down"),
                    Err(e) => log::info!("computersd: the user wasn't asked about a computer: {e}"),
                },
                // Dropped, the question is taken back.
                () = settled => {}
            }
        });
    }

    fn set_problem(&self, problem: Option<String>) {
        if *self.problem.borrow() == problem {
            return;
        }
        if let Some(p) = &problem {
            log::warn!("computersd: not listening: {p}");
        }
        *self.problem.borrow_mut() = problem;
        self.change();
    }

    /// The key this vault's computers share.
    async fn shared(&self) -> Result<Zeroizing<[u8; 32]>, BusError> {
        let answer = self.bus.request(backup::SERVICE, backup::method::COMPUTERS_KEY, Value::Null).await;
        let v = answer.map_err(|e| match e {
            CallError::Bus(e) if e.code == backup::code::NOT_SET_UP => error(
                code::NOT_SET_UP,
                "Turn on offsite backup first: your computers know each other by the backup they share",
            ),
            e => error(code::FAILED, format!("backup: {e}")),
        })?;
        let mut key = Zeroizing::new([0; 32]);
        serde_json::from_value::<ComputersKey>(v)
            .ok()
            .and_then(|k| hex::decode_to_slice(k.key, &mut key[..]).ok())
            .ok_or_else(|| error(code::FAILED, "backup answered oddly"))?;
        Ok(key)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, BusError> {
        let no_such = || error(code::NOT_FOUND, "there's no such computer");
        match method {
            method::STATUS => {}
            method::SET => {
                let SetParams { on, messages } = parse(params)?;
                if on == Some(true) || messages == Some(true) {
                    self.shared().await?;
                }
                for (what, on) in [(Permission::Control, on), (Permission::Messages, messages)] {
                    if on.is_some_and(|on| self.known.borrow().on(what) != on) {
                        self.known.borrow_mut().set_on(what, on == Some(true));
                        self.change();
                    }
                }
            }
            method::ALLOW => {
                let ComputerParams { key, permission } = parse(params)?;
                if !self.known.borrow_mut().allow(&key, permission) {
                    return Err(no_such());
                }
                self.change();
            }
            method::REMOVE => {
                let ComputerParams { key, permission } = parse(params)?;
                if !self.known.borrow_mut().remove(&key, permission) {
                    return Err(no_such());
                }
                self.change();
            }
            method::WATCH => return Err(bad_request("watch must be sent as a streamed request")),
            other => return Err(bad_request(format!("computers has no method {other:?}"))),
        }
        Ok(to_value(self.status()))
    }
}

pub(crate) struct Sharing {
    service: Rc<Service>,
    key: String,
}

impl Drop for Sharing {
    fn drop(&mut self) {
        let mut sharing = self.service.sharing.borrow_mut();
        if let Some(n) = sharing.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                sharing.remove(&self.key);
            }
        }
        drop(sharing);
        self.service.change();
    }
}

/// Serve `computers` on `bus` (which has claimed it) until the bus closes. Call it in a
/// `LocalSet`.
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    wait_for_service(&bus, "computersd", secrets::SERVICE).await?;
    let service = Rc::new(Service {
        identity: identity(&bus).await?,
        bus: bus.clone(),
        known: RefCell::new(Known::load(&config.state_dir.join("computers.json"))),
        config,
        controlling: RefCell::default(),
        sharing: RefCell::default(),
        prompted: RefCell::default(),
        problem: RefCell::default(),
        changed: watch::Sender::new(0),
        connections: Cell::new(0),
    });
    let watchers: Rc<RefCell<Vec<u64>>> = Rc::default();
    let listening = tokio::task::spawn_local(listen(service.clone()));
    let keeping = tokio::task::spawn_local(tell_allowed(service.clone()));
    let telling = {
        let (service, watchers) = (service.clone(), watchers.clone());
        tokio::task::spawn_local(async move {
            let mut changes = service.changes();
            while changes.changed().await.is_ok() {
                let v = to_value(service.status());
                let to = watchers.borrow().clone();
                for w in to {
                    let _ = service.bus.stream(w, v.clone()).await;
                }
            }
        })
    };
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, stream: true, .. } if method == method::WATCH => {
                let _ = bus.stream(id, to_value(service.status())).await;
                watchers.borrow_mut().push(id);
            }
            Incoming::Request { id, method, params, .. } => {
                let service = service.clone();
                tokio::task::spawn_local(async move {
                    let answer = service.call(&method, params).await;
                    let _ = service.bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => watchers.borrow_mut().retain(|w| *w != id),
        }
    }
    listening.abort();
    keeping.abort();
    telling.abort();
    Ok(())
}

/// This computer's key pair, made the first time.
async fn identity(bus: &Client) -> Result<Identity, String> {
    match bus.request(secrets::SERVICE, secrets::method::GET, json!({"name": IDENTITY})).await {
        Ok(v) => {
            if let Some(me) = v["value"].as_str().and_then(Identity::from_hex) {
                return Ok(me);
            }
            log::warn!("computersd: this computer's key was damaged; making another");
        }
        Err(CallError::Bus(e)) if e.code == "not_found" => {}
        Err(e) => return Err(format!("this computer's key: {e}")),
    }
    let me = Identity::generate();
    let keep = json!({"name": IDENTITY, "value": *me.to_hex()});
    bus.request(secrets::SERVICE, secrets::method::PUT, keep)
        .await
        .map_err(|e| format!("keeping this computer's key: {e}"))?;
    Ok(me)
}

/// Keep chatd-imessage told of whose messages it may keep, so that the others' go: from
/// the start, since one may have been removed while it wasn't there.
async fn tell_allowed(service: Rc<Service>) {
    let mut changes = service.changes();
    let mut told = None;
    loop {
        changes.mark_unchanged();
        let computers = service.known.borrow().all_allowed(Permission::Messages);
        if told.as_ref() != Some(&computers) {
            let allowed = Allowed { computers: computers.clone() };
            match share::relay(&service.bus, relay::method::ALLOWED, allowed).await {
                Ok(_) => told = Some(computers),
                Err(e) => {
                    log::debug!("computersd: {e}");
                    let _ = tokio::time::timeout(TELL_AGAIN, changes.changed()).await;
                }
            }
            continue;
        }
        if changes.changed().await.is_err() {
            return;
        }
    }
}

/// Listen whenever it's on.
async fn listen(service: Rc<Service>) {
    let mut changes = service.changes();
    loop {
        // Whatever changes from here on is heard of below.
        changes.mark_unchanged();
        if !service.known.borrow().listening() {
            service.set_problem(None);
            if changes.changed().await.is_err() {
                return;
            }
            continue;
        }
        let why = match TcpListener::bind(service.config.listen).await {
            Ok(listener) => match service.shared().await {
                Ok(_) => {
                    service.set_problem(None);
                    accept(&service, listener, &mut changes).await;
                    continue;
                }
                Err(e) => e.message,
            },
            Err(e) => format!("port {}: {e}", service.config.listen.port()),
        };
        service.set_problem(Some(why));
        tokio::time::sleep(RETRY).await;
    }
}

impl Service {
    fn offer(&self, port: u16) -> Option<Offering> {
        // Its key tells it from another computer of the same name.
        let instance = format!("{}-{}", host_label(&self.config.name), &self.identity.key()[..6]);
        let txt = vec![format!("name={}", self.config.name), format!("key={}", self.identity.key())];
        let offer = Offer { services: MDNS_SERVICES.map(String::from).into(), instance, port, txt };
        self.config.offer.then(|| Offering::start(offer))
    }
}

/// Take connections until it's turned off.
async fn accept(service: &Rc<Service>, listener: TcpListener, changes: &mut watch::Receiver<u64>) {
    let port = listener.local_addr().map_or(PORT, |a| a.port());
    log::info!("computersd: listening on port {port}");
    let _offering = service.offer(port);
    loop {
        tokio::select! {
            changed = changes.changed() => {
                if changed.is_err() || !service.known.borrow().listening() {
                    log::info!("computersd: not listening any more");
                    return;
                }
            }
            taken = listener.accept() => match taken {
                Ok((socket, from)) if at_home(from.ip()) && service.connections.get() < MAX_CONNECTIONS => {
                    let service = service.clone();
                    service.connections.set(service.connections.get() + 1);
                    tokio::task::spawn_local(async move {
                        if let Err(e) = attend::attend(&service, socket).await {
                            log::info!("computersd: {from} went: {e}");
                        }
                        service.connections.set(service.connections.get() - 1);
                    });
                }
                Ok((_, from)) => log::info!("computersd: hung up on {from}"),
                Err(e) => {
                    log::warn!("computersd: taking a connection: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }
}

/// Whether `ip` is of a home network, or this computer.
fn at_home(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(_) => false, // it listens on IPv4 alone
    }
}

/// `name` as a DNS label: lowercase letters, digits and hyphens, and room for a suffix.
fn host_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .take(40)
        .collect();
    let label = label.trim_matches('-');
    if label.is_empty() { "moxon".into() } else { label.into() }
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "moxon".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_home_networks_addresses_are_answered() {
        for (ip, home) in [
            ("192.168.86.20", true),
            ("10.1.2.3", true),
            ("169.254.3.4", true),
            ("127.0.0.1", true),
            ("8.8.8.8", false),
            ("172.32.0.1", false),
            ("::1", false),
        ] {
            assert_eq!(at_home(ip.parse().unwrap()), home, "{ip}");
        }
    }

    #[test]
    fn names_become_labels() {
        assert_eq!(host_label("Josh's Pi"), "josh-s-pi");
        assert_eq!(host_label("日本"), "moxon");
    }
}
