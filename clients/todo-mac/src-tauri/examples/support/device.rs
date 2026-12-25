//! A pretend device whose mouse and keyboard can be lent to: the real `computersd`, on a
//! bus of its own, with stand-ins for the services it asks. The stand-in desktop moves a
//! pointer about a made-up screen and tells what it's given.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

use bus_client::{Client, Incoming, service::error};
use computersd::Config;
use protocol::computers::{ComputersStatus, SERVICE};
use protocol::scene::{ControlEvent, ControlInputParams, ControlState};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// The made-up screen, in logical pixels.
pub const SCREEN: (f32, f32) = (1280.0, 720.0);

/// What its user does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "not every user of this does them all")]
pub enum Does {
    /// Turns sharing on, or off, in Settings.
    TurnOn(bool),
    /// Allows every computer that has asked.
    Allow,
    /// Removes them all.
    Remove,
    /// Presses "Controlled" in the top bar.
    TakeBack,
}

/// What happens on it.
#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    /// These computers have asked, and whether each is allowed.
    Computers(Vec<(String, bool)>),
    Started,
    Given(ControlEvent, (f32, f32)),
    /// Whoever had control hasn't any more.
    Ended,
}

pub struct Device {
    does: mpsc::UnboundedSender<Does>,
}

impl Device {
    /// Listens at `listen` as `name`, on a thread of its own, once it's turned on.
    /// `shared` is the vault's `computers_key`; its files go in `dir`. With `offer`, it's
    /// found on the network.
    pub fn start(
        dir: PathBuf,
        listen: SocketAddr,
        name: &str,
        shared: [u8; 32],
        offer: bool,
        tell: Sender<Seen>,
    ) -> Device {
        let (does, done) = mpsc::unbounded_channel();
        let config = Config { state_dir: dir.clone(), listen, name: name.into(), offer };
        std::fs::create_dir_all(&dir).expect("the device's folder");
        std::thread::spawn(move || {
            let runtime =
                tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
            tokio::task::LocalSet::new().block_on(&runtime, run(config, shared, done, tell));
        });
        Device { does }
    }

    pub fn does(&self, what: Does) {
        let _ = self.does.send(what);
    }
}

async fn claim(socket: &Path, name: &str) -> Client {
    let bus = Client::connect(socket).await.expect("the bus");
    bus.claim(name).await.expect("a name on the bus");
    bus
}

