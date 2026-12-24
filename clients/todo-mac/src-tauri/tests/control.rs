//! Lending the mouse and keyboard to a pretend device that runs the real `computersd`,
//! with a stand-in for the Mac's own.
#![cfg(target_os = "macos")]

mod common;
#[path = "../examples/support/device.rs"]
mod device;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{BackupServer, TempDir, joined, temp};
use computer_link::Identity;
use device::{Device, Does, SCREEN, Seen};
use protocol::scene::{ControlEvent, InputMods};
use todo_mac::control::machine::{Edge, Happened, Layout, PUSH, Rect, Verdict};
use todo_mac::control::{Change, Control, Device as Known, Hands, Near, Shared, Stage, Watching};
use todo_mac::core::Core;

const NONE: InputMods = InputMods { ctrl: false, alt: false, shift: false, logo: false };

/// A Mac whose mouse is moved by a test.
#[derive(Clone, Default)]
struct Pretend {
    trusted: Arc<AtomicBool>,
    watching: Arc<Mutex<Option<Arc<Shared>>>>,
}

struct Unwatch(Pretend);

impl Watching for Unwatch {
    fn nudge(&self) {}
}

impl Drop for Unwatch {
    fn drop(&mut self) {
        *self.0.watching.lock().unwrap() = None;
    }
}

impl Hands for Pretend {
    fn trusted(&self) -> bool {
        self.trusted.load(Ordering::Relaxed)
    }
    fn ask(&self) {}
    fn watch(&self, shared: Arc<Shared>) -> Result<Box<dyn Watching>, String> {
        shared.with(|m| m.set_displays(vec![Rect { x: 0.0, y: 0.0, w: 1000.0, h: 500.0 }]));
        *self.watching.lock().unwrap() = Some(shared);
        Ok(Box::new(Unwatch(self.clone())))
    }
}

/// Every key types an a.
struct A;
impl Layout for A {
    fn names(&mut self, _: u16, _: InputMods) -> Vec<String> {
        vec!["a".into()]
    }
    fn forget(&mut self) {}
}

impl Pretend {
    fn does(&self, what: Happened) -> Verdict {
        let shared = self.watching.lock().unwrap().clone().expect("the mouse is watched");
        shared.with(|m| m.happened(&what, &mut A, Instant::now()))
    }
    fn moves(&self, dx: f32, dy: f32) -> Verdict {
        self.does(Happened::Motion { at: (999.0, 250.0), dx, dy })
    }
}

struct Desk {
    mac: Pretend,
    control: Control,
    core: Arc<Core>,
    device: Device,
    seen: Receiver<Seen>,
    near: Arc<Mutex<Vec<Near>>>,
    /// Last, so the rest has finished with it.
    _dir: TempDir,
}

fn free_port() -> SocketAddr {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()
}

fn start(core: &Arc<Core>, mac: &Pretend, near: &Arc<Mutex<Vec<Near>>>) -> Control {
    let near = near.clone();
    let find = Box::new(move || near.lock().unwrap().clone());
    Control::start(core.clone(), Box::new(mac.clone()), find, "Test Mac".into(), |_| {})
}

/// A Mac and a device of one vault, or of two. The device is on, and near.
fn desk(name: &str, same_vault: bool) -> Desk {
    let dir = temp(name);
    let server = BackupServer::start(dir.0.join("server"));
    let (pi, core) = joined(&dir, &server, &["Todo"]);
    let core = Arc::new(core);
    let shared = if same_vault { *pi.keys.vault.computers_key() } else { [3; 32] };
    let (tell, seen) = mpsc::channel();
    // Its key is made beforehand, so the test knows it as the network would tell it.
    let state = dir.0.join("device");
    std::fs::create_dir_all(&state).unwrap();
    let key = Identity::generate();
    std::fs::write(state.join("secret"), serde_json::json!(key.to_hex().as_str()).to_string()).unwrap();
    let at = free_port();
    let device = Device::start(state, at, "Kitchen", shared, false, tell);
    device.does(Does::TurnOn(true));
    let near = vec![Near { device: Known { key: key.key(), name: "Kitchen".into() }, at }];
    let near = Arc::new(Mutex::new(near));
    let mac = Pretend::default();
    let control = start(&core, &mac, &near);
    Desk { mac, control, core, device, seen, near, _dir: dir }
}

