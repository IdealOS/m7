//! session's link to the bus broker, and the connections it hands out.
//!
//! Before starting `busd`, session makes a socket pair and gives one end to the
//! broker (`MOXON_BUS_SESSION_FD`); the broker treats that connection as session.
//! For each service marked `bus=system` or `bus=app:ID`, session makes another pair,
//! gives one end to the service (`MOXON_BUS_FD`) and hands the other to the broker
//! with an `adopt` request. The service's identity on the bus then comes from how
//! its connection was made, not from anything it says or from its pid.
//!
//! A handed connection belongs to one client process: when that client exits, the
//! connection ends (its socket is shut down, not just closed), so a service that
//! runs several bus programs one after another only gets the bus in the first.
//!
//! session is synchronous, so this speaks the bus protocol directly over a
//! non-blocking socket instead of using the async client. Requests to `session`
//! (launching apps) are collected by [`Link::poll`] for the main loop to answer,
//! as are the answers to session's own requests ([`Link::call`]) and the streams
//! their requesters cancelled.

use std::collections::HashMap;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use protocol::broker::{AdoptParams, AdoptResult, NameParams, method};
use protocol::bus::{BROKER, BusError, FrameError, Message, Sender, decode_frame, encode_frame};
use protocol::perm::{self, AppGrants, GrantsResult, capability};
use protocol::unix::send_with_fds;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

/// How busd finds session's connection.
pub const SESSION_FD_ENV: &str = "MOXON_BUS_SESSION_FD";
/// How a service finds the connection session made for it.
pub const BUS_FD_ENV: &str = "MOXON_BUS_FD";

/// What a service is on the bus, from its `bus=` setting in session.conf.
#[derive(Debug, Clone, PartialEq)]
pub enum Role {
    /// No connection from session (it may still reach the socket itself).
    None,
    /// The broker itself: gets session's connection.
    Broker,
    /// A system service: may claim names.
    System,
    /// An app, identified on the bus by this id.
    App(String),
}

impl Role {
    pub fn parse(text: &str) -> Result<Role, String> {
        match text {
            "broker" => Ok(Role::Broker),
            "system" => Ok(Role::System),
            other => match other.strip_prefix("app:") {
                Some(id) if !id.is_empty() => Ok(Role::App(id.to_owned())),
                _ => Err(format!("bus= must be broker, system or app:ID, not {other}")),
            },
        }
    }

    /// Whether session hands this service a connection made through the broker.
    pub fn adopted(&self) -> bool {
        matches!(self, Role::System | Role::App(_))
    }
}

/// A descriptor a child should inherit, and the environment variable naming it.
pub struct Inherit {
    pub env: &'static str,
    pub fd: OwnedFd,
}

impl Inherit {
    /// The variable's name before the rename (#1599), for a program from before it: on a
    /// dev image, one program can be older than session.
    pub fn old_env(&self) -> String {
        self.env.replacen("MOXON_", "IDEALOS_", 1)
    }