async fn run(config: Config, shared: [u8; 32], mut done: mpsc::UnboundedReceiver<Does>, tell: Sender<Seen>) {
    // A socket's path can't be long, and `dir`'s may be.
    let socket =
        std::env::temp_dir().join(format!("pretend-{}-{}.sock", std::process::id(), config.listen.port()));
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).expect("the bus's socket");
    tokio::spawn(busd::serve(listener, Box::new(busd::AllowAll), None));
    tokio::task::spawn_local(secrets(claim(&socket, "secrets").await, config.state_dir.join("secret")));
    tokio::task::spawn_local(backup(claim(&socket, "backup").await, shared));
    let (press, pressed) = mpsc::unbounded_channel();
    tokio::task::spawn_local(desktop(claim(&socket, "compositor").await, pressed, tell.clone()));
    tokio::task::spawn_local(computersd::serve(claim(&socket, SERVICE).await, config));

    let settings = Client::connect(&socket).await.expect("the bus");
    // It may not have its name yet.
    let mut watch = loop {
        match settings.request_stream(SERVICE, "watch", Value::Null).await {
            Ok(w) => break w,
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    let mut now = ComputersStatus::default();
    loop {
        tokio::select! {
            part = watch.next() => {
                let Some(Ok(part)) = part else { return };
                now = serde_json::from_value(part).expect("computersd's status");
                let list = now.computers.iter().filter_map(|c| Some((c.name.clone(), c.control?)));
                let _ = tell.send(Seen::Computers(list.collect()));
            }
            does = done.recv() => {
                let Some(does) = does else {
                    let _ = std::fs::remove_file(&socket);
                    return;
                };
                let ask = async |method: &str, params: Value| {
                    if let Err(e) = settings.request(SERVICE, method, params).await {
                        eprintln!("the pretend device: {method}: {e}");
                    }
                };
                match does {
                    Does::TurnOn(on) => ask("set", json!({"on": on})).await,
                    Does::TakeBack => _ = press.send(()),
                    Does::Allow | Does::Remove => {
                        let method = if does == Does::Allow { "allow" } else { "remove" };
                        // What was watched may not have come yet.
                        if let Ok(status) = settings.request(SERVICE, "status", Value::Null).await {
                            now = serde_json::from_value(status).expect("computersd's status");
                        }
                        for c in &now.computers {
                            ask(method, json!({"key": c.key})).await;
                        }
                    }
                }
            }
        }
    }
}

/// Keeps the one secret there is, its key, in a file: nothing here is worth hiding.
async fn secrets(bus: Client, path: PathBuf) {
    let mut requests = bus.take_requests().expect("requests");
    while let Some(Incoming::Request { id, method, params, .. }) = requests.next().await {
        let kept = || std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let answer = if method == "put" {
            std::fs::write(&path, params["value"].to_string()).expect("the secret kept");
            Ok(Value::Null)
        } else {
            kept().map(|value| json!({"value": value})).ok_or_else(|| error("not_found", "none"))
        };
        let _ = bus.respond(id, answer).await;
    }
}

/// Knows the vault's key for its computers.
async fn backup(bus: Client, shared: [u8; 32]) {
    let key: String = shared.iter().map(|b| format!("{b:02x}")).collect();
    let mut requests = bus.take_requests().expect("requests");
    while let Some(Incoming::Request { id, .. }) = requests.next().await {
        let _ = bus.respond(id, Ok(json!({"key": key}))).await;
    }
}

async fn desktop(bus: Client, mut pressed: mpsc::UnboundedReceiver<()>, tell: Sender<Seen>) {
    let mut requests = bus.take_requests().expect("requests");
    let mut control = None;
    let (mut x, mut y) = (SCREEN.0 / 2.0, SCREEN.1 / 2.0);
    let state = |control: u64, (x, y): (f32, f32)| {
        let state = ControlState { control, x, y, w: SCREEN.0, h: SCREEN.1, prompt: false };
        serde_json::to_value(state).expect("serializes")
    };
    loop {
        tokio::select! {
            Some(()) = pressed.recv() => {
                if let Some(id) = control.take() {
                    let _ = bus.respond(id, Ok(Value::Null)).await;
                    let _ = tell.send(Seen::Ended);
                }
            }
            request = requests.next() => match request {
                // `control_start`.
                Some(Incoming::Request { id, stream: true, .. }) => {
                    control = Some(id);
                    let _ = tell.send(Seen::Started);
                    let _ = bus.stream(id, state(id, (x, y))).await;
                }
                // Nobody is at the screen to answer: it's allowed in Settings.
                Some(Incoming::Request { method, .. }) if method == "ask_computer" => {}
                Some(Incoming::Request { id, params, .. }) => {
                    let p: ControlInputParams = serde_json::from_value(params).expect("control_input");
                    if control != Some(p.control) {
                        let _ = bus.respond(id, Err(error("permission_denied", "not in control"))).await;
                        continue;
                    }
                    for e in p.events {
                        match e {
                            ControlEvent::Move { x: to_x, y: to_y } => (x, y) = (to_x, to_y),
                            ControlEvent::Motion { dx, dy } => (x, y) = (x + dx, y + dy),
                            _ => {}
                        }
                        (x, y) = (x.clamp(0.0, SCREEN.0 - 1.0), y.clamp(0.0, SCREEN.1 - 1.0));
                        let _ = tell.send(Seen::Given(e, (x, y)));
                    }
                    let _ = bus.respond(id, Ok(state(p.control, (x, y)))).await;
                }
                Some(Incoming::Cancel { id }) => {
                    if control == Some(id) {
                        control = None;
                        let _ = tell.send(Seen::Ended);
                    }
                }
                None => return,
            }
        }
    }
}