impl Desk {
    #[track_caller]
    fn until(&self, stage: Stage) {
        let end = Instant::now() + Duration::from_secs(15);
        while self.control.status().stage != stage {
            assert!(Instant::now() < end, "never {stage:?}: {:?}", self.control.status());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The next thing on the device but news of who has asked.
    #[track_caller]
    fn sees(&self) -> Seen {
        loop {
            match self.seen.recv_timeout(Duration::from_secs(10)).expect("something on the device") {
                Seen::Computers(_) => {}
                s => return s,
            }
        }
    }

    fn set(&self, change: Change) {
        self.control.set(&change).unwrap();
    }

    fn choose(&self) {
        let key = self.near.lock().unwrap()[0].device.key.clone();
        self.set(Change { device: Some(key), ..Change::default() });
    }

    /// Chosen and allowed, the pointer still on the Mac.
    fn ready(&self) {
        self.mac.trusted.store(true, Ordering::Relaxed);
        self.set(Change { on: Some(true), ..Change::default() });
        self.until(Stage::Choose);
        self.choose();
        self.until(Stage::Waiting);
        self.device.does(Does::Allow);
        self.until(Stage::Ready);
        // It had control for a moment, to learn that it may.
        assert_eq!((self.sees(), self.sees()), (Seen::Started, Seen::Ended));
    }

    /// The pointer goes to the device.
    fn cross(&self) {
        assert_eq!(self.mac.moves(PUSH, 0.0), Verdict::Pass);
        self.until(Stage::Controlling);
        assert_eq!(self.sees(), Seen::Started);
        let entry = (0.0, 360.0);
        assert_eq!(self.sees(), Seen::Given(ControlEvent::Move { x: 0.0, y: 360.0 }, entry));
    }
}

#[test]
fn the_pointer_goes_to_the_device_and_back() {
    let d = desk("control", true);
    // Off until it's turned on, and then it says what's missing.
    assert_eq!(d.control.status().stage, Stage::Off);
    d.set(Change { on: Some(true), ..Change::default() });
    d.until(Stage::Permission);
    assert_eq!(d.control.status().found.len(), 1);
    d.ready();

    d.cross();
    // A burst of movement goes in a few sends, and none of it is lost.
    for _ in 0..200 {
        assert_eq!(d.mac.moves(2.0, 0.5), Verdict::Swallow);
        std::thread::sleep(Duration::from_micros(500));
    }
    let mut sends = 0;
    loop {
        let Seen::Given(ControlEvent::Motion { .. }, at) = d.sees() else { panic!("only movement") };
        sends += 1;
        if at == (400.0, 460.0) {
            break;
        }
    }
    assert!(sends < 40, "{sends} sends for a tenth of a second");
    d.mac.does(Happened::Key { code: 0, pressed: true, repeat: false, mods: NONE });
    let a = |pressed| ControlEvent::Key { key: "a".into(), pressed };
    assert_eq!(d.sees(), Seen::Given(a(true), (400.0, 460.0)));

    // Back past the edge it came in by.
    d.mac.moves(-SCREEN.0, 0.0);
    d.mac.moves(-PUSH, 0.0);
    assert_eq!(d.mac.moves(1.0, 0.0), Verdict::Pass, "at once, whatever the device does");
    d.until(Stage::Ready);
    while d.sees() != Seen::Ended {}

    // The user takes it back at the device, and it can go again.
    d.cross();
    d.device.does(Does::TakeBack);
    d.until(Stage::Ready);
    assert_eq!(d.sees(), Seen::Ended);
    assert_eq!(d.control.status().why.as_deref(), Some("Ended there"));
    d.cross();

    // Turned off on the device: it's gone.
    d.device.does(Does::TurnOn(false));
    d.until(Stage::Looking);
    assert!(d.control.status().why.is_some_and(|w| w.contains("Kitchen")));
    // And on again, it's found without being asked for.
    d.device.does(Does::TurnOn(true));
    d.until(Stage::Ready);
}

#[test]
fn quitting_gives_the_mac_its_input_back_and_forgets_nothing() {
    let d = desk("control-quit", true);
    d.ready();
    d.cross();
    let shared = d.mac.watching.lock().unwrap().clone().unwrap();
    d.control.stop();
    assert!(!shared.with(|m| m.grabbed()));
    assert!(d.mac.watching.lock().unwrap().is_none());
    assert_eq!(d.sees(), Seen::Ended);
    // Started again, it's as it was, and the device knows this Mac.
    let again = start(&d.core, &d.mac, &d.near);
    let end = Instant::now() + Duration::from_secs(10);
    while again.status().stage != Stage::Ready {
        assert!(Instant::now() < end, "{:?}", again.status());
        std::thread::sleep(Duration::from_millis(5));
    }
    // Turned off, nothing is watched.
    again.set(&Change { on: Some(false), edge: Some(Edge::Top), ..Change::default() }).unwrap();
    assert_eq!((again.status().stage, again.status().edge), (Stage::Off, Edge::Top));
    while d.mac.watching.lock().unwrap().is_some() {
        assert!(Instant::now() < end, "still watching");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn another_computer_in_the_devices_place_isnt_trusted() {
    let d = desk("control-changed", true);
    let real = d.near.lock().unwrap()[0].clone();
    // It says on the network that it's Kitchen, whose key it can't prove it has.
    d.mac.trusted.store(true, Ordering::Relaxed);
    let claimed = Known { key: "ab".repeat(32), name: "Kitchen".into() };
    d.near.lock().unwrap()[0].device = claimed.clone();
    d.set(Change { on: Some(true), ..Change::default() });
    d.until(Stage::Choose);
    d.choose();
    d.until(Stage::Changed);
    assert!(d.mac.watching.lock().unwrap().is_none());
    // One that says it has another key now isn't even connected to, until it's chosen.
    *d.near.lock().unwrap() = vec![real.clone()];
    d.set(Change { on: Some(false), ..Change::default() });
    d.set(Change { on: Some(true), ..Change::default() });
    let end = Instant::now() + Duration::from_secs(10);
    while d.control.status().found != [real.device.clone()] {
        assert!(Instant::now() < end, "it isn't found");
        std::thread::sleep(Duration::from_millis(5));
    }
    d.until(Stage::Changed);
    assert_eq!(d.control.status().device, Some(claimed));
    d.choose();
    d.until(Stage::Waiting);
}

#[test]
fn a_device_of_another_vault_refuses() {
    let d = desk("control-refused", false);
    d.mac.trusted.store(true, Ordering::Relaxed);
    d.set(Change { on: Some(true), ..Change::default() });
    d.until(Stage::Choose);
    d.choose();
    d.until(Stage::Refused);
    let unknown = Change { device: Some("00".into()), ..Change::default() };
    assert!(d.control.set(&unknown).is_err());
}
