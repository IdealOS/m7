//! The broker's routing rules, as a synchronous state machine.
//!
//! [`Router::handle`] takes one [`Event`] (a connection opened or closed, a message
//! arrived, the clock moved) and appends the resulting [`Action`]s. It does no I/O
//! and reads no clock, so every rule here is tested without sockets or sleeps;
//! `server.rs` is the thin async shell that feeds it.
//!
//! Requests are addressed to names. The router gives each forwarded request its own
//! id, so two clients can both use id 1, and maps the service's response back to
//! the requester's id. A request ends exactly once: with the service's response, a
//! `timeout` or `service_gone` error from the broker, or the requester's cancel.
//!
//! A streamed request (`"stream": true`) has no timeout, and the service may send
//! any number of `stream` frames on it before its response; they are forwarded to
//! the requester the same way. It ends the same ways, apart from the timeout.
//!
//! `tap_app` follows one app's traffic for a tapper (the Inspector): every message
//! the app's connections send, and every message delivered to them, summarized as
//! a [`TapAppEvent`] part on the tapper's streamed request. Bodies are cut short,
//! traffic with [`REDACTED_SERVICES`] has none, and the parts themselves are never
//! traced again, so an app tapping itself doesn't loop.
//!
//! File descriptors never pass through the router. It only carries each message's
//! `fds` count to the message it forwards; the shell sends the descriptors that
//! arrived with a message along with whichever action declares them.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use protocol::broker::{
    AdoptApp, AdoptParams, AdoptResult, AdoptSystem, HelloResult, ListResult, MAX_TAPS, NameParams,
    REDACTED_SERVICES, SpeaksParams, SystemTrust, TAP_BODY_BYTES, TapAppEvent, TapAppParams, TapDir,
    TapEvent, method,
};
use protocol::bus::{
    self, BROKER, BusError, DEFAULT_TIMEOUT_MS, MAX_NAMES, MAX_PENDING_REQUESTS, MAX_STREAMS,
    MAX_SUBSCRIPTIONS, MAX_TIMEOUT_MS, Message, Sender, TAP_TOPIC, code,
};
use protocol::perm::capability::INSPECT_BUS;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub type ConnId = u64;

/// How much a connection is trusted, fixed when it connects.
#[derive(Debug, Clone, PartialEq)]
pub enum Trust {
    /// Reached the broker's socket as the broker's own user (or root): a system
    /// service or a developer tool. May claim names and tap the bus.
    System,
    /// An app's connection, handed over by `session`. May not claim names or tap.
    App { app: String },
    /// The connection `session` holds, which `busd` inherited at startup. Trusted
    /// like `System`, and the only one that may hand the broker new connections.
    Session,
}

#[derive(Debug, Clone)]
pub enum Event {
    Opened {
        conn: ConnId,
        trust: Trust,
        /// For a connection session handed over: the `adopt` request to answer.
        adopted_for: Option<(ConnId, u64)>,
    },
    Message {
        conn: ConnId,
        msg: Message,
    },
    Closed {
        conn: ConnId,
    },
    /// The clock reached [`Router::next_deadline`]; expire overdue requests.
    Tick,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    /// Send `msg` to each connection in `to`.
    Deliver { to: Vec<ConnId>, msg: Message },
    /// Start a connection on the descriptor that came with request `id` from
    /// `requester`, then report back with [`Event::Opened`]'s `adopted_for`.
    Adopt { requester: ConnId, id: u64, trust: Trust },
}

/// Decides whether a message may be delivered. Every request (other than to the
/// broker itself), publish and subscribe passes through it. busd runs with
/// [`crate::policy::Grants`]; tests often use [`AllowAll`].
pub trait Policy: Send {
    fn check(&self, sender: &Sender, msg: &Message) -> Result<(), BusError>;

    /// Sees every publish the broker delivers, stamped, after it passed
    /// [`Policy::check`]: how a policy follows permd's grant table.
    fn observe(&mut self, _sender: &Sender, _msg: &Message) {}

    /// Whether `sender` holds `capability`, for what the broker itself gates
    /// (`tap_app`). Asked only about apps' connections.
    fn has(&self, _sender: &Sender, _capability: &str) -> bool {
        true
    }
}

pub struct AllowAll;

impl Policy for AllowAll {
    fn check(&self, _: &Sender, _: &Message) -> Result<(), BusError> {
        Ok(())
    }
}

struct Conn {
    trust: Trust,
    /// Names this connection claimed, oldest first; the first is how it's stamped.
    names: Vec<String>,
    subs: Vec<String>,
    /// Requests this connection sent that are still waiting for an answer, not
    /// counting streamed ones.
    waiting: usize,
    /// Streamed requests this connection sent that are still open.
    streams: usize,
    /// The version of the protocols it said it speaks (`speaks`), if it said.
    speaks: Option<u32>,
}

struct Pending {
    requester: ConnId,
    /// The id the requester used.
    client_id: u64,
    service: ConnId,
    /// `None` for a streamed request, which has no timeout.
    deadline: Option<Instant>,
}

impl Pending {
    fn streamed(&self) -> bool {
        self.deadline.is_none()
    }
}

pub struct Router {
    policy: Box<dyn Policy>,
    conns: HashMap<ConnId, Conn>,
    names: HashMap<String, ConnId>,
    /// The oldest version of the protocols each name's service still serves, for
    /// those that said (`claim`'s `oldest`).
    oldest: HashMap<String, u32>,
    /// Keyed by the id the broker gave the forwarded request.
    pending: HashMap<u64, Pending>,
    /// (requester, client id) to broker id, for cancels.
    by_client: HashMap<(ConnId, u64), u64>,
    deadlines: BTreeSet<(Instant, u64)>,
    next_id: u64,
    /// Open `tap_app` streams: (tapper, its request id) to the app it follows.
    taps: HashMap<(ConnId, u64), String>,
}

impl Router {
    pub fn new(policy: Box<dyn Policy>) -> Router {
        Router {
            policy,
            conns: HashMap::new(),
            names: HashMap::new(),
            oldest: HashMap::new(),
            pending: HashMap::new(),
            by_client: HashMap::new(),
            deadlines: BTreeSet::new(),
            next_id: 1,
            taps: HashMap::new(),
        }
    }