    pub fn raw(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

/// A request someone sent to `session`.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: u64,
    pub from: Option<Sender>,
    pub method: String,
    pub params: Value,
    /// Asked for a streamed answer.
    pub stream: bool,
}

/// The answer to a request session sent with [`Link::call`].
pub type Reply = (u64, Result<Value, BusError>);

/// session's end of its connection to the broker.
pub struct Link {
    stream: UnixStream,
    next_id: u64,
    /// Requests waiting for an answer, described for the log.
    pending: HashMap<u64, String>,
    /// The broker's end of each connection handed over and not yet adopted, by
    /// request id. Kept open until busd answers: macOS's Unix-socket garbage
    /// collector can shut down a socket that is in flight (sent, not yet received)
    /// with no descriptor left open anywhere, and at boot the adopt requests wait
    /// in flight until busd starts reading. The service then found its new
    /// connection already closed ("disconnected from the bus").
    in_flight: HashMap<u64, OwnedFd>,
    buf: Vec<u8>,
    /// Requests to session, waiting for the main loop.
    incoming: Vec<Request>,
    /// session's own requests ([`Link::call`]) not yet answered.
    calls: HashSet<u64>,
    /// Their answers, waiting for the main loop.
    replies: Vec<Reply>,
    /// Streamed requests to session their requesters cancelled.
    cancelled: Vec<u64>,
    /// Each app's capabilities, from permd's newest grant table.
    grants: HashMap<String, AppGrants>,
    grants_version: i64,
}

impl Link {
    /// A new link and the broker's end of it, for the broker to inherit. Session
    /// claims the name `session`, so `osctl bus list` shows it.
    pub fn new() -> io::Result<(Link, Inherit)> {
        let (ours, theirs) = UnixStream::pair()?;
        ours.set_nonblocking(true)?;
        let mut link = Link {
            stream: ours,
            next_id: 1,
            pending: HashMap::new(),
            in_flight: HashMap::new(),
            buf: Vec::new(),
            incoming: Vec::new(),
            calls: HashSet::new(),
            replies: Vec::new(),
            cancelled: Vec::new(),
            grants: HashMap::new(),
            grants_version: -1,
        };
        let claim = to_value(NameParams { name: "session".into(), oldest: None });
        link.send(Message::request(0, BROKER, method::CLAIM, claim), None, "claim session")?;
        // Which apps may use the network, for their sandboxes. Subscribed before
        // permd starts, so its first table isn't missed.
        let id = link.next_id;
        link.next_id += 1;
        link.write(&Message::Subscribe { id, topic: perm::GRANTS_TOPIC.into() }, &[])?;
        link.pending.insert(id, "subscription to grants".into());
        Ok((link, Inherit { env: SESSION_FD_ENV, fd: theirs.into() }))
    }

    /// Make a connection for service `name` with `role`: hand one end to the broker
    /// and return the other for the service to inherit.
    pub fn connection_for(&mut self, name: &str, role: &Role) -> io::Result<Inherit> {
        let params = match role {
            Role::System => AdoptParams::system(),
            Role::App(id) => AdoptParams::app(id),
            Role::None | Role::Broker => {
                return Err(io::Error::other("only system services and apps get one"));
            }
        };
        let (service_end, broker_end) = UnixStream::pair()?;
        let msg = Message::request(0, BROKER, method::ADOPT, to_value(params)).with_fds(1);
        let id = self.send(msg, Some(broker_end.as_fd()), &format!("connection for {name}"))?;
        self.in_flight.insert(id, broker_end.into());
        Ok(Inherit { env: BUS_FD_ENV, fd: service_end.into() })
    }

    /// Whether app `app` holds the `network` grant.
    pub fn has_network(&self, app: &str) -> bool {
        self.has(app, capability::NETWORK)
    }

    /// Whether app `app` holds capability `capability`.
    pub fn has(&self, app: &str, capability: &str) -> bool {
        self.grants.get(app).is_some_and(|g| g.has(capability))
    }

