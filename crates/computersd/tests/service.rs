//! computersd on a real broker with stand-ins for secrets, backup and the compositor,
//! and another computer connecting to it as the Companion app does.

use std::cell::RefCell;
use std::net::SocketAddr;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use bus_client::{CallError, Client, Incoming, Stream};
use computer_link::client::{Listener, Speaker, connect};
use computer_link::{Identity, Peer, Reply, Request, messages};
use computersd::Config;
use protocol::bus::Sender;
use protocol::computers::{ComputersStatus, SERVICE};
use protocol::scene::{ControlEvent, ControlInputParams};
use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::sync::mpsc;

const VAULT: [u8; 32] = [9; 32];

fn in_time<T>(what: &str, r: Result<T, tokio::time::error::Elapsed>) -> T {
    r.unwrap_or_else(|_| panic!("{what} in time"))
}

macro_rules! soon {
    ($e:expr) => {
        in_time(stringify!($e), tokio::time::timeout(Duration::from_secs(10), $e).await)
    };
}

async fn bus(socket: &Path, name: &str) -> Client {
    let bus = Client::connect(socket).await.unwrap();
    bus.claim(name).await.unwrap();
    bus
}

/// Keeps one secret. Backup, too, which has a vault once `vault` says so.
async fn stand_in(socket: &Path, vault: Rc<RefCell<bool>>) {
    let secrets = bus(socket, "secrets").await;
    tokio::task::spawn_local(async move {
        let mut kept: Option<Value> = None;
        let mut requests = secrets.take_requests().unwrap();
        while let Some(Incoming::Request { id, method, params, .. }) = requests.next().await {
            let answer = match (method.as_str(), &kept) {
                ("put", _) => {
                    kept = Some(params["value"].clone());
                    Ok(Value::Null)
                }
                (_, Some(v)) => Ok(json!({"value": v})),
                _ => Err(bus_client::service::error("not_found", "none")),
            };
            secrets.respond(id, answer).await.unwrap();
        }
    });
    let backup = bus(socket, "backup").await;
    tokio::task::spawn_local(async move {
        let mut requests = backup.take_requests().unwrap();
        while let Some(Incoming::Request { id, from, method, .. }) = requests.next().await {
            assert_eq!((method.as_str(), from), ("computers_key", Some(Sender::Service(SERVICE.into()))));
            let answer = match *vault.borrow() {
                true => Ok(json!({"key": "09".repeat(32)})),
                false => Err(bus_client::service::error("not_set_up", "no")),
            };
            backup.respond(id, answer).await.unwrap();
        }
    });
}

/// What the stand-in compositor saw. The user's press allows what they're asked, or else
/// ends control from the top bar.
#[derive(Debug, PartialEq)]
enum Seen {
    /// The user is asked about the computer of this name.
    Asked(String),
    /// That was taken back.
    Unasked,
    Start,
    Input(Vec<ControlEvent>),
    Gone,
}

/// How long the stand-in compositor takes over input, as one drawing a frame does.
const BUSY: Duration = Duration::from_millis(100);

async fn compositor(socket: &Path) -> (mpsc::UnboundedReceiver<Seen>, mpsc::UnboundedSender<()>) {
    let desk = bus(socket, "compositor").await;
    let (saw, seen) = mpsc::unbounded_channel();
    let (press, mut pressed) = mpsc::unbounded_channel();
    tokio::task::spawn_local(async move {
        let mut requests = desk.take_requests().unwrap();
        let (mut control, mut asked) = (None, None);
        let state = |control: u64, x: f32| json!({"control": control, "x": x, "y": 5, "w": 1280, "h": 720, "prompt": false});
        loop {
            tokio::select! {
                Some(()) = pressed.recv() => {
                    let (id, answer) = match asked.take() {
                        Some(id) => (id, json!({"allow": true})),
                        None => (control.take().unwrap(), Value::Null),
                    };
                    desk.respond(id, Ok(answer)).await.unwrap();
                }
                r = requests.next() => match r {
                    Some(Incoming::Request { id, method, stream: true, .. }) => {
                        assert_eq!(method, "control_start");
                        control = Some(id);
                        saw.send(Seen::Start).unwrap();
                        desk.stream(id, state(id, 1.0)).await.unwrap();
                    }
                    Some(Incoming::Request { id, method, params, .. }) if method == "ask_computer" => {
                        assert_eq!(params["permission"], "control");
                        asked = Some(id);
                        saw.send(Seen::Asked(params["name"].as_str().unwrap().into())).unwrap();
                    }
                    Some(Incoming::Request { id, params, .. }) => {
                        let p: ControlInputParams = serde_json::from_value(params).unwrap();
                        assert_eq!(Some(p.control), control);
                        saw.send(Seen::Input(p.events)).unwrap();
                        tokio::time::sleep(BUSY).await;
                        desk.respond(id, Ok(state(p.control, 2.0))).await.unwrap();
                    }
                    Some(Incoming::Cancel { id }) => {
                        if control == Some(id) {
                            control = None;
                            saw.send(Seen::Gone).unwrap();
                        } else if asked == Some(id) {
                            asked = None;
                            saw.send(Seen::Unasked).unwrap();
                        }
                    }
                    None => return,
                }
            }
        }
    });
    (seen, press)
}

