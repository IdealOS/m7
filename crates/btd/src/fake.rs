//! Pretend Bluetooth, for developing on machines without BlueZ and for tests.
//!
//! Nothing is paired at first. A scan finds two headsets, a phone, a keyboard
//! and two nameless beacons (which [`order`](crate::order) hides). Pairing
//! works for all of them except the keyboard, which refuses. A headset
//! connects for music too.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use protocol::bluetooth::{BtDevice, BtKind, BtStatus, SCAN_SECONDS, method};

use crate::{Error, order};

const NEARBY: &[(&str, &str, BtKind)] = &[
    ("38:C4:3A:17:C7:53", "AirPods Pro", BtKind::Audio),
    ("AC:80:0A:11:22:33", "WH-1000XM4", BtKind::Audio),
    ("5C:E9:1E:44:55:66", "Pixel 8", BtKind::Phone),
    ("F0:B3:EC:77:88:99", "Magic Keyboard", BtKind::Input),
    ("4A:11:22:33:44:55", "", BtKind::Other),
    ("6B:AA:BB:CC:DD:EE", "", BtKind::Other),
];

/// The one that refuses to pair.
const REFUSES: &str = "F0:B3:EC:77:88:99";

pub struct Fake {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    powered: bool,
    /// When the running scan started.
    scan: Option<Instant>,
    /// Found by a scan since btd started.
    found: bool,
    /// Paired devices: address, connected.
    paired: Vec<(String, bool)>,
}

impl Default for Fake {
    fn default() -> Fake {
        Fake { state: Mutex::new(State { powered: true, ..State::default() }) }
    }
}

impl Fake {
    pub fn status(&self) -> BtStatus {
        let s = self.state.lock().unwrap();
        let devices = NEARBY
            .iter()
            .filter_map(|&(address, name, kind)| {
                let paired = s.paired.iter().find(|(a, _)| a == address);
                if paired.is_none() && !s.found {
                    return None;
                }
                let connected = s.powered && paired.is_some_and(|p| p.1);
                let name = if name.is_empty() { address } else { name };
                Some(BtDevice {
                    address: address.into(),
                    name: name.into(),
                    kind,
                    paired: paired.is_some(),
                    connected,
                    audio: connected && kind == BtKind::Audio,
                })
            })
            .collect();
        BtStatus { present: true, powered: s.powered, scanning: s.scan.is_some(), devices: order(devices) }
    }

    pub fn tick(&self) {
        let mut s = self.state.lock().unwrap();
        if s.scan.is_some_and(|t| t.elapsed() >= Duration::from_secs(SCAN_SECONDS)) {
            s.scan = None;
        }
    }

    pub fn power(&self, on: bool) {
        let mut s = self.state.lock().unwrap();
        s.powered = on;
        if !on {
            s.scan = None;
        }
    }

    pub fn scan(&self, on: bool) -> Result<(), Error> {
        let mut s = self.state.lock().unwrap();
        if on && !s.powered {
            return Err(Error::unavailable("Bluetooth is off"));
        }
        s.scan = on.then(Instant::now);
        s.found |= on;
        Ok(())
    }

    pub fn device(&self, method: &str, address: &str) -> Result<(), Error> {
        let mut s = self.state.lock().unwrap();
        if !s.powered {
            return Err(Error::unavailable("Bluetooth is off"));
        }
        let paired = s.paired.iter().position(|(a, _)| a == address);
        let nearby = s.found && NEARBY.iter().any(|d| d.0 == address);
        match (method, paired) {
            (method::PAIR, Some(i)) => s.paired[i].1 = true,
            (method::PAIR, None) if nearby && address == REFUSES => {
                return Err(Error::failed(format!("{address} refused to pair")));
            }
            (method::PAIR, None) if nearby => s.paired.push((address.into(), true)),
            (method::CONNECT, Some(i)) => s.paired[i].1 = true,
            (method::DISCONNECT, Some(i)) => s.paired[i].1 = false,
            (method::FORGET, Some(i)) => {
                s.paired.remove(i);
            }
            (method::CONNECT | method::DISCONNECT | method::FORGET, None) if nearby => {
                return Err(Error::failed(format!("{address} isn't paired")));
            }
            _ => return Err(Error::not_found(address)),
        }
        Ok(())
    }
}