    /// When the next request times out, if any is pending.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.deadlines.first().map(|(t, _)| *t)
    }

    pub fn handle(&mut self, now: Instant, event: Event, out: &mut Vec<Action>) {
        match event {
            Event::Opened { conn, trust, adopted_for } => {
                self.conns.insert(
                    conn,
                    Conn { trust, names: Vec::new(), subs: Vec::new(), waiting: 0, streams: 0, speaks: None },
                );
                // Session may have gone while the connection was being set up.
                if let Some((requester, id)) = adopted_for
                    && self.conns.contains_key(&requester)
                {
                    out.push(Action::Deliver {
                        to: vec![requester],
                        msg: Message::ok(id, to_value(AdoptResult { conn })),
                    });
                }
            }
            Event::Message { conn, msg } => {
                if let Some(sender) = self.sender(conn) {
                    self.tap(conn, &sender, &msg, out);
                    let start = out.len();
                    let sent = self.sent_event(conn, &msg);
                    let cause = Cause { conn: Some(conn), peer: label(&sender), redact: self.redacted(conn) };
                    self.message(now, conn, sender, msg, out);
                    self.tap_apps(sent, &cause, start, out);
                }
            }
            Event::Closed { conn } => {
                let peer = self.sender(conn).map(|s| label(&s)).unwrap_or_default();
                let cause = Cause { conn: Some(conn), peer, redact: self.redacted(conn) };
                let start = out.len();
                self.close(conn, out);
                self.tap_apps(None, &cause, start, out);
            }
            Event::Tick => {
                let start = out.len();
                self.expire(now, out);
                self.tap_apps(None, &Cause { conn: None, peer: BROKER.into(), redact: false }, start, out);
            }
        }
    }

    /// How messages from `conn` are stamped.
    fn sender(&self, conn: ConnId) -> Option<Sender> {
        let c = self.conns.get(&conn)?;
        Some(match (&c.trust, c.names.first()) {
            (_, Some(name)) => Sender::Service(name.clone()),
            (Trust::App { app }, None) => Sender::App { app: app.clone(), conn },
            (Trust::System | Trust::Session, None) => Sender::Conn(conn),
        })
    }

    fn message(&mut self, now: Instant, conn: ConnId, sender: Sender, msg: Message, out: &mut Vec<Action>) {
        match msg {
            Message::Request { id, ref to, ref method, ref params, fds, stream, .. } if to == BROKER => {
                if method == method::TAP_APP {
                    if let Err(e) = self.tap_app(conn, &sender, id, params, stream) {
                        out.push(Action::Deliver { to: vec![conn], msg: Message::failed(id, e) });
                    }
                    return;
                }
                if method == method::ADOPT {
                    return match self.adopt(conn, params, fds) {
                        Ok(trust) => out.push(Action::Adopt { requester: conn, id, trust }),
                        Err(e) => out.push(Action::Deliver { to: vec![conn], msg: Message::failed(id, e) }),
                    };
                }
                let reply = self.broker(conn, &sender, id, method, params);
                out.push(Action::Deliver { to: vec![conn], msg: reply });
            }
            Message::Request { id, to, method, params, timeout_ms, stream, fds, .. } => {
                let mut reply = |msg| out.push(Action::Deliver { to: vec![conn], msg });
                let Some(&service) = self.names.get(&to) else {
                    return reply(Message::err(id, code::NO_SUCH_SERVICE, format!("no service named {to}")));
                };
                if self.by_client.contains_key(&(conn, id)) {
                    return reply(Message::err(
                        id,
                        code::BAD_REQUEST,
                        format!("request {id} is already pending"),
                    ));
                }
                if stream && timeout_ms.is_some() {
                    return reply(Message::err(id, code::BAD_REQUEST, "a streamed request has no timeout"));
                }
                let c = self.conns.get(&conn).expect("sender exists");
                if let (Some(speaks), Some(&oldest)) = (c.speaks, self.oldest.get(&to))
                    && speaks < oldest
                {
                    return reply(Message::err(
                        id,
                        code::TOO_OLD,
                        format!(
                            "this program was built for an older idealos (protocol {speaks}), and {to} \
                             now needs protocol {oldest} or newer: update or reinstall it"
                        ),
                    ));
                }
                if stream && c.streams >= MAX_STREAMS {
                    return reply(Message::err(
                        id,
                        code::LIMIT_EXCEEDED,
                        format!("more than {MAX_STREAMS} streamed requests open"),
                    ));
                }
                if !stream && c.waiting >= MAX_PENDING_REQUESTS {
                    return reply(Message::err(
                        id,
                        code::LIMIT_EXCEEDED,
                        format!("more than {MAX_PENDING_REQUESTS} requests waiting for answers"),
                    ));
                }
                let forwarded = Message::Request {
                    id: self.next_id,
                    to,
                    method,
                    params,
                    timeout_ms,
                    stream,
                    fds,
                    from: Some(sender.clone()),
                };
                if let Err(e) = self.policy.check(&sender, &forwarded) {
                    return reply(Message::failed(id, e));
                }
                let bus_id = self.next_id;
                self.next_id += 1;
                // Clamped, so a request can't hold its slot (and the service) forever,
                // and the deadline stays far from the clock's limits. A streamed
                // request has none: it's open until someone ends it.
                let wait = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).min(MAX_TIMEOUT_MS);
                let deadline = (!stream).then(|| now + Duration::from_millis(wait));
                self.pending.insert(bus_id, Pending { requester: conn, client_id: id, service, deadline });
                let c = self.conns.get_mut(&conn).expect("sender exists");
                match deadline {
                    Some(deadline) => {
                        c.waiting += 1;
                        self.deadlines.insert((deadline, bus_id));
                    }
                    None => c.streams += 1,
                }
                self.by_client.insert((conn, id), bus_id);
                out.push(Action::Deliver { to: vec![service], msg: forwarded });
            }
            Message::Stream { id, data, fds } => {
                // Only from the service a streamed request went to; a frame after
                // the request ended (a cancel crossing it on the wire) is dropped.
                if let Some(p) = self.pending.get(&id)
                    && p.service == conn
                    && p.streamed()
                {
                    out.push(Action::Deliver {
                        to: vec![p.requester],
                        msg: Message::Stream { id: p.client_id, data, fds },
                    });
                }
            }
            Message::Response { id, ok, result, error, fds } => {
                // Only the service a request went to may answer it; anything else
                // (a late answer after a timeout or cancel, or a stray id) is dropped.
                if self.pending.get(&id).is_some_and(|p| p.service == conn) {
                    let p = self.finish(id);
                    out.push(Action::Deliver {
                        to: vec![p.requester],
                        msg: Message::Response { id: p.client_id, ok, result, error, fds },
                    });
                }
            }
            Message::Cancel { id } => {
                if let Some(bus_id) = self.by_client.get(&(conn, id)).copied() {
                    let p = self.finish(bus_id);
                    out.push(Action::Deliver { to: vec![p.service], msg: Message::Cancel { id: bus_id } });
                } else if self.taps.remove(&(conn, id)).is_some() {
                    self.conns.get_mut(&conn).expect("sender exists").streams -= 1;
                }
            }
            Message::Subscribe { id, ref topic } => {
                let reply = if !bus::valid_pattern(topic) {
                    Message::err(id, code::BAD_REQUEST, format!("not a topic pattern: {topic:?}"))
                } else if topic.starts_with("bus") && !self.trusted(conn) {
                    Message::err(id, code::PERMISSION_DENIED, "only system connections may tap the bus")
                } else if let Err(e) = self.policy.check(&sender, &msg) {
                    Message::failed(id, e)
                } else {
                    let subs = &mut self.conns.get_mut(&conn).expect("sender exists").subs;
                    if subs.contains(topic) {
                        Message::ok(id, Value::Null)
                    } else if subs.len() >= MAX_SUBSCRIPTIONS {
                        Message::err(
                            id,
                            code::LIMIT_EXCEEDED,
                            format!("more than {MAX_SUBSCRIPTIONS} subscriptions"),
                        )
                    } else {
                        subs.push(topic.clone());
                        Message::ok(id, Value::Null)
                    }
                };
                out.push(Action::Deliver { to: vec![conn], msg: reply });
            }
            Message::Unsubscribe { id, topic } => {
                self.conns.get_mut(&conn).expect("sender exists").subs.retain(|t| *t != topic);
                out.push(Action::Deliver { to: vec![conn], msg: Message::ok(id, Value::Null) });
            }
            Message::Publish { topic, data, fds, .. } => {
                // A publish has no id to answer with, so a bad one is only logged.
                if !bus::valid_topic(&topic) || topic.starts_with("bus.") {
                    log::warn!(
                        "bus: dropped publish to {topic:?} from {sender:?}: not a topic clients may use"
                    );
                    return;
                }
                let msg = Message::Publish { topic, data, fds, from: Some(sender.clone()) };
                if let Err(e) = self.policy.check(&sender, &msg) {
                    log::warn!("bus: dropped publish from {sender:?}: {}", e.message);
                    return;
                }
                self.policy.observe(&sender, &msg);
                self.end_revoked_taps(out);
                let Message::Publish { topic, .. } = &msg else { unreachable!() };
                let to = self.subscribers(topic);
                if !to.is_empty() {
                    out.push(Action::Deliver { to, msg });
                }
            }
        }
    }

    /// Open a `tap_app` stream, or say why not.
    fn tap_app(
        &mut self,
        conn: ConnId,
        sender: &Sender,
        id: u64,
        params: &Value,
        stream: bool,
    ) -> Result<(), BusError> {
        let refuse = |code: &str, message: String| Err(BusError { code: code.into(), message });
        if !stream {
            return refuse(code::BAD_REQUEST, "tap_app is a streamed request".into());
        }
        let Some(TapAppParams { app }) = parse::<TapAppParams>(params).filter(|p| valid_app_id(&p.app))
        else {
            return refuse(code::BAD_REQUEST, r#"tap_app needs {"app": "<reverse-DNS id>"}"#.into());
        };
        if !self.trusted(conn) && !self.policy.has(sender, INSPECT_BUS) {
            return refuse(code::PERMISSION_DENIED, format!("tapping an app needs {INSPECT_BUS}"));
        }
        if self.taps.contains_key(&(conn, id)) || self.by_client.contains_key(&(conn, id)) {
            return refuse(code::BAD_REQUEST, format!("request {id} is already pending"));
        }
        let c = self.conns.get_mut(&conn).expect("sender exists");
        if c.streams >= MAX_STREAMS {
            return refuse(code::LIMIT_EXCEEDED, format!("more than {MAX_STREAMS} streamed requests open"));
        }
        if self.taps.len() >= MAX_TAPS {
            return refuse(code::LIMIT_EXCEEDED, format!("more than {MAX_TAPS} taps open on the bus"));
        }
        c.streams += 1;
        self.taps.insert((conn, id), app);
        Ok(())
    }

    /// After a grant table: end the taps of apps that no longer hold `inspect_bus`.
    fn end_revoked_taps(&mut self, out: &mut Vec<Action>) {
        let mut ended: Vec<(ConnId, u64)> = self
            .taps
            .keys()
            .filter(|(tapper, _)| {
                !self.trusted(*tapper)
                    && self.sender(*tapper).is_some_and(|s| !self.policy.has(&s, INSPECT_BUS))
            })
            .copied()
            .collect();
        ended.sort_unstable();
        for (tapper, id) in ended {
            self.taps.remove(&(tapper, id));
            self.conns.get_mut(&tapper).expect("tappers are connected").streams -= 1;
            out.push(Action::Deliver {
                to: vec![tapper],
                msg: Message::err(id, code::PERMISSION_DENIED, format!("{INSPECT_BUS} was revoked")),
            });
        }
    }

    /// The app `conn` belongs to, if anyone taps it.
    fn tapped(&self, conn: ConnId) -> Option<&str> {
        let Trust::App { app } = &self.conns.get(&conn)?.trust else { return None };
        self.taps.values().any(|a| a == app).then_some(app.as_str())
    }

    /// Whether `conn` holds a name whose traffic taps carry no bodies of.
    fn redacted(&self, conn: ConnId) -> bool {
        self.conns.get(&conn).is_some_and(|c| c.names.iter().any(|n| REDACTED_SERVICES.contains(&n.as_str())))
    }

    /// What a tapped app's connection sent, before the router acts on it.
    fn sent_event(&self, conn: ConnId, msg: &Message) -> Option<(String, TapAppEvent)> {
        let app = self.tapped(conn)?.to_owned();
        let mut e = TapAppEvent::new(TapDir::Out, conn, msg);
        match msg {
            Message::Request { id, to, method, params, stream, .. } => {
                e.id = Some(*id);
                e.peer = to.clone();
                e.method = Some(method.clone());
                e.stream = *stream;
                e.set_body(params, REDACTED_SERVICES.contains(&to.as_str()));
            }
            Message::Cancel { id } => {
                e.id = Some(*id);
                let service = self.by_client.get(&(conn, *id)).and_then(|b| self.pending.get(b));
                e.peer = match service.and_then(|p| self.sender(p.service)) {
                    Some(s) => label(&s),
                    None => BROKER.into(),
                };
            }
            Message::Subscribe { id, topic } | Message::Unsubscribe { id, topic } => {
                e.id = Some(*id);
                e.topic = Some(topic.clone());
            }
            Message::Publish { topic, data, .. } => {
                e.topic = Some(topic.clone());
                e.set_body(data, false);
            }
            // Apps serve no requests, but say what came anyway.
            Message::Response { id, ok, result, error, .. } => {
                e.id = Some(*id);
                e.ok = Some(*ok);
                e.error = error.clone();
                e.set_body(result.as_ref().unwrap_or(&Value::Null), false);
            }
            Message::Stream { id, data, .. } => {
                e.id = Some(*id);
                e.set_body(data, false);
            }
        }
        Some((app, e))
    }

    /// What the router delivered to tapped app connection `to` because of `cause`.
    fn received_event(&self, to: ConnId, msg: &Message, cause: &Cause) -> TapAppEvent {
        let mut e = TapAppEvent::new(TapDir::In, to, msg);
        // An answer from the broker itself (a refusal, say) is caused by the app.
        e.peer = if cause.conn == Some(to) { BROKER.into() } else { cause.peer.clone() };
        match msg {
            Message::Response { id, ok, result, error, .. } => {
                e.id = Some(*id);
                e.ok = Some(*ok);
                e.error = error.clone();
                e.set_body(result.as_ref().unwrap_or(&Value::Null), cause.redact);
            }
            Message::Stream { id, data, .. } => {
                e.id = Some(*id);
                e.set_body(data, cause.redact);
            }
            Message::Publish { topic, data, from, .. } => {
                e.topic = Some(topic.clone());
                if let Some(from) = from {
                    e.peer = label(from);
                }
                e.set_body(data, cause.redact);
            }
            Message::Request { id, method, params, .. } => {
                e.id = Some(*id);
                e.method = Some(method.clone());
                e.set_body(params, cause.redact);
            }
            Message::Cancel { id } | Message::Subscribe { id, .. } | Message::Unsubscribe { id, .. } => {
                e.id = Some(*id);
            }
        }
        e
    }

    /// Send tappers a part for what a tapped app sent (`sent`) and for every
    /// delivery to a tapped app among `out[start..]`.
    fn tap_apps(
        &self,
        sent: Option<(String, TapAppEvent)>,
        cause: &Cause,
        start: usize,
        out: &mut Vec<Action>,
    ) {
        if self.taps.is_empty() {
            return;
        }
        let mut events: Vec<(String, TapAppEvent)> = sent.into_iter().collect();
        for action in &out[start..] {
            let Action::Deliver { to, msg } = action else { continue };
            for &conn in to {
                if let Some(app) = self.tapped(conn) {
                    events.push((app.to_owned(), self.received_event(conn, msg, cause)));
                }
            }
        }
        let mut taps: Vec<(&(ConnId, u64), &String)> = self.taps.iter().collect();
        taps.sort_unstable();
        for (app, event) in events {
            let data = to_value(&event);
            for &(&(tapper, id), _) in taps.iter().filter(|(_, a)| **a == app) {
                out.push(Action::Deliver {
                    to: vec![tapper],
                    msg: Message::Stream { id, data: data.clone(), fds: 0 },
                });
            }
        }
    }

    /// Check an `adopt` request: only session may hand over connections, with
    /// exactly one descriptor, as `{"trust": "system"}` or `{"app": "<app id>"}`.
    fn adopt(&self, conn: ConnId, params: &Value, fds: u32) -> Result<Trust, BusError> {
        let refuse = |code: &str, message: &str| BusError { code: code.into(), message: message.into() };
        if self.conns.get(&conn).map(|c| &c.trust) != Some(&Trust::Session) {
            return Err(refuse(code::PERMISSION_DENIED, "only session may hand over connections"));
        }
        if fds != 1 {
            return Err(refuse(code::BAD_REQUEST, "adopt takes exactly one descriptor"));
        }
        match parse::<AdoptParams>(params) {
            Some(AdoptParams::App(AdoptApp { app })) if valid_app_id(&app) => Ok(Trust::App { app }),
            Some(AdoptParams::System(AdoptSystem { trust: SystemTrust::System })) => Ok(Trust::System),
            _ => Err(refuse(
                code::BAD_REQUEST,
                r#"adopt needs {"app": "<reverse-DNS id>"} or {"trust": "system"}"#,
            )),
        }
    }

    /// The broker's own methods.
    fn broker(&mut self, conn: ConnId, sender: &Sender, id: u64, method: &str, params: &Value) -> Message {
        let named = parse::<NameParams>(params);
        let oldest = named.as_ref().and_then(|p| p.oldest);
        let name = named.map(|p| p.name);
        let name = name.as_deref();
        match method {
            method::SPEAKS => match parse::<SpeaksParams>(params) {
                Some(p) => {
                    self.conns.get_mut(&conn).expect("sender exists").speaks = Some(p.protocol);
                    Message::ok(id, Value::Null)
                }
                None => Message::err(id, code::BAD_REQUEST, "speaks needs {\"protocol\": N}"),
            },
            method::HELLO => Message::ok(id, to_value(HelloResult { conn, sender: sender.clone() })),
            method::CLAIM => {
                let Some(name) = name.filter(|n| valid_name(n)) else {
                    return Message::err(
                        id,
                        code::BAD_REQUEST,
                        "claim needs a name: lowercase letters, digits, - and .",
                    );
                };
                if !self.trusted(conn) {
                    return Message::err(id, code::PERMISSION_DENIED, "apps may not claim service names");
                }
                match self.names.get(name) {
                    Some(&owner) if owner == conn => Message::ok(id, Value::Null),
                    Some(&owner) => {
                        Message::err(id, code::NAME_TAKEN, format!("{name} is held by connection {owner}"))
                    }
                    None => {
                        let names = &mut self.conns.get_mut(&conn).expect("sender exists").names;
                        if names.len() >= MAX_NAMES {
                            return Message::err(
                                id,
                                code::LIMIT_EXCEEDED,
                                format!("more than {MAX_NAMES} names"),
                            );
                        }
                        names.push(name.to_owned());
                        self.names.insert(name.to_owned(), conn);
                        if let Some(oldest) = oldest {
                            self.oldest.insert(name.to_owned(), oldest);
                        }
                        Message::ok(id, Value::Null)
                    }
                }
            }
            method::RELEASE => {
                let Some(name) = name else {
                    return Message::err(id, code::BAD_REQUEST, "release needs a name");
                };
                if self.names.get(name) == Some(&conn) {
                    self.names.remove(name);
                    self.oldest.remove(name);
                    self.conns.get_mut(&conn).expect("sender exists").names.retain(|n| n != name);
                }
                Message::ok(id, Value::Null)
            }
            method::LIST => {
                let services = self.names.iter().map(|(n, c)| (n.clone(), *c)).collect();
                Message::ok(id, to_value(ListResult { services, connections: self.conns.len() as u64 }))
            }
            other => Message::err(id, code::BAD_REQUEST, format!("the broker has no method {other:?}")),
        }
    }

    fn trusted(&self, conn: ConnId) -> bool {
        self.conns.get(&conn).is_some_and(|c| matches!(c.trust, Trust::System | Trust::Session))
    }

    /// Connections with a subscription matching `topic`, each once.
    fn subscribers(&self, topic: &str) -> Vec<ConnId> {
        let mut to: Vec<ConnId> = self
            .conns
            .iter()
            .filter(|(_, c)| c.subs.iter().any(|p| bus::topic_matches(p, topic)))
            .map(|(&id, _)| id)
            .collect();
        to.sort_unstable(); // deterministic order for tests and traces
        to
    }

    /// Publish what `conn` sent on the tap topic, if anyone is listening.
    fn tap(&self, conn: ConnId, sender: &Sender, msg: &Message, out: &mut Vec<Action>) {
        let to = self.subscribers(TAP_TOPIC);
        if to.is_empty() {
            return;
        }
        // For a request that will be forwarded: the id the service will see.
        let bus_id = match msg {
            Message::Request { to: name, .. } if self.names.contains_key(name) => Some(self.next_id),
            _ => None,
        };
        let event = TapEvent { conn, sender: sender.clone(), msg: msg.clone(), bus_id };
        out.push(Action::Deliver {
            to,
            msg: Message::Publish {
                topic: TAP_TOPIC.into(),
                data: to_value(event),
                fds: 0,
                from: Some(Sender::Service(BROKER.into())),
            },
        });
    }

    /// Forget pending request `bus_id` everywhere.
    fn finish(&mut self, bus_id: u64) -> Pending {
        let p = self.pending.remove(&bus_id).expect("caller checked");
        self.by_client.remove(&(p.requester, p.client_id));
        // The requester is already gone when its own close ends the request.
        if let Some(c) = self.conns.get_mut(&p.requester) {
            match p.deadline {
                Some(_) => c.waiting -= 1,
                None => c.streams -= 1,
            }
        }
        if let Some(deadline) = p.deadline {
            self.deadlines.remove(&(deadline, bus_id));
        }
        p
    }

    fn expire(&mut self, now: Instant, out: &mut Vec<Action>) {
        while let Some(&(deadline, bus_id)) = self.deadlines.first()
            && deadline <= now
        {
            let p = self.finish(bus_id);
            out.push(Action::Deliver {
                to: vec![p.requester],
                msg: Message::err(p.client_id, code::TIMEOUT, "the service didn't answer in time"),
            });
            // The service may still be working on it; tell it to stop.
            out.push(Action::Deliver { to: vec![p.service], msg: Message::Cancel { id: bus_id } });
        }
    }

    fn close(&mut self, conn: ConnId, out: &mut Vec<Action>) {
        let Some(c) = self.conns.remove(&conn) else { return };
        self.taps.retain(|(tapper, _), _| *tapper != conn);
        for name in &c.names {
            self.names.remove(name);
            self.oldest.remove(name);
        }
        let mut ended: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| p.requester == conn || p.service == conn)
            .map(|(&id, _)| id)
            .collect();
        ended.sort_unstable();
        for bus_id in ended {
            let p = self.finish(bus_id);
            if p.service == conn && p.requester != conn {
                out.push(Action::Deliver {
                    to: vec![p.requester],
                    msg: Message::err(p.client_id, code::SERVICE_GONE, "the service disconnected"),
                });
            } else if p.requester == conn && p.service != conn {
                out.push(Action::Deliver { to: vec![p.service], msg: Message::Cancel { id: bus_id } });
            }
        }
    }
}