struct Mac {
    speaker: Speaker,
    said: mpsc::UnboundedReceiver<Reply>,
    device: Peer,
}

impl Mac {
    /// Connect with `shared`, and keep pinging unless it's `quiet`.
    async fn connect(at: SocketAddr, key: &str, shared: [u8; 32], quiet: bool) -> std::io::Result<Mac> {
        let me = Identity::from_hex(key).unwrap();
        let (speaker, listener, device) =
            tokio::task::spawn_blocking(move || connect(at, &me, &shared, "Mac")).await.unwrap()?;
        let (tell, said) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let mut listener: Listener = listener;
            while let Ok(r) = listener.hear() {
                if r != Reply::Pong && tell.send(r).is_err() {
                    return;
                }
            }
        });
        if !quiet {
            let s = speaker.clone();
            std::thread::spawn(move || {
                while s.send(&Request::Ping).is_ok() {
                    std::thread::sleep(Duration::from_millis(500));
                }
            });
        }
        Ok(Mac { speaker, said, device })
    }
}

async fn part(watch: &mut Stream) -> ComputersStatus {
    serde_json::from_value(soon!(watch.next()).unwrap().unwrap()).unwrap()
}

/// The next status for which `is`.
async fn until(watch: &mut Stream, is: impl Fn(&ComputersStatus) -> bool) -> ComputersStatus {
    loop {
        let s = part(watch).await;
        if is(&s) {
            return s;
        }
    }
}

