//! Lending the Mac's mouse and keyboard to a device of the same vault, over the home
//! network (`docs/companion-app.md` section 5, `crates/computer-link`).
//!
//! [`Control`] is what the window sees and sets. Its thread finds the chosen device,
//! connects to it and, while it's connected, has the [`Hands`] watch the Mac's mouse and
//! keyboard. [`machine`] decides where they go, and [`mac`] is the real Mac.
//!
//! The device is known by the key it had when the user chose it, which the handshake
//! proves. One of the same name with another key isn't connected to until it's chosen
//! again. What this Mac is known by is in the Keychain, apart from the vault's keys.

pub mod mac;
pub mod machine;
pub mod strip;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use computer_link::client::{Listener, Speaker, connect};
use computer_link::{Identity, MDNS_SERVICES, PING_EVERY, Request};
use mdns::browse::Browse;
use serde::{Deserialize, Serialize};

use crate::core::Core;
use machine::{Edge, Machine, Standing};

/// The name this Mac's own key pair is kept under.
pub const IDENTITY_SECRET: &str = "computer";
/// The least time between two sends to the device, which makes about 120 a second.
const PACE: Duration = Duration::from_micros(8300);
/// How long to look for devices.
const LOOK: Duration = Duration::from_secs(1);
/// How long to leave it before looking or connecting again.
const AGAIN: Duration = Duration::from_secs(3);

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The Mac must get its input back even if a thread died holding this.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The mouse and keyboard of a Mac, or stand-ins for them.
pub trait Hands: Send + Sync {
    /// Whether macOS lets this app have them.
    fn trusted(&self) -> bool;
    /// Show the user where to allow it.
    fn ask(&self);
    /// Show `shared`'s machine what they do from now on, until the result is dropped.
    fn watch(&self, shared: Arc<Shared>) -> Result<Box<dyn Watching>, String>;
}

pub trait Watching: Send + Sync {
    /// The machine changed other than by an event: do as it has it.
    fn nudge(&self);
}

/// A device that may be controlled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// Its public key, in hex.
    pub key: String,
    pub name: String,
}

/// A device on the network, and where it listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Near {
    pub device: Device,
    pub at: SocketAddr,
}

/// Looks for devices, for up to a few seconds.
pub type Find = Box<dyn Fn() -> Vec<Near> + Send + Sync>;

/// Those on the home network.
pub fn find() -> Vec<Near> {
    let what = Browse { services: &MDNS_SERVICES, txt: true, wait: LOOK };
    let found = mdns::browse::browse(what).unwrap_or_else(|e| {
        log::info!("control: looking for devices: {e}");
        Vec::new()
    });
    nearby(found)
}

/// The devices among `found`, each once though it's found under two names.
fn nearby(found: Vec<mdns::browse::Found>) -> Vec<Near> {
    let near = found.into_iter().filter_map(|f| {
        let key = f.txt.get("key").filter(|k| k.len() == 64)?.to_lowercase();
        let name = f.txt.get("name").cloned().unwrap_or(f.name);
        Some(Near { device: Device { key, name }, at: (f.address?, f.port).into() })
    });
    let mut once: Vec<Near> = Vec::new();
    for n in near {
        if !once.iter().any(|o| o.device.key == n.device.key) {
            once.push(n);
        }
    }
    once
}

/// What the user chose, kept in `control.json` beside the database.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    on: bool,
    edge: Edge,
    device: Option<Device>,
}

/// What to change; what's missing stays.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Change {
    pub on: Option<bool>,
    pub edge: Option<Edge>,
    /// The key of a device that was found.
    pub device: Option<String>,
}

/// How far it has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    #[default]
    Off,
    /// This Mac hasn't joined a vault, which is how a device knows it.
    Join,
    /// macOS must be told to allow it.
    Permission,
    /// Looking for the chosen device, or for any.
    Looking,
    /// There are devices, and none is chosen.
    Choose,
    Connecting,
    /// The user must allow this Mac on the device.
    Waiting,
    Ready,
    /// The mouse and keyboard are the device's.
    Controlling,
    /// The device's key isn't the one it had when it was chosen.
    Changed,
    /// The device isn't of this vault.
    Refused,
}

/// All there is to show.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ControlStatus {
    pub on: bool,
    pub edge: Edge,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    /// The devices on the network.
    pub found: Vec<Device>,
    pub stage: Stage,
    /// What went wrong last, or why the pointer came back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// The machine, and those who wait for it.