/// What made the router deliver what it did, for `tap_app` parts.
struct Cause {
    /// The connection whose message (or close) it was; none for a timeout.
    conn: Option<ConnId>,
    /// How tap parts name it.
    peer: String,
    /// It holds a name whose traffic taps show without bodies.
    redact: bool,
}

/// How tap parts name a connection.
fn label(sender: &Sender) -> String {
    match sender {
        Sender::Service(name) => name.clone(),
        Sender::App { app, .. } => app.clone(),
        Sender::Conn(n) => format!("conn:{n}"),
    }
}

trait TapAppEventExt {
    fn new(dir: TapDir, conn: ConnId, msg: &Message) -> Self;
    fn set_body(&mut self, body: &Value, redact: bool);
}

impl TapAppEventExt for TapAppEvent {
    fn new(dir: TapDir, conn: ConnId, msg: &Message) -> TapAppEvent {
        let kind = match msg {
            Message::Request { .. } => "request",
            Message::Response { .. } => "response",
            Message::Stream { .. } => "stream",
            Message::Cancel { .. } => "cancel",
            Message::Subscribe { .. } => "subscribe",
            Message::Unsubscribe { .. } => "unsubscribe",
            Message::Publish { .. } => "publish",
        };
        TapAppEvent {
            dir,
            conn,
            kind: kind.into(),
            peer: BROKER.into(),
            id: None,
            method: None,
            topic: None,
            stream: false,
            ok: None,
            error: None,
            fds: msg.fds(),
            bytes: 0,
            body: None,
            truncated: false,
            redacted: false,
        }
    }

