//! A pretend network, for developing on machines without NetworkManager and for
//! tests: a wired connection that's always up, and three Wi-Fi networks. "Home"
//! and "Neighbor" are secure, and their password is `password`. "Home" is on both
//! bands, and the others on 2.4 GHz only.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use protocol::net::{BandSignal, Connection, NetState, NetStatus, WifiBand, WifiNetwork};

use crate::Error;

pub struct Fake {
    state: Mutex<State>,
    /// How many times the status has been read, for tests of when netd reads it.
    reads: Arc<AtomicU64>,
}

struct State {
    wifi: bool,
    joined: Option<String>,
    known: HashSet<String>,
    /// The band chosen for a network.
    bands: HashMap<String, WifiBand>,
}

const NETWORKS: &[(&str, u8, bool)] = &[("Home", 82, true), ("Cafe", 55, false), ("Neighbor", 31, true)];

/// The bands network `ssid`, `strength` strong, is heard on.
fn bands(ssid: &str, strength: u8) -> Vec<BandSignal> {
    let mut bands = vec![BandSignal { band: WifiBand::Two, strength }];
    if ssid == "Home" {
        bands.push(BandSignal { band: WifiBand::Five, strength: strength - 14 });
    }
    bands
}

impl Default for Fake {
    fn default() -> Fake {
        Fake {
            state: Mutex::new(State {
                wifi: true,
                joined: None,
                known: HashSet::new(),
                bands: HashMap::new(),
            }),
            reads: Arc::default(),
        }
    }
}

impl Fake {
    /// On "Home" from the start, as a device that has been set up is.
    pub fn at_home() -> Fake {
        let fake = Fake::default();
        fake.connect("Home", Some("password")).expect("it's in range");
        fake
    }

    /// The count of status reads, to keep once the fake is netd's.
    pub fn reads(&self) -> Arc<AtomicU64> {
        self.reads.clone()
    }

    pub fn status(&self) -> NetStatus {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let s = self.state.lock().unwrap();
        let mut connections = vec![Connection {
            name: "Wired connection 1".into(),
            kind: "ethernet".into(),
            device: "eth0".into(),
            ip4: Some("10.0.2.15/24".into()),
        }];
        if let Some(ssid) = &s.joined {
            connections.push(Connection {
                name: ssid.clone(),
                kind: "wifi".into(),
                device: "wlan0".into(),
                ip4: Some("192.168.1.42/24".into()),
            });
        }
        NetStatus { state: NetState::Connected, connections, wifi_enabled: s.wifi, wifi_present: true }
    }

    pub fn networks(&self) -> Result<Vec<WifiNetwork>, Error> {
        let s = self.state.lock().unwrap();
        if !s.wifi {
            return Ok(Vec::new());
        }
        Ok(NETWORKS
            .iter()
            .map(|&(ssid, strength, secure)| {
                let (active, band) = (s.joined.as_deref() == Some(ssid), s.bands.get(ssid).copied());
                let bands = bands(ssid, strength);
                let on = active.then(|| bands.iter().find(|b| band.is_none_or(|c| c == b.band))).flatten();
                WifiNetwork {
                    ssid: ssid.into(),
                    strength: on.map_or(strength, |b| b.strength),
                    secure,
                    active,
                    known: s.known.contains(ssid),
                    on_band: on.map(|b| b.band),
                    band,
                    bands,
                }
            })
            .collect())
    }

    pub fn connect(&self, ssid: &str, password: Option<&str>) -> Result<(), Error> {
        let mut s = self.state.lock().unwrap();
        if !s.wifi {
            return Err(Error::unavailable("Wi-Fi is off"));
        }
        let Some(&(_, _, secure)) = NETWORKS.iter().find(|n| n.0 == ssid) else {
            return Err(Error::not_found(format!("no network called {ssid:?} in range")));
        };
        if secure && !s.known.contains(ssid) && password != Some("password") {
            return Err(Error::failed("couldn't join: wrong password?"));
        }
        s.known.insert(ssid.into());
        s.joined = Some(ssid.into());
        Ok(())
    }

    pub fn disconnect(&self) {
        self.state.lock().unwrap().joined = None;
    }

    pub fn forget(&self, ssid: &str) -> Result<(), Error> {
        let mut s = self.state.lock().unwrap();
        if !s.known.remove(ssid) {
            return Err(Error::not_found(format!("{ssid:?} isn't a saved network")));
        }
        s.bands.remove(ssid);
        if s.joined.as_deref() == Some(ssid) {
            s.joined = None;
        }
        Ok(())
    }

    pub fn set_band(&self, ssid: &str, band: Option<WifiBand>) -> Result<(), Error> {
        let mut s = self.state.lock().unwrap();
        if !s.known.contains(ssid) {
            return Err(Error::not_found(format!("{ssid:?} isn't a saved network")));
        }
        let heard = |b: WifiBand| bands(ssid, 50).iter().any(|h| h.band == b);
        if s.joined.as_deref() == Some(ssid) && band.is_some_and(|b| !heard(b)) {
            return Err(Error::failed(format!("couldn't join {ssid:?} on that band")));
        }
        match band {
            Some(b) => s.bands.insert(ssid.into(), b),
            None => s.bands.remove(ssid),
        };
        Ok(())
    }

    pub fn set_wifi(&self, on: bool) {
        let mut s = self.state.lock().unwrap();
        s.wifi = on;
        if !on {
            s.joined = None;
        }
    }
}