pub struct Shared {
    machine: Mutex<Machine>,
    /// There's something to send.
    outgoing: Condvar,
    changed: Mutex<Sender<()>>,
}

impl Shared {
    fn new(changed: Sender<()>) -> Shared {
        let machine = Mutex::new(Machine::new(Instant::now()));
        Shared { machine, outgoing: Condvar::new(), changed: Mutex::new(changed) }
    }

    /// Use the machine, for a moment: macOS waits for whoever has it.
    pub fn with<T>(&self, f: impl FnOnce(&mut Machine) -> T) -> T {
        let mut m = locked(&self.machine);
        let seen = |m: &Machine| (m.standing(), m.why().map(str::to_owned));
        let before = seen(&m);
        let out = f(&mut m);
        let (after, waiting) = (seen(&m), m.has_some());
        drop(m);
        if waiting {
            self.outgoing.notify_one();
        }
        if before != after {
            let _ = locked(&self.changed).send(());
        }
        out
    }
}

struct Inner {
    core: Arc<Core>,
    hands: Box<dyn Hands>,
    find: Find,
    /// This Mac's name, for the device's list.
    name: String,
    path: PathBuf,
    settings: Mutex<Settings>,
    /// The devices found, how far it has got short of a connection, and what's wrong.
    view: Mutex<(Vec<Near>, Stage, Option<String>)>,
    shared: Arc<Shared>,
    /// Counts changes of the settings, and is told of the end.
    turn: Mutex<Turn>,
    turned: Condvar,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Turn {
    count: u64,
    over: bool,
}

/// See the module's own words. Dropping it, or [`Control::stop`], ends it.
pub struct Control {
    inner: Arc<Inner>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Control {
    /// Start, as the user left it. `tell` is called when [`Control::status`] has changed.
    pub fn start(
        core: Arc<Core>,
        hands: Box<dyn Hands>,
        find: Find,
        name: String,
        tell: impl Fn(ControlStatus) + Send + 'static,
    ) -> Control {
        let path = core.dir.join("control.json");
        let kept = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let (changed, changes) = mpsc::channel();
        let inner = Arc::new(Inner {
            core,
            hands,
            find,
            name,
            path,
            settings: Mutex::new(kept.unwrap_or_default()),
            view: Mutex::default(),
            shared: Arc::new(Shared::new(changed)),
            turn: Mutex::default(),
            turned: Condvar::new(),
        });
        // On a thread of its own, as the one that made the change may be the tap's.
        let telling = Arc::downgrade(&inner);
        std::thread::spawn(move || {
            let mut last = None;
            while changes.recv().is_ok() {
                while changes.try_recv().is_ok() {}
                let Some(inner) = telling.upgrade() else { return };
                let now = inner.status();
                if last.as_ref() != Some(&now) {
                    tell(now.clone());
                    last = Some(now);
                }
            }
        });
        let running = inner.clone();
        let thread = std::thread::spawn(move || running.run());
        Control { inner, thread: Mutex::new(Some(thread)) }
    }

    pub fn status(&self) -> ControlStatus {
        self.inner.status()
    }

    /// Change what's chosen. How it stands then is told, as any change is.
    pub fn set(&self, change: &Change) -> Result<(), String> {
        let inner = &self.inner;
        let mut settings = locked(&inner.settings);
        let mut next = settings.clone();
        next.on = change.on.unwrap_or(next.on);
        next.edge = change.edge.unwrap_or(next.edge);
        if let Some(key) = &change.device {
            let view = locked(&inner.view);
            let near = view.0.iter().find(|n| n.device.key == *key);
            next.device = Some(near.ok_or("That device isn't on the network any more.")?.device.clone());
        }
        let bytes = serde_json::to_vec_pretty(&next).expect("serializes");
        std::fs::write(&inner.path, bytes).map_err(|e| format!("{}: {e}", inner.path.display()))?;
        // Another edge needs no new connection.
        let again = (next.on, &next.device) != (settings.on, &settings.device) || change.device.is_some();
        inner.shared.with(|m| m.set_edge(next.edge));
        *settings = next;
        drop(settings);
        if again {
            inner.turn(false);
        }
        inner.tell();
        Ok(())
    }

    /// Show the user where macOS asks for permission.
    pub fn ask(&self) {
        self.inner.hands.ask();
    }

    /// Give the Mac its input back and end, without forgetting what was chosen.
    pub fn stop(&self) {
        self.inner.shared.with(|m| m.give_back(None));
        self.inner.turn(true);
        // A device being looked for or connected to isn't waited for: nothing is lent then.
        let until = Instant::now() + Duration::from_secs(1);
        if let Some(t) = locked(&self.thread).take() {
            while !t.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    fn status(&self) -> ControlStatus {
        let Settings { on, edge, device } = locked(&self.settings).clone();
        let (near, stage, problem) = locked(&self.view).clone();
        let (standing, why) = self.shared.with(|m| (m.standing(), m.why().map(str::to_owned)));
        let stage = match standing {
            _ if !on => Stage::Off,
            Standing::Apart => stage,
            Standing::Checking => Stage::Connecting,
            Standing::Waiting => Stage::Waiting,
            Standing::Ready => Stage::Ready,
            Standing::InControl => Stage::Controlling,
        };
        let found = near.into_iter().map(|n| n.device).collect();
        ControlStatus { on, edge, device, found, stage, why: problem.or(why).filter(|_| on) }
    }

    fn tell(&self) {
        let _ = locked(&self.shared.changed).send(());
    }

    /// The settings changed, or it's over.
    fn turn(&self, over: bool) {
        let mut turn = locked(&self.turn);
        turn.count += 1;
        turn.over |= over;
        self.turned.notify_all();
    }

    fn stand(&self, stage: Stage, problem: Option<String>) {
        let mut view = locked(&self.view);
        (view.1, view.2) = (stage, problem);
        drop(view);
        self.tell();
    }

    /// Wait until the settings change after `seen`, or `at_most` this long.
    fn wait(&self, seen: Turn, at_most: Duration) {
        let turn = locked(&self.turn);
        let _ = self.turned.wait_timeout_while(turn, at_most, |t| *t == seen);
    }

    fn run(&self) {
        loop {
            let seen = *locked(&self.turn);
            if seen.over {
                return;
            }
            let rest = self.round(seen);
            self.wait(seen, rest);
        }
    }

    /// Get as far as can be. Returns how long to leave it before trying again.
    fn round(&self, seen: Turn) -> Duration {
        let Settings { on, edge, device: chosen } = locked(&self.settings).clone();
        if !on {
            self.stand(Stage::Off, None);
            return Duration::from_secs(3600);
        }
        let vault = locked(&self.core.keys).as_ref().map(|k| k.vault.computers_key());
        let Some(vault) = vault else {
            self.stand(Stage::Join, None);
            return AGAIN;
        };
        if matches!(locked(&self.view).1, Stage::Off | Stage::Join) {
            self.stand(Stage::Looking, None);
        }
        let mut near = (self.find)();
        near.sort_by(|a, b| (&a.device.name, &a.device.key).cmp(&(&b.device.name, &b.device.key)));
        locked(&self.view).0.clone_from(&near);
        if !self.hands.trusted() {
            self.stand(Stage::Permission, None);
            return AGAIN;
        }
        let Some(chosen) = chosen else {
            self.stand(if near.is_empty() { Stage::Looking } else { Stage::Choose }, None);
            return AGAIN;
        };
        let Some(device) = near.iter().find(|n| n.device.key == chosen.key) else {
            let renewed = near.iter().any(|n| n.device.name == chosen.name);
            self.stand(if renewed { Stage::Changed } else { Stage::Looking }, None);
            return AGAIN;
        };
        let me = match identity(&self.core) {
            Ok(me) => me,
            Err(e) => {
                self.stand(Stage::Looking, Some(e));
                return AGAIN;
            }
        };
        // What went wrong before stays in sight until this goes well.
        let problem = locked(&self.view).2.clone();
        self.stand(Stage::Connecting, problem);
        let (speaker, listener, peer) = match connect(device.at, &me, &vault, &self.name) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                self.stand(Stage::Refused, None);
                return AGAIN;
            }
            Err(e) => {
                log::info!("control: {}: {e}", device.at);
                self.stand(Stage::Looking, Some(format!("Couldn't connect to {}.", chosen.name)));
                return AGAIN;
            }
        };
        // What it says on the network is anyone's to say. This it has proved.
        if peer.key != chosen.key {
            speaker.close();
            self.stand(Stage::Changed, None);
            return AGAIN;
        }
        let problem = self.lend(seen, edge, &speaker, listener);
        self.stand(Stage::Looking, problem.map(|e| format!("{}: {e}", chosen.name)));
        // Straight away if it was going well, as after the Mac slept.
        Duration::from_millis(500)
    }

    /// Lend the mouse and keyboard over a connection, until it ends or the settings
    /// change. Returns what went wrong.
    fn lend(&self, seen: Turn, edge: Edge, speaker: &Speaker, mut listener: Listener) -> Option<String> {
        let shared = &self.shared;
        shared.with(|m| {
            m.set_edge(edge);
            m.connected(Instant::now());
        });
        self.stand(Stage::Connecting, None);
        let watching = match self.hands.watch(shared.clone()) {
            Ok(w) => w,
            Err(e) => {
                shared.with(|m| m.apart(None));
                speaker.close();
                return Some(e);
            }
        };
        let gone = Mutex::new(None);
        std::thread::scope(|s| {
            s.spawn(|| {
                let end = loop {
                    match listener.hear() {
                        Ok(reply) => {
                            let nudge = shared.with(|m| {
                                let before = m.grabbed();
                                m.heard(reply, Instant::now());
                                m.grabbed() != before
                            });
                            if nudge {
                                watching.nudge();
                            }
                        }
                        Err(e) => break e,
                    }
                };
                log::info!("control: the connection ended: {end}");
                shared.with(|m| m.apart(Some("The connection to the device was lost.".into())));
                watching.nudge();
                *locked(&gone) = Some("the connection was lost".to_owned());
                // Wakes whoever waits below, for whom nothing else has changed.
                let _held = locked(&self.turn);
                self.turned.notify_all();
            });
            s.spawn(|| {
                if let Err(e) = self.send(speaker) {
                    log::info!("control: sending: {e}");
                }
                // Ends the listener too.
                speaker.close();
            });
            let turn = locked(&self.turn);
            let turn = self.turned.wait_while(turn, |t| *t == seen && locked(&gone).is_none());
            drop(turn);
            // The Mac has its input back before anything that might take a while.
            shared.with(|m| m.apart(None));
            watching.nudge();
            speaker.close();
        });
        let turned = *locked(&self.turn) != seen;
        gone.into_inner().unwrap_or_else(|e| e.into_inner()).filter(|_| !turned)
    }

    /// Send what the machine has for the device, no more often than [`PACE`], and pings,
    /// until the machine has no device.
    fn send(&self, speaker: &Speaker) -> std::io::Result<()> {
        let mut pinged = Instant::now();
        let mut last: Option<Instant> = None;
        loop {
            let mut machine = locked(&self.shared.machine);
            while !machine.has_some()
                && machine.standing() != Standing::Apart
                && pinged.elapsed() < PING_EVERY
            {
                let wait = PING_EVERY.saturating_sub(pinged.elapsed());
                machine =
                    self.shared.outgoing.wait_timeout(machine, wait).unwrap_or_else(|e| e.into_inner()).0;
            }
            if machine.standing() == Standing::Apart {
                return Ok(());
            }
            drop(machine);
            // Movement adds up in the outbox meanwhile.
            if let Some(rest) = last.and_then(|l| PACE.checked_sub(l.elapsed())) {
                std::thread::sleep(rest);
            }
            let next = locked(&self.shared.machine).take();
            if let Some(request) = next {
                last = Some(Instant::now());
                speaker.send(&request)?;
            }
            if pinged.elapsed() >= PING_EVERY {
                pinged = Instant::now();
                speaker.send(&Request::Ping)?;
            }
        }
    }
}

/// What this Mac is known by, made the first time.
pub fn identity(core: &Core) -> Result<Identity, String> {
    // Sharing messages asks too, and there must be only one.
    static MAKING: Mutex<()> = Mutex::new(());
    let _making = locked(&MAKING);
    let secrets = &core.secrets;
    if let Some(kept) = secrets.load(IDENTITY_SECRET)? {
        return Identity::from_hex(&kept).ok_or("this Mac's key in the Keychain is damaged".into());
    }
    let me = Identity::generate();
    secrets.save(IDENTITY_SECRET, &me.to_hex())?;
    Ok(me)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_found_under_both_its_names_is_one() {
        let at = |service: &str, n: u8| mdns::browse::Found {
            name: format!("moxon-{n}"),
            service: service.into(),
            host: format!("moxon-{n}.local"),
            port: 7381,
            address: Some([192, 168, 1, n].into()),
            txt: [("key".into(), format!("{n:064x}")), ("name".into(), format!("Desk {n}"))].into(),
        };
        let [new, old] = MDNS_SERVICES;
        // One device answers to both names, another only to the one from before the rename.
        let near = nearby(vec![at(old, 1), at(old, 2), at(new, 1)]);
        assert_eq!(near.iter().map(|n| n.device.name.as_str()).collect::<Vec<_>>(), ["Desk 1", "Desk 2"]);
    }
}