    /// The body's size, and the start of it as JSON unless it's null or redacted.
    fn set_body(&mut self, body: &Value, redact: bool) {
        let mut capped = Capped { kept: Vec::new(), total: 0 };
        serde_json::to_writer(&mut capped, body).expect("values serialize");
        self.bytes = capped.total;
        self.redacted = redact;
        if redact || body.is_null() {
            return;
        }
        self.truncated = capped.total > capped.kept.len() as u64;
        // Cut back to the last whole character.
        let whole = match std::str::from_utf8(&capped.kept) {
            Ok(s) => s,
            Err(e) => std::str::from_utf8(&capped.kept[..e.valid_up_to()]).expect("valid up to there"),
        };
        self.body = Some(whole.to_owned());
    }
}

/// Keeps the first [`TAP_BODY_BYTES`] written to it and counts the rest.
struct Capped {
    kept: Vec<u8>,
    total: u64,
}

impl std::io::Write for Capped {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let room = TAP_BODY_BYTES.saturating_sub(self.kept.len());
        self.kept.extend_from_slice(&buf[..buf.len().min(room)]);
        self.total += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Params as `T`, or `None` if they don't have its shape.
fn parse<T: DeserializeOwned>(params: &Value) -> Option<T> {
    T::deserialize(params).ok()
}

fn to_value(v: impl Serialize) -> Value {
    serde_json::to_value(v).expect("broker types serialize")
}

use bus::{valid_app_id, valid_name};

#[cfg(test)]
#[path = "router_fuzz.rs"]
mod fuzz;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Harness {
        router: Router,
        now: Instant,
    }

    impl Harness {
        fn new() -> Harness {
            Harness { router: Router::new(Box::new(AllowAll)), now: Instant::now() }
        }

        fn open(&mut self, conn: ConnId, trust: Trust) {
            assert!(self.run(Event::Opened { conn, trust, adopted_for: None }).is_empty());
        }