    /// Requests to session that arrived since the last call.
    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.incoming)
    }

    /// Answers to [`Link::call`]s that arrived since the last call.
    pub fn take_replies(&mut self) -> Vec<Reply> {
        std::mem::take(&mut self.replies)
    }

    /// Streamed requests cancelled since the last call.
    pub fn take_cancelled(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.cancelled)
    }

    /// Send `method` to service `to`, returning the request's id; its answer
    /// comes from [`Link::take_replies`].
    pub fn call(&mut self, to: &str, method: &str, params: Value) -> io::Result<u64> {
        let id = self.send(Message::request(0, to, method, params), None, &format!("{method} to {to}"))?;
        self.pending.remove(&id);
        self.calls.insert(id);
        Ok(id)
    }

    /// Send `data` as a part of the answer to streamed request `id`.
    pub fn part(&mut self, id: u64, data: Value) -> io::Result<()> {
        self.write(&Message::Stream { id, data, fds: 0 }, &[])
    }

    /// Answer request `id` from [`Link::take_requests`].
    pub fn respond(&mut self, id: u64, result: Result<Value, BusError>) -> io::Result<()> {
        let msg = match result {
            Ok(v) => Message::ok(id, v),
            Err(e) => Message::failed(id, e),
        };
        self.write(&msg, &[])
    }

    /// Send request `msg` with a fresh id, which it returns.
    fn send(&mut self, mut msg: Message, fd: Option<std::os::fd::BorrowedFd>, what: &str) -> io::Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        if let Message::Request { id: slot, .. } = &mut msg {
            *slot = id;
        }
        let fds: Vec<_> = fd.into_iter().collect();
        self.write(&msg, &fds)?;
        self.pending.insert(id, what.to_owned());
        Ok(id)
    }

    fn write(&mut self, msg: &Message, fds: &[std::os::fd::BorrowedFd]) -> io::Result<()> {
        let frame = encode_frame(msg).map_err(io::Error::other)?;
        let mut sent = 0;
        // The broker reads these as soon as it starts; the socket buffer holds
        // them until then. Waiting is only for a broker that has stopped reading.
        let deadline = Instant::now() + Duration::from_secs(1);
        while sent < frame.len() {
            let attach = if sent == 0 { fds } else { &[] };
            match send_with_fds(self.stream.as_fd(), &frame[sent..], attach) {
                Ok(n) => sent += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Read the broker's answers and log the failures. Returns false once the
    /// broker has closed the connection.
    pub fn poll(&mut self) -> bool {
        let mut chunk = [0u8; 4096];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => return false,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    say!("reading from busd: {e}");
                    return false;
                }
            }
        }
        loop {
            match decode_frame(&self.buf) {
                Ok((msg, used)) => {
                    self.buf.drain(..used);
                    self.answer(msg);
                }
                Err(FrameError::Incomplete) => return true,
                Err(e) => {
                    say!("bad frame from busd: {e:?}");
                    return false;
                }
            }
        }
    }

    fn answer(&mut self, msg: Message) {
        if let Message::Request { id, from, method, params, stream, .. } = msg {
            self.incoming.push(Request { id, from, method, params, stream });
            return;
        }
        if let Message::Cancel { id } = msg {
            self.cancelled.push(id);
            return;
        }
        if let Message::Publish { topic, data, from, .. } = msg {
            if topic == perm::GRANTS_TOPIC && from == Some(Sender::Service(perm::SERVICE.into())) {
                self.take_grants(data);
            }
            return;
        }
        let Message::Response { id, ok, error, result, .. } = msg else { return };
        if self.calls.remove(&id) {
            let answer = match (ok, result, error) {
                (true, result, _) => Ok(result.unwrap_or(Value::Null)),
                (false, _, Some(e)) => Err(e),
                (false, _, None) => {
                    Err(BusError { code: "failed".into(), message: "no reason given".into() })
                }
            };
            self.replies.push((id, answer));
            return;
        }
        // busd has the descriptor now (or refused it): ours can close.
        self.in_flight.remove(&id);
        let what = self.pending.remove(&id).unwrap_or_else(|| format!("request {id}"));
        if ok {
            if let Some(AdoptResult { conn }) = result.and_then(|r| AdoptResult::deserialize(&r).ok()) {
                say!("busd took the {what} as connection {conn}");
            }
        } else if let Some(e) = error {
            say!("busd refused the {what}: {}: {}", e.code, e.message);
        }
    }
}

impl Link {
    fn take_grants(&mut self, data: Value) {
        match GrantsResult::deserialize(&data) {
            Ok(t) if t.version >= self.grants_version => {
                self.grants_version = t.version;
                self.grants = perm::by_app(&t.grants);
            }
            Ok(_) => {}
            Err(e) => say!("ignored a grant table: {e}"),
        }
    }
}