fn code<T: std::fmt::Debug>(r: Result<T, CallError>) -> String {
    match r {
        Err(CallError::Bus(e)) => e.code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_computer_of_the_vault_controls_this_one_once_allowed() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&rt, async {
        let dir = std::env::temp_dir().join(format!("computersd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        let vault = Rc::new(RefCell::new(false));
        stand_in(&socket, vault.clone()).await;
        let (mut seen, press) = compositor(&socket).await;
        // A port that's free now.
        let listen = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let config = Config { state_dir: dir.clone(), listen, name: "Kitchen".into(), offer: false };
        tokio::task::spawn_local(computersd::serve(bus(&socket, SERVICE).await, config));

        let c = Client::connect(&socket).await.unwrap();
        // Off at first, and it can't be turned on without a vault.
        assert_eq!(code(c.request(SERVICE, "set", json!({"on": true})).await), "not_set_up");
        let mut watch = c.request_stream(SERVICE, "watch", Value::Null).await.unwrap();
        assert_eq!(part(&mut watch).await, ComputersStatus::default());
        let mac = Identity::generate();
        let kept = mac.to_hex();
        assert!(Mac::connect(listen, &kept, VAULT, false).await.is_err(), "nothing listens");
        *vault.borrow_mut() = true;
        c.request(SERVICE, "set", json!({"on": true})).await.unwrap();
        until(&mut watch, |s| s.on).await;
        while tokio::net::TcpStream::connect(listen).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // Another vault's computer is refused, and isn't even listed.
        let e = Mac::connect(listen, &kept, [1; 32], false).await.err().unwrap();
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
        let s: ComputersStatus =
            serde_json::from_value(c.request(SERVICE, "status", Value::Null).await.unwrap()).unwrap();
        assert!(s.on && s.problem.is_none() && s.computers.is_empty(), "{s:?}");

        // One of this vault's waits to be allowed. Its input goes nowhere.
        let mut m = Mac::connect(listen, &kept, VAULT, false).await.unwrap();
        assert_eq!(m.device.name, "Kitchen");
        let moved = vec![ControlEvent::Motion { dx: 3.0, dy: 0.0 }];
        m.speaker.send(&Request::Start).unwrap();
        m.speaker.send(&Request::Input { events: moved.clone() }).unwrap();
        assert_eq!(soon!(m.said.recv()), Some(Reply::Waiting));
        let s = until(&mut watch, |s| !s.computers.is_empty()).await;
        assert_eq!((s.computers[0].name.as_str(), s.computers[0].control), ("Mac", Some(false)));
        assert_eq!(s.computers[0].key, mac.key());
        // The user is asked about it.
        assert_eq!(soon!(seen.recv()), Some(Seen::Asked("Mac".into())));
        assert!(seen.try_recv().is_err());

        // Allowed in Settings, it has control, and the question goes.
        assert_eq!(code(c.request(SERVICE, "allow", json!({"key": "00"})).await), "not_found");
        c.request(SERVICE, "allow", json!({"key": mac.key()})).await.unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::Started { state }) if state.w == 1280.0));
        let both = [soon!(seen.recv()).unwrap(), soon!(seen.recv()).unwrap()];
        assert!(both.contains(&Seen::Start) && both.contains(&Seen::Unasked), "{both:?}");
        until(&mut watch, |s| s.computers[0].controlling).await;
        m.speaker.send(&Request::Input { events: moved.clone() }).unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::State { state }) if state.x == 2.0));
        assert_eq!(soon!(seen.recv()), Some(Seen::Input(moved.clone())));

        // What comes while the compositor is busy goes to it together, in order, and each
        // is answered.
        let nth = |n: usize| ControlEvent::Motion { dx: n as f32, dy: 0.0 };
        for n in 0..20 {
            m.speaker.send(&Request::Input { events: vec![nth(n)] }).unwrap();
        }
        let (mut got, mut passes) = (Vec::new(), 0);
        while got.len() < 20 {
            let Some(Seen::Input(events)) = soon!(seen.recv()) else { panic!("only input was sent") };
            got.extend(events);
            passes += 1;
        }
        assert_eq!(got, (0..20).map(nth).collect::<Vec<_>>());
        assert!(passes <= 4, "{passes} passes");
        for _ in 0..20 {
            assert!(matches!(soon!(m.said.recv()), Some(Reply::State { .. })));
        }

        // The user here ends it, and the computer can ask again.
        press.send(()).unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::Ended { .. })));
        until(&mut watch, |s| !s.computers[0].controlling).await;
        m.speaker.send(&Request::Start).unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::Started { .. })));
        assert_eq!(soon!(seen.recv()), Some(Seen::Start));
        // It gives control back, and takes it again on the same connection.
        m.speaker.send(&Request::Stop).unwrap();
        assert_eq!(soon!(seen.recv()), Some(Seen::Gone));
        m.speaker.send(&Request::Start).unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::Started { .. })));
        assert_eq!(soon!(seen.recv()), Some(Seen::Start));
        // It hangs up.
        m.speaker.close();
        assert_eq!(soon!(seen.recv()), Some(Seen::Gone));

        // It goes without a word, as when a laptop is shut.
        let m = Mac::connect(listen, &kept, VAULT, true).await.unwrap();
        m.speaker.send(&Request::Start).unwrap();
        assert_eq!(soon!(seen.recv()), Some(Seen::Start));
        assert_eq!(soon!(seen.recv()), Some(Seen::Gone));

        // Removed while in control, it's cut off, and must be allowed again.
        let mut m = Mac::connect(listen, &kept, VAULT, false).await.unwrap();
        m.speaker.send(&Request::Start).unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::Started { .. })));
        c.request(SERVICE, "remove", json!({"key": mac.key()})).await.unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::Ended { .. })));
        assert_eq!(soon!(m.said.recv()), None);
        assert_eq!((soon!(seen.recv()), soon!(seen.recv())), (Some(Seen::Start), Some(Seen::Gone)));
        let mut m = Mac::connect(listen, &kept, VAULT, false).await.unwrap();
        m.speaker.send(&Request::Start).unwrap();
        assert_eq!(soon!(m.said.recv()), Some(Reply::Waiting));

        // The user isn't asked again about one they removed, but about another, and allows
        // it right there.
        let other = Identity::generate().to_hex();
        let mut o = Mac::connect(listen, &other, VAULT, false).await.unwrap();
        o.speaker.send(&Request::Start).unwrap();
        assert_eq!(soon!(o.said.recv()), Some(Reply::Waiting));
        assert_eq!(soon!(seen.recv()), Some(Seen::Asked("Mac".into())));
        press.send(()).unwrap();
        assert!(matches!(soon!(o.said.recv()), Some(Reply::Started { .. })));
        assert_eq!(soon!(seen.recv()), Some(Seen::Start));
        o.speaker.close();

        // Turned off, nothing listens.
        c.request(SERVICE, "set", json!({"on": false})).await.unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::Ended { .. })));
        while tokio::net::TcpStream::connect(listen).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        std::fs::remove_dir_all(&dir).unwrap();
    });
}