        fn run(&mut self, event: Event) -> Vec<Action> {
            let mut out = Vec::new();
            self.router.handle(self.now, event, &mut out);
            out
        }

        fn send(&mut self, conn: ConnId, msg: Message) -> Vec<Action> {
            self.run(Event::Message { conn, msg })
        }

        fn request(&mut self, conn: ConnId, id: u64, to: &str, method: &str, params: Value) -> Vec<Action> {
            self.send(
                conn,
                Message::Request {
                    id,
                    to: to.into(),
                    method: method.into(),
                    params,
                    timeout_ms: None,
                    stream: false,
                    fds: 0,
                    from: None,
                },
            )
        }

        /// Claim `name` for `conn` and check it worked.
        fn claim(&mut self, conn: ConnId, name: &str) {
            let out = self.request(conn, 999, BROKER, "claim", json!({"name": name}));
            assert_eq!(out, [deliver(conn, Message::ok(999, Value::Null))]);
        }

        fn advance(&mut self, by: Duration) -> Vec<Action> {
            self.now += by;
            self.run(Event::Tick)
        }
    }

    fn deliver(to: ConnId, msg: Message) -> Action {
        Action::Deliver { to: vec![to], msg }
    }

    fn app(name: &str) -> Trust {
        Trust::App { app: name.into() }
    }

    fn error_code(action: &Action) -> &str {
        match action {
            Action::Deliver { msg: Message::Response { ok: false, error: Some(e), .. }, .. } => &e.code,
            other => panic!("not an error response: {other:?}"),
        }
    }