fn to_value(v: impl serde::Serialize) -> Value {
    serde_json::to_value(v).expect("broker params serialize")
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::unix::recv_with_fds;
    use serde_json::json;

    #[test]
    fn roles_parse() {
        assert_eq!(Role::parse("broker").unwrap(), Role::Broker);
        assert_eq!(Role::parse("system").unwrap(), Role::System);
        assert_eq!(Role::parse("app:org.example.notes").unwrap(), Role::App("org.example.notes".into()));
        for bad in ["", "app:", "root", "app"] {
            assert!(Role::parse(bad).is_err(), "{bad:?}");
        }
    }

    /// What a broker would read from session: a claim, then an adopt request whose
    /// descriptor is a working socket to the service's end.
    #[test]
    fn hands_the_broker_one_end_of_each_connection() {
        let (mut link, broker) = Link::new().unwrap();
        let broker = UnixStream::from(broker.fd);
        let service = link.connection_for("notes", &Role::App("org.example.notes".into())).unwrap();
        assert_eq!(service.env, BUS_FD_ENV);

        let mut buf = vec![0u8; 4096];
        let mut fds = Vec::new();
        let mut bytes = Vec::new();
        let mut messages = Vec::new();
        while messages.len() < 3 {
            let n = recv_with_fds(broker.as_fd(), &mut buf, &mut fds).unwrap();
            assert!(n > 0, "session's end closed");
            bytes.extend_from_slice(&buf[..n]);
            while let Ok((msg, used)) = decode_frame(&bytes) {
                bytes.drain(..used);
                messages.push(msg);
            }
        }
        assert!(matches!(&messages[0], Message::Request { method, .. } if method == "claim"));
        assert!(matches!(&messages[1], Message::Subscribe { topic, .. } if topic == "perm.grants"));
        let Message::Request { method, params, .. } = &messages[2] else { panic!() };
        assert_eq!((method.as_str(), params), ("adopt", &json!({"app": "org.example.notes"})));
        assert_eq!(messages[2].fds(), 1);
        assert_eq!(fds.len(), 1);

        // The descriptor the broker got talks to the service's end.
        let mut to_service = UnixStream::from(fds.pop().unwrap());
        let mut service = UnixStream::from(service.fd);
        std::io::Write::write_all(&mut to_service, b"hi").unwrap();
        let mut got = [0u8; 2];
        service.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hi");

        // Answers are read and logged; the link stays up until the broker closes.
        let mut broker = broker;
        std::io::Write::write_all(&mut broker, &encode_frame(&Message::ok(3, json!({"conn": 3}))).unwrap())
            .unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(link.poll());
        assert!(!link.pending.contains_key(&3));

        // permd's grant table says who may use the network; only permd's counts.
        let table = json!({"version": 2, "grants": [{"id": 1, "app": "org.example.web", "capability": "network", "granted": 0, "by": "t"}]});
        let publish = |from: &str| {
            let mut m = Message::publish("perm.grants", table.clone());
            if let Message::Publish { from: f, .. } = &mut m {
                *f = Some(Sender::Service(from.into()));
            }
            encode_frame(&m).unwrap()
        };
        std::io::Write::write_all(&mut broker, &publish("db")).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(link.poll());
        assert!(!link.has_network("org.example.web"), "not from perm");
        std::io::Write::write_all(&mut broker, &publish("perm")).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(link.poll());
        assert!(link.has_network("org.example.web"));
        assert!(!link.has_network("org.example.notes"));
        drop(broker);
        // Another test starting a program can hold a copy of the broker's end for
        // a moment, between fork and exec, so the link may not close at once.
        let deadline = Instant::now() + Duration::from_secs(5);
        while link.poll() {
            assert!(Instant::now() < deadline, "the link is still up after the broker closed");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// At boot the adopt requests wait in session's socket until busd starts
    /// reading. session keeps each broker end open until busd answers, so macOS
    /// can't collect a socket in flight that nothing holds open.
    #[test]
    fn keeps_the_broker_end_open_until_busd_answers() {
        let (mut link, broker) = Link::new().unwrap();
        let mut broker = UnixStream::from(broker.fd);
        let _db = link.connection_for("db", &Role::System).unwrap();
        let _notes = link.connection_for("notes", &Role::App("org.example.notes".into())).unwrap();
        // claim is 1 and the grants subscription 2, so the adopts are 3 and 4.
        assert_eq!(link.in_flight.keys().copied().collect::<HashSet<_>>(), HashSet::from([3, 4]));

        std::io::Write::write_all(&mut broker, &encode_frame(&Message::ok(3, json!({"conn": 2}))).unwrap())
            .unwrap();
        let refused = Message::failed(4, BusError { code: "bad_request".into(), message: "no".into() });
        std::io::Write::write_all(&mut broker, &encode_frame(&refused).unwrap()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(link.poll());
        assert!(link.in_flight.is_empty(), "answered or refused, busd has it: ours closed");
    }
}