/// The next thing chatd-imessage or the computers say that matters here.
async fn hear(listener: &std::sync::Arc<std::sync::Mutex<Listener>>) -> std::io::Result<messages::Reply> {
    let l = listener.clone();
    let next = tokio::task::spawn_blocking(move || {
        let mut l = l.lock().unwrap();
        loop {
            match l.hear_messages() {
                Ok(messages::Reply::Pong) => {}
                other => return other,
            }
        }
    });
    soon!(next).unwrap()
}

#[test]
fn a_mac_shows_its_messages_once_allowed() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&rt, async {
        let dir = std::env::temp_dir().join(format!("computersd-messages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        stand_in(&socket, Rc::new(RefCell::new(true))).await;
        let db = dir.join("idealos.db");
        let store = db::Store::open(&db).unwrap();
        tokio::spawn(dbd::serve(bus(&socket, "db").await, store, dbd::Config::beside(&db)));
        tokio::task::spawn_local(chatd_imessage::serve(bus(&socket, "chat-imessage").await));
        let listen = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let config = Config { state_dir: dir.clone(), listen, name: "Kitchen".into(), offer: false };
        tokio::task::spawn_local(computersd::serve(bus(&socket, SERVICE).await, config));
        let c = Client::connect(&socket).await.unwrap();
        let count = async |t: &str| {
            let v = c.request("db", "query", json!({"type": t})).await.unwrap();
            v["docs"].as_array().unwrap().len()
        };

        let mut watch = c.request_stream(SERVICE, "watch", Value::Null).await.unwrap();
        c.request(SERVICE, "set", json!({"messages": true})).await.unwrap();
        until(&mut watch, |s| s.messages && !s.on).await;
        while tokio::net::TcpStream::connect(listen).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let mac = Identity::generate();
        let hex = mac.to_hex();
        let meet = async |version: u32, sends: bool| {
            let me = Identity::from_hex(&hex).unwrap();
            let (speaker, listener, _) =
                tokio::task::spawn_blocking(move || connect(listen, &me, &VAULT, "Mac"))
                    .await
                    .unwrap()
                    .unwrap();
            speaker.send(&Request::Messages { version, sends }).unwrap();
            let s = speaker.clone();
            std::thread::spawn(move || {
                while s.send(&messages::Request::Ping).is_ok() {
                    std::thread::sleep(Duration::from_millis(500));
                }
            });
            (speaker, std::sync::Arc::new(std::sync::Mutex::new(listener)))
        };

        // One from later is told what's known here.
        let (_, l) = meet(messages::VERSION + 1, false).await;
        assert_eq!(hear(&l).await.unwrap(), messages::Reply::Unsupported { version: messages::VERSION });

        let (mac_says, l) = meet(messages::VERSION, false).await;
        assert_eq!(hear(&l).await.unwrap(), messages::Reply::Waiting);
        let s = until(&mut watch, |s| !s.computers.is_empty() && s.computers[0].sharing).await;
        assert_eq!((s.computers[0].control, s.computers[0].messages), (None, Some(false)));
        // It asked for nothing else, so nothing else can be allowed.
        assert_eq!(code(c.request(SERVICE, "allow", json!({"key": mac.key()})).await), "not_found");
        let params = json!({"key": mac.key(), "permission": "messages"});
        c.request(SERVICE, "allow", params.clone()).await.unwrap();
        let messages::Reply::Ready { store, .. } = hear(&l).await.unwrap() else { panic!("it's allowed") };

        let batch = |number, text: &str| messages::Request::Batch {
            number,
            shared: Some(vec!["c".into()]),
            changes: vec![
                messages::Change::Conversation(messages::Conversation {
                    id: "c".into(),
                    ..Default::default()
                }),
                messages::Change::Message(messages::Message {
                    id: "m".into(),
                    conversation: "c".into(),
                    sent: s.computers[0].seen,
                    text: text.into(),
                    ..Default::default()
                }),
            ],
        };
        mac_says.send(&batch(7, "Hello")).unwrap();
        assert_eq!(hear(&l).await.unwrap(), messages::Reply::Stored { number: 7 });
        assert_eq!(count("Message").await, 1, "it's there once that's said");

        // It may not control this computer, by that connection or another.
        let mut m = Mac::connect(listen, &hex, VAULT, false).await.unwrap();
        m.speaker.send(&Request::Start).unwrap();
        assert!(matches!(soon!(m.said.recv()), Some(Reply::Ended { .. })));

        // Another connection goes to the same store.
        mac_says.close();
        until(&mut watch, |s| !s.computers[0].sharing).await;
        let (mac_says, l) = meet(messages::VERSION, false).await;
        assert_eq!(hear(&l).await.unwrap(), messages::Reply::Ready { store: store.clone(), photos: true });
        mac_says.send(&batch(1, "Hello again")).unwrap();
        assert_eq!(hear(&l).await.unwrap(), messages::Reply::Stored { number: 1 });
        assert_eq!(count("Message").await, 1);

        // It may send for this device, once its user says so. It isn't asked to before.
        let of = c.request("db", "query", json!({"type": "Conversation"})).await.unwrap()["docs"][0].clone();
        assert_eq!(of["data"]["readOnly"], true);
        mac_says.close();
        let (mac_says, l) = meet(messages::VERSION, true).await;
        assert_eq!(hear(&l).await.unwrap(), messages::Reply::Ready { store: store.clone(), photos: true });
        let data = json!({"conversation": {"$link": of["id"]}, "outbox": true, "text": "Hi", "sent": s.computers[0].seen, "txnId": "t"});
        c.request("db", "create", json!({"type": "Message", "data": data})).await.unwrap();
        let messages::Reply::Send { id, conversation, text } = hear(&l).await.unwrap() else { panic!() };
        assert_eq!((conversation.as_str(), text.as_str()), ("c", "Hi"));
        // What came of it can come right after a batch.
        mac_says.send(&batch(2, "Hello again")).unwrap();
        let outcome = messages::Outcome::Sent { message: "mine".into() };
        mac_says.send(&messages::Request::Sent { id, outcome }).unwrap();
        assert_eq!(hear(&l).await.unwrap(), messages::Reply::Stored { number: 2 });
        let q = json!({"type": "Message", "where": {"remoteId": "mine"}});
        while c.request("db", "query", q.clone()).await.unwrap()["docs"].as_array().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Taken back, it's cut off, and what it sent is gone.
        c.request(SERVICE, "remove", params.clone()).await.unwrap();
        assert!(matches!(hear(&l).await.unwrap(), messages::Reply::Ended { .. }));
        while count("ChatAccount").await + count("Conversation").await + count("Message").await > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Turned off, it goes too, and the Mac may come back later without being asked for.
        let (_, l) = meet(messages::VERSION, false).await;
        assert_eq!(hear(&l).await.unwrap(), messages::Reply::Waiting);
        c.request(SERVICE, "allow", params).await.unwrap();
        assert!(matches!(hear(&l).await.unwrap(), messages::Reply::Ready { store: s, .. } if s != store));
        assert_eq!(count("ChatAccount").await, 1);
        c.request(SERVICE, "set", json!({"messages": false})).await.unwrap();
        assert!(matches!(hear(&l).await.unwrap(), messages::Reply::Ended { .. }));
        while count("ChatAccount").await > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        std::fs::remove_dir_all(&dir).unwrap();
    });
}