    /// The service sees its own id and the stamped sender; the requester gets the
    /// answer under its own id.
    #[test]
    fn requests_route_by_name_and_answers_come_back_under_the_callers_id() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, app("org.example.notes"));
        h.claim(1, "db");

        let out = h.request(2, 42, "db", "query", json!({"type": "Note"}));
        let [Action::Deliver { to, msg: Message::Request { id: bus_id, from, params, .. } }] = &out[..]
        else {
            panic!("{out:?}")
        };
        assert_eq!(to, &[1]);
        assert_eq!(from, &Some(Sender::App { app: "org.example.notes".into(), conn: 2 }));
        assert_eq!(params, &json!({"type": "Note"}));

        let out = h.send(1, Message::ok(*bus_id, json!({"docs": []})));
        assert_eq!(out, [deliver(2, Message::ok(42, json!({"docs": []})))]);
        assert!(h.router.next_deadline().is_none(), "nothing is left pending");
    }

    /// A client can't keep a request (and its slot) for longer than an hour.
    #[test]
    fn huge_timeouts_are_clamped() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, app("org.example.notes"));
        h.claim(1, "db");
        let mut huge = Message::request(7, "db", "slow", Value::Null);
        if let Message::Request { timeout_ms, .. } = &mut huge {
            *timeout_ms = Some(u64::MAX);
        }
        assert_eq!(h.send(2, huge).len(), 1, "forwarded");
        assert_eq!(h.router.next_deadline(), Some(h.now + Duration::from_millis(MAX_TIMEOUT_MS)));
        let out = h.advance(Duration::from_millis(MAX_TIMEOUT_MS));
        assert_eq!(error_code(&out[0]), code::TIMEOUT);
    }

    #[test]
    fn pending_requests_are_limited_per_connection() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, app("org.example.notes"));
        h.open(3, app("org.example.other"));
        h.claim(1, "db");
        let mut forwarded = Vec::new();
        for id in 0..MAX_PENDING_REQUESTS as u64 {
            let out = h.request(2, id, "db", "q", Value::Null);
            let [Action::Deliver { msg: Message::Request { id: bus_id, .. }, .. }] = &out[..] else {
                panic!("{out:?}")
            };
            forwarded.push(*bus_id);
        }
        let out = h.request(2, 5000, "db", "q", Value::Null);
        assert_eq!(out.len(), 1);
        assert_eq!(error_code(&out[0]), code::LIMIT_EXCEEDED);
        // The limit is per connection: another app still gets through.
        assert!(
            matches!(&h.request(3, 1, "db", "q", Value::Null)[..], [Action::Deliver { to, .. }] if to == &[1])
        );

        // Every way a request ends frees its slot: an answer, a cancel, a timeout.
        h.send(1, Message::ok(forwarded[0], Value::Null));
        assert!(
            matches!(&h.request(2, 5001, "db", "q", Value::Null)[..], [Action::Deliver { to, .. }] if to == &[1])
        );
        h.send(2, Message::Cancel { id: 1 });
        assert!(
            matches!(&h.request(2, 5002, "db", "q", Value::Null)[..], [Action::Deliver { to, .. }] if to == &[1])
        );
        h.advance(Duration::from_millis(DEFAULT_TIMEOUT_MS));
        for id in 0..MAX_PENDING_REQUESTS as u64 {
            let out = h.request(2, 10_000 + id, "db", "q", Value::Null);
            assert!(matches!(&out[..], [Action::Deliver { to, .. }] if to == &[1]), "{id}: {out:?}");
        }
    }

    #[test]
    fn subscriptions_and_names_are_limited_per_connection() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        for i in 0..MAX_SUBSCRIPTIONS {
            let out = h.send(1, Message::Subscribe { id: i as u64, topic: format!("t.{i}") });
            assert_eq!(out, [deliver(1, Message::ok(i as u64, Value::Null))]);
        }
        // Subscribing again to a held pattern is still fine; a new one isn't.
        let out = h.send(1, Message::Subscribe { id: 1, topic: "t.0".into() });
        assert_eq!(out, [deliver(1, Message::ok(1, Value::Null))]);
        let out = h.send(1, Message::Subscribe { id: 2, topic: "t.new".into() });
        assert_eq!(error_code(&out[0]), code::LIMIT_EXCEEDED);
        h.send(1, Message::Unsubscribe { id: 3, topic: "t.0".into() });
        let out = h.send(1, Message::Subscribe { id: 4, topic: "t.new".into() });
        assert_eq!(out, [deliver(1, Message::ok(4, Value::Null))]);

        for i in 0..MAX_NAMES {
            h.claim(1, &format!("svc-{i}"));
        }
        h.claim(1, "svc-0"); // already held
        let out = h.request(1, 9, BROKER, "claim", json!({"name": "one-more"}));
        assert_eq!(error_code(&out[0]), code::LIMIT_EXCEEDED);
        assert!(!h.router.names.contains_key("one-more"));
    }

    #[test]
    fn two_clients_may_use_the_same_request_id() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        h.open(3, Trust::System);
        h.claim(1, "echo");
        let id_of = |out: Vec<Action>| match &out[..] {
            [Action::Deliver { msg: Message::Request { id, .. }, .. }] => *id,
            other => panic!("{other:?}"),
        };
        let a = id_of(h.request(2, 1, "echo", "x", Value::Null));
        let b = id_of(h.request(3, 1, "echo", "x", Value::Null));
        assert_ne!(a, b);
        assert_eq!(h.send(1, Message::ok(b, json!("b"))), [deliver(3, Message::ok(1, json!("b")))]);
        assert_eq!(h.send(1, Message::ok(a, json!("a"))), [deliver(2, Message::ok(1, json!("a")))]);
    }

    #[test]
    fn a_client_supplied_from_is_replaced() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, app("evil"));
        h.claim(1, "db");
        let forged = Message::Request {
            id: 1,
            to: "db".into(),
            method: "drop".into(),
            params: Value::Null,
            timeout_ms: None,
            stream: false,
            fds: 0,
            from: Some(Sender::Service("permd".into())),
        };
        let out = h.send(2, forged);
        let [Action::Deliver { msg: Message::Request { from, .. }, .. }] = &out[..] else {
            panic!("{out:?}")
        };
        assert_eq!(from, &Some(Sender::App { app: "evil".into(), conn: 2 }));
    }

    #[test]
    fn only_the_service_asked_may_answer() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        h.open(3, Trust::System);
        h.claim(1, "db");
        let out = h.request(2, 5, "db", "query", Value::Null);
        let [Action::Deliver { msg: Message::Request { id: bus_id, .. }, .. }] = &out[..] else { panic!() };
        assert!(h.send(3, Message::ok(*bus_id, json!("forged"))).is_empty());
        assert_eq!(h.send(1, Message::ok(*bus_id, json!("real"))).len(), 1);
    }

    #[test]
    fn unknown_services_and_duplicate_ids_are_errors() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        let out = h.request(2, 1, "nobody", "x", Value::Null);
        assert_eq!(error_code(&out[0]), code::NO_SUCH_SERVICE);
        h.claim(1, "db");
        h.request(2, 1, "db", "x", Value::Null);
        let out = h.request(2, 1, "db", "x", Value::Null);
        assert_eq!(error_code(&out[0]), code::BAD_REQUEST);
    }

    #[test]
    fn requests_time_out_and_the_service_is_told_to_stop() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        h.claim(1, "slow");
        let req = |h: &mut Harness, id, timeout_ms| {
            let msg = Message::Request {
                id,
                to: "slow".into(),
                method: "x".into(),
                params: Value::Null,
                timeout_ms,
                stream: false,
                fds: 0,
                from: None,
            };
            match &h.send(2, msg)[..] {
                [Action::Deliver { msg: Message::Request { id, .. }, .. }] => *id,
                other => panic!("{other:?}"),
            }
        };
        let short = req(&mut h, 1, Some(100));
        let default = req(&mut h, 2, None);
        assert_eq!(h.router.next_deadline(), Some(h.now + Duration::from_millis(100)));

        assert!(h.advance(Duration::from_millis(99)).is_empty());
        let out = h.advance(Duration::from_millis(1));
        assert_eq!(out.len(), 2);
        assert_eq!(error_code(&out[0]), code::TIMEOUT);
        assert_eq!(out[1], deliver(1, Message::Cancel { id: short }));
        // A late answer goes nowhere.
        assert!(h.send(1, Message::ok(short, Value::Null)).is_empty());

        let out = h.advance(Duration::from_millis(DEFAULT_TIMEOUT_MS));
        assert_eq!(out[1], deliver(1, Message::Cancel { id: default }));
        assert!(h.router.next_deadline().is_none());
    }

    #[test]
    fn a_cancel_reaches_the_service_and_its_answer_is_dropped() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        h.claim(1, "db");
        let out = h.request(2, 8, "db", "query", Value::Null);
        let [Action::Deliver { msg: Message::Request { id: bus_id, .. }, .. }] = &out[..] else { panic!() };
        let bus_id = *bus_id;
        assert_eq!(h.send(2, Message::Cancel { id: 8 }), [deliver(1, Message::Cancel { id: bus_id })]);
        assert!(h.send(1, Message::ok(bus_id, Value::Null)).is_empty());
        // Cancelling something that isn't pending does nothing.
        assert!(h.send(2, Message::Cancel { id: 8 }).is_empty());
    }

    #[test]
    fn disconnects_end_pending_requests_both_ways() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        h.open(3, Trust::System);
        h.claim(1, "db");
        h.request(2, 1, "db", "x", Value::Null);
        let out = h.request(3, 1, "db", "x", Value::Null);
        let [Action::Deliver { msg: Message::Request { id: from_3, .. }, .. }] = &out[..] else { panic!() };
        let from_3 = *from_3;

        // The requester goes away: the service is told to stop.
        assert_eq!(h.run(Event::Closed { conn: 3 }), [deliver(1, Message::Cancel { id: from_3 })]);
        // The service goes away: the remaining requester gets an error, and the
        // name is free again.
        let out = h.run(Event::Closed { conn: 1 });
        assert_eq!(out.len(), 1);
        assert_eq!(error_code(&out[0]), code::SERVICE_GONE);
        assert!(h.router.next_deadline().is_none());
        h.open(4, Trust::System);
        h.claim(4, "db");
    }

    #[test]
    fn names_are_claimed_once_and_only_by_system_connections() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        h.open(3, app("org.example.app"));
        h.claim(1, "db");
        h.claim(1, "db"); // claiming your own name again is fine
        let claim =
            |h: &mut Harness, conn, name: &str| h.request(conn, 1, BROKER, "claim", json!({"name": name}));
        assert_eq!(error_code(&claim(&mut h, 2, "db")[0]), code::NAME_TAKEN);
        assert_eq!(error_code(&claim(&mut h, 3, "compositor")[0]), code::PERMISSION_DENIED);
        for bad in ["", "bus", "Db", "a b", "x*"] {
            assert_eq!(error_code(&claim(&mut h, 2, bad)[0]), code::BAD_REQUEST, "{bad:?}");
        }
        // After claiming, a connection is stamped with its first name.
        let out = h.request(1, 2, BROKER, "hello", Value::Null);
        assert_eq!(out, [deliver(1, Message::ok(2, json!({"conn": 1, "sender": {"service": "db"}})))]);

        let out = h.request(2, 3, BROKER, "release", json!({"name": "db"}));
        assert_eq!(out.len(), 1);
        let out = h.request(2, 4, BROKER, "list", Value::Null);
        assert_eq!(out, [deliver(2, Message::ok(4, json!({"services": {"db": 1}, "connections": 3})))]);
        h.request(1, 5, BROKER, "release", json!({"name": "db"}));
        h.claim(2, "db");
    }

    #[test]
    fn publishes_reach_matching_subscribers_once() {
        let mut h = Harness::new();
        for c in 1..=4 {
            h.open(c, Trust::System);
        }
        let sub = |h: &mut Harness, conn, topic: &str| {
            let out = h.send(conn, Message::Subscribe { id: 1, topic: topic.into() });
            assert_eq!(out, [deliver(conn, Message::ok(1, Value::Null))]);
        };
        sub(&mut h, 2, "db.live.7");
        sub(&mut h, 3, "db.live.*");
        sub(&mut h, 3, "db.*"); // two matching patterns, still one delivery
        sub(&mut h, 4, "ui.event");

        let out = h.send(1, Message::publish("db.live.7", json!({"added": []})));
        assert_eq!(
            out,
            [Action::Deliver {
                to: vec![2, 3],
                msg: Message::Publish {
                    topic: "db.live.7".into(),
                    data: json!({"added": []}),
                    fds: 0,
                    from: Some(Sender::Conn(1)),
                },
            }]
        );
        assert!(
            h.send(
                1,
                Message::Publish { topic: "nobody.listens".into(), data: Value::Null, fds: 0, from: None }
            )
            .is_empty()
        );

        h.send(3, Message::Unsubscribe { id: 2, topic: "db.live.*".into() });
        h.send(3, Message::Unsubscribe { id: 3, topic: "db.*".into() });
        let out =
            h.send(1, Message::Publish { topic: "db.live.7".into(), data: Value::Null, fds: 0, from: None });
        assert!(matches!(&out[..], [Action::Deliver { to, .. }] if to == &[2]));
    }

    #[test]
    fn bad_subscriptions_and_publishes_are_refused() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, app("org.example.app"));
        let out = h.send(1, Message::Subscribe { id: 1, topic: "a..b".into() });
        assert_eq!(error_code(&out[0]), code::BAD_REQUEST);
        let out = h.send(2, Message::Subscribe { id: 1, topic: TAP_TOPIC.into() });
        assert_eq!(error_code(&out[0]), code::PERMISSION_DENIED);
        // Clients can't publish on the broker's topics or to patterns.
        h.send(1, Message::Subscribe { id: 2, topic: TAP_TOPIC.into() });
        h.send(1, Message::Subscribe { id: 3, topic: "a.*".into() });
        for topic in ["bus.tap", "a.*"] {
            let out =
                h.send(2, Message::Publish { topic: topic.into(), data: Value::Null, fds: 0, from: None });
            // Only the tap's own trace of the attempt comes out.
            assert!(out.iter().all(|a| matches!(a, Action::Deliver { msg: Message::Publish { topic, .. }, .. } if topic == TAP_TOPIC)));
        }
    }

    #[test]
    fn the_tap_sees_every_message_with_its_sender() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        h.open(9, Trust::System);
        h.claim(1, "db");
        h.send(9, Message::Subscribe { id: 1, topic: TAP_TOPIC.into() });

        let out = h.request(2, 3, "db", "query", Value::Null);
        assert_eq!(out.len(), 2, "the trace, then the forwarded request");
        let Action::Deliver { to, msg: Message::Publish { topic, data, .. } } = &out[0] else {
            panic!("{out:?}")
        };
        assert_eq!((to.as_slice(), topic.as_str()), (&[9][..], TAP_TOPIC));
        assert_eq!(data["conn"], json!(2));
        assert_eq!(data["sender"], json!({"conn": 2}));
        assert_eq!(data["msg"]["method"], json!("query"));
        let Action::Deliver { msg: Message::Request { id: bus_id, .. }, .. } = &out[1] else { panic!() };
        assert_eq!(data["bus_id"], json!(bus_id));
    }

    /// Descriptor counts survive routing, so the shell knows which outgoing
    /// message the descriptors that came in belong to.
    #[test]
    fn descriptor_counts_follow_the_message() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        h.claim(1, "blobs");
        let out = h.send(2, Message::request(1, "blobs", "put", Value::Null).with_fds(2));
        let [Action::Deliver { msg: forwarded, .. }] = &out[..] else { panic!("{out:?}") };
        assert_eq!(forwarded.fds(), 2);
        let Message::Request { id: bus_id, .. } = forwarded else { panic!() };
        let out = h.send(1, Message::ok(*bus_id, Value::Null).with_fds(1));
        let [Action::Deliver { msg: answer, .. }] = &out[..] else { panic!("{out:?}") };
        assert_eq!(answer.fds(), 1);

        h.send(2, Message::Subscribe { id: 2, topic: "frames".into() });
        let out = h.send(1, Message::publish("frames", Value::Null).with_fds(1));
        let [Action::Deliver { msg: published, .. }] = &out[..] else { panic!("{out:?}") };
        assert_eq!(published.fds(), 1);
    }

    fn adopt(h: &mut Harness, conn: ConnId, params: Value, fds: u32) -> Vec<Action> {
        h.send(conn, Message::request(7, BROKER, "adopt", params).with_fds(fds))
    }

    #[test]
    fn session_hands_over_connections_with_their_trust() {
        let mut h = Harness::new();
        h.open(1, Trust::Session);
        let out = adopt(&mut h, 1, json!({"app": "org.example.notes"}), 1);
        assert_eq!(out, [Action::Adopt { requester: 1, id: 7, trust: app("org.example.notes") }]);
        let out = adopt(&mut h, 1, json!({"trust": "system"}), 1);
        assert_eq!(out, [Action::Adopt { requester: 1, id: 7, trust: Trust::System }]);

        // The shell starts the connection and reports it; session gets its number.
        let out =
            h.run(Event::Opened { conn: 5, trust: app("org.example.notes"), adopted_for: Some((1, 7)) });
        assert_eq!(out, [deliver(1, Message::ok(7, json!({"conn": 5})))]);
        let out = h.request(5, 1, BROKER, "hello", Value::Null);
        let sender = json!({"app": {"app": "org.example.notes", "conn": 5}});
        assert_eq!(out, [deliver(5, Message::ok(1, json!({"conn": 5, "sender": sender})))]);
        // Session itself is trusted like a system connection.
        h.claim(1, "session");
    }

    #[test]
    fn only_session_may_adopt_and_only_well_formed_requests() {
        let mut h = Harness::new();
        h.open(1, Trust::Session);
        h.open(2, Trust::System);
        h.open(3, app("org.example.app"));
        let refused = |out: Vec<Action>| error_code(&out[0]).to_owned();
        assert_eq!(refused(adopt(&mut h, 2, json!({"trust": "system"}), 1)), code::PERMISSION_DENIED);
        assert_eq!(refused(adopt(&mut h, 3, json!({"trust": "system"}), 1)), code::PERMISSION_DENIED);
        assert_eq!(refused(adopt(&mut h, 1, json!({"trust": "system"}), 0)), code::BAD_REQUEST);
        assert_eq!(refused(adopt(&mut h, 1, json!({"trust": "system"}), 2)), code::BAD_REQUEST);
        for bad in [
            json!({}),
            json!({"trust": "root"}),
            json!({"app": "notes"}),
            json!({"app": "a..b"}),
            json!({"app": "org.x", "trust": "system"}),
        ] {
            assert_eq!(refused(adopt(&mut h, 1, bad.clone(), 1)), code::BAD_REQUEST, "{bad}");
        }
    }

    /// A policy that refuses everything shows where the hook sits.
    #[test]
    fn the_policy_hook_sees_requests_publishes_and_subscribes() {
        struct DenyAll;
        impl Policy for DenyAll {
            fn check(&self, _: &Sender, _: &Message) -> Result<(), BusError> {
                Err(BusError { code: code::PERMISSION_DENIED.into(), message: "no".into() })
            }
        }
        let mut h = Harness::new();
        h.router = Router::new(Box::new(DenyAll));
        h.open(1, Trust::System);
        h.open(2, Trust::System);
        // The broker's own methods aren't checked, or nothing could claim a name.
        h.claim(1, "db");
        let out = h.request(2, 1, "db", "query", Value::Null);
        assert_eq!(error_code(&out[0]), code::PERMISSION_DENIED);
        let out = h.send(2, Message::Subscribe { id: 2, topic: "x".into() });
        assert_eq!(error_code(&out[0]), code::PERMISSION_DENIED);
        assert!(
            h.send(2, Message::Publish { topic: "x".into(), data: Value::Null, fds: 0, from: None })
                .is_empty()
        );
    }

    /// A streamed request: parts come back under the caller's id, it never times out,
    /// and it ends with a response, a cancel, or either side going away.
    #[test]
    fn streamed_requests_forward_parts_until_they_end() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, app("org.example.notes"));
        h.open(3, app("org.example.other"));
        h.claim(1, "db");
        let out = h.send(2, Message::stream_request(7, "db", "watch", json!({"type": "Note"})));
        let [Action::Deliver { msg: Message::Request { id: bus_id, stream: true, .. }, .. }] = &out[..]
        else {
            panic!("{out:?}")
        };
        let bus_id = *bus_id;
        assert!(h.router.next_deadline().is_none(), "no timeout");
        for n in 0..3 {
            let out = h.send(1, Message::Stream { id: bus_id, data: json!(n), fds: 0 });
            assert_eq!(out, [deliver(2, Message::Stream { id: 7, data: json!(n), fds: 0 })]);
        }
        // Only the service may send parts.
        assert!(h.send(3, Message::Stream { id: bus_id, data: json!("forged"), fds: 0 }).is_empty());
        assert!(h.send(2, Message::Stream { id: bus_id, data: json!("forged"), fds: 0 }).is_empty());
        h.advance(Duration::from_millis(MAX_TIMEOUT_MS * 2));
        assert_eq!(h.send(1, Message::Stream { id: bus_id, data: json!(3), fds: 0 }).len(), 1, "still open");
        // A response ends it; later parts are dropped.
        assert_eq!(h.send(1, Message::ok(bus_id, Value::Null)), [deliver(2, Message::ok(7, Value::Null))]);
        assert!(h.send(1, Message::Stream { id: bus_id, data: json!(4), fds: 0 }).is_empty());

        // A cancel ends one, and so does the requester going away.
        let open = |h: &mut Harness, id| match &h
            .send(2, Message::stream_request(id, "db", "watch", Value::Null))[..]
        {
            [Action::Deliver { msg: Message::Request { id, .. }, .. }] => *id,
            other => panic!("{other:?}"),
        };
        let first = open(&mut h, 8);
        assert_eq!(h.send(2, Message::Cancel { id: 8 }), [deliver(1, Message::Cancel { id: first })]);
        assert!(h.send(1, Message::Stream { id: first, data: Value::Null, fds: 0 }).is_empty());
        let second = open(&mut h, 9);
        assert_eq!(h.run(Event::Closed { conn: 2 }), [deliver(1, Message::Cancel { id: second })]);
    }

    /// The `tap_app` parts `out` sends `tapper`.
    fn parts(out: &[Action], tapper: ConnId) -> Vec<Value> {
        out.iter()
            .filter_map(|a| match a {
                Action::Deliver { to, msg: Message::Stream { data, .. } } if to == &[tapper] => {
                    Some(data.clone())
                }
                _ => None,
            })
            .collect()
    }

    fn tap(h: &mut Harness, tapper: ConnId, id: u64, app: &str) -> Vec<Action> {
        h.send(tapper, Message::stream_request(id, BROKER, "tap_app", json!({"app": app})))
    }

    #[test]
    fn tap_app_follows_one_apps_messages_both_ways() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, app("org.x.notes"));
        h.open(3, app("org.x.other"));
        h.open(9, Trust::System);
        h.claim(1, "db");
        assert!(tap(&mut h, 9, 5, "org.x.notes").is_empty(), "open, nothing to say yet");

        // A request out, forwarded as usual.
        let out = h.request(2, 7, "db", "query", json!({"type": "Note"}));
        let [Action::Deliver { msg: Message::Request { id: bus_id, .. }, .. }, ..] = &out[..] else {
            panic!("{out:?}")
        };
        let bus_id = *bus_id;
        assert_eq!(
            parts(&out, 9),
            [
                json!({"dir": "out", "conn": 2, "kind": "request", "peer": "db", "id": 7, "method": "query", "bytes": 15, "body": "{\"type\":\"Note\"}"})
            ]
        );
        assert!(matches!(&out[1], Action::Deliver { to, msg: Message::Stream { id: 5, .. } } if to == &[9]));
        // Its answer in, under the app's id.
        let out = h.send(1, Message::ok(bus_id, json!({"docs": []})));
        assert_eq!(
            parts(&out, 9),
            [
                json!({"dir": "in", "conn": 2, "kind": "response", "peer": "db", "id": 7, "ok": true, "bytes": 11, "body": "{\"docs\":[]}"})
            ]
        );
        // Another app's traffic isn't shown.
        let out = h.request(3, 1, "db", "query", Value::Null);
        assert!(parts(&out, 9).is_empty());
        // The broker's own answers come from "bus"; publishes from whoever sent them.
        let out = h.send(2, Message::Subscribe { id: 8, topic: "app.org.x.notes".into() });
        let p = parts(&out, 9);
        assert_eq!(
            (p[0]["dir"].clone(), p[0]["kind"].clone(), p[0]["peer"].clone()),
            (json!("out"), json!("subscribe"), json!("bus"))
        );
        assert_eq!(
            (p[1]["dir"].clone(), p[1]["kind"].clone(), p[1]["peer"].clone()),
            (json!("in"), json!("response"), json!("bus"))
        );
        let out = h.send(1, Message::publish("app.org.x.notes", json!(1)));
        assert_eq!(
            parts(&out, 9),
            [
                json!({"dir": "in", "conn": 2, "kind": "publish", "peer": "db", "topic": "app.org.x.notes", "bytes": 1, "body": "1"})
            ]
        );
        // A timeout reaches the app from the broker.
        h.request(2, 9, "db", "slow", Value::Null);
        let out = h.advance(Duration::from_millis(DEFAULT_TIMEOUT_MS));
        let p = parts(&out, 9);
        assert_eq!(
            (p[0]["peer"].clone(), p[0]["ok"].clone(), p[0]["error"]["code"].clone()),
            (json!("bus"), json!(false), json!(code::TIMEOUT))
        );

        // A cancel ends the tap; nothing more comes.
        h.send(9, Message::Cancel { id: 5 });
        assert!(parts(&h.request(2, 10, "db", "query", Value::Null), 9).is_empty());
        // And so does the tapper going away.
        tap(&mut h, 9, 6, "org.x.notes");
        h.run(Event::Closed { conn: 9 });
        assert!(h.router.taps.is_empty());
    }

    #[test]
    fn tap_app_cuts_bodies_and_shows_no_secrets() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(3, Trust::System);
        h.open(2, app("org.x.mail"));
        h.open(9, Trust::System);
        h.claim(1, "db");
        h.claim(3, "secrets");
        tap(&mut h, 9, 1, "org.x.mail");

        let big = "é".repeat(TAP_BODY_BYTES); // two bytes each, so the cut falls mid-character
        let out = h.request(2, 1, "db", "create", json!({"text": big}));
        let p = &parts(&out, 9)[0];
        assert_eq!(p["truncated"], true);
        assert!(p["bytes"].as_u64().unwrap() > 2 * TAP_BODY_BYTES as u64);
        let body = p["body"].as_str().unwrap();
        assert!(body.len() <= TAP_BODY_BYTES && body.starts_with("{\"text\":\"é"));

        let out = h.request(2, 2, "secrets", "get", json!({"key": "password"}));
        let [Action::Deliver { msg: Message::Request { id: bus_id, .. }, .. }, ..] = &out[..] else {
            panic!("{out:?}")
        };
        let bus_id = *bus_id;
        let p = &parts(&out, 9)[0];
        assert_eq!(
            (p["method"].clone(), p["redacted"].clone(), p.get("body")),
            (json!("get"), json!(true), None)
        );
        assert_eq!(p["bytes"], json!(18));
        let out = h.send(3, Message::ok(bus_id, json!({"value": "hunter2"})));
        let p = &parts(&out, 9)[0];
        assert_eq!(
            (p["peer"].clone(), p["redacted"].clone(), p.get("body")),
            (json!("secrets"), json!(true), None)
        );
    }

    #[test]
    fn only_trusted_connections_and_inspect_bus_holders_may_tap_apps() {
        let mut h = Harness::new();
        h.router = Router::new(Box::new(crate::policy::Grants::new()));
        h.open(1, Trust::System);
        h.claim(1, "perm");
        h.open(2, app("org.x.inspector"));
        h.open(3, app("org.x.notes"));
        let refused = |out: Vec<Action>| error_code(&out[0]).to_owned();
        assert_eq!(refused(tap(&mut h, 2, 1, "org.x.notes")), code::PERMISSION_DENIED);
        assert_eq!(
            refused(h.request(1, 1, BROKER, "tap_app", json!({"app": "org.x.notes"}))),
            code::BAD_REQUEST,
            "not streamed"
        );
        assert_eq!(refused(tap(&mut h, 1, 2, "notes")), code::BAD_REQUEST, "not an app id");

        let grant = |version: i64, caps: &[&str]| {
            let grants: Vec<Value> = caps
                .iter()
                .enumerate()
                .map(|(i, c)| json!({"id": i, "app": "org.x.inspector", "capability": c, "granted": 0, "by": "t"}))
                .collect();
            Message::publish(protocol::perm::GRANTS_TOPIC, json!({"version": version, "grants": grants}))
        };
        h.send(1, grant(1, &["inspect_bus"]));
        assert!(tap(&mut h, 2, 1, "org.x.notes").is_empty());
        assert_eq!(refused(tap(&mut h, 2, 1, "org.x.notes")), code::BAD_REQUEST, "id in use");
        // It may tap itself, and its parts aren't traced again.
        assert!(tap(&mut h, 2, 2, "org.x.inspector").is_empty());
        let out = h.request(2, 3, "perm", "grants", json!({}));
        assert_eq!(parts(&out, 2).len(), 1, "{out:?}");
        assert_eq!(out.len(), 2, "the part and the forwarded request");

        // Revoked: both taps end with an error, and their slots are free.
        let out = h.send(1, grant(2, &["service:net"]));
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|a| error_code(a) == code::PERMISSION_DENIED));
        assert!(h.router.taps.is_empty());
        assert_eq!(h.router.conns[&2].streams, 0);
    }

    #[test]
    fn taps_are_limited_on_the_whole_bus() {
        let mut h = Harness::new();
        h.open(9, Trust::System);
        for id in 0..MAX_TAPS as u64 {
            assert!(tap(&mut h, 9, id, "org.x.notes").is_empty());
        }
        assert_eq!(error_code(&tap(&mut h, 9, 99, "org.x.notes")[0]), code::LIMIT_EXCEEDED);
        assert_eq!(h.router.conns[&9].streams, MAX_TAPS);
    }

    #[test]
    fn streamed_requests_have_their_own_limit_and_no_timeout() {
        let mut h = Harness::new();
        h.open(1, Trust::System);
        h.open(2, app("org.example.notes"));
        h.claim(1, "db");
        let mut timed = Message::stream_request(1, "db", "watch", Value::Null);
        if let Message::Request { timeout_ms, .. } = &mut timed {
            *timeout_ms = Some(10);
        }
        assert_eq!(error_code(&h.send(2, timed)[0]), code::BAD_REQUEST);
        for id in 0..MAX_STREAMS as u64 {
            assert_eq!(h.send(2, Message::stream_request(id, "db", "watch", Value::Null)).len(), 1);
        }
        let out = h.send(2, Message::stream_request(5000, "db", "watch", Value::Null));
        assert_eq!(error_code(&out[0]), code::LIMIT_EXCEEDED);
        // Ordinary requests still go through.
        assert!(
            matches!(&h.request(2, 6000, "db", "q", Value::Null)[..], [Action::Deliver { to, .. }] if to == &[1])
        );
    }
}
