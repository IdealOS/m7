//! Screen sharing's state, kept by the desktop for every backend: whether the user
//! wants it on, whether it's running, who is watching or waiting to, and which
//! waiting viewers the user let in or turned away.
//!
//! The video itself is the KMS backend's (`backend::kms::share`); the hosted
//! backend has no video hardware, so there sharing is unavailable. The desktop
//! answers the bus (`share_start`, `share_stop`, `share_watch`), shows the top
//! bar's indicator and asks the user about each viewer; the backend reads
//! [`Sharing::wanted`] each pass, starts or stops the video to match, and reports
//! back: [`Sharing::started`], [`Sharing::stopped`], viewers joining and leaving.
//! The user's answers come back to it as [`Sharing::take_verdicts`].
//!
//! Sharing is off whenever the compositor starts: nothing turns it on but a
//! request. A viewer that connects waits, getting no frames, until the user allows
//! it; one turned down can't ask again from the same address for
//! [`TURNED_DOWN_FOR`], so a device on the network can't keep the prompt up. A
//! viewer waiting doesn't disturb the one watching: it replaces it only once
//! allowed.

use std::time::{Duration, Instant};

use protocol::BusError;
use protocol::scene::{ShareState, ShareStatus, ShareViewer};

use crate::desktop::Out;

/// The TCP port viewers connect to, unless `--share-port` says otherwise.
pub const DEFAULT_PORT: u16 = 5901;
/// How long an address the user turned down is refused without asking.
pub const TURNED_DOWN_FOR: Duration = Duration::from_secs(60);

/// A viewer, by the backend's id for its connection.
#[derive(Debug, Clone, PartialEq)]
pub struct Viewer {
    pub id: u64,
    pub address: String,
}

#[derive(Debug)]
pub struct Sharing {
    /// The backend can share (it said so with [`Sharing::set_available`]).
    available: bool,
    port: u16,
    /// The user wants it on.
    wanted: bool,
    /// The backend has it running.
    running: bool,
    /// Why it stopped or couldn't start.
    error: Option<String>,
    /// The viewer the user let in.
    watching: Option<Viewer>,
    /// A viewer waiting for the user's answer.
    waiting: Option<Viewer>,
    /// `share_start` requests waiting for the backend to start.
    starting: Vec<u64>,
    /// `share_watch` streams.
    watchers: Vec<u64>,
    /// The user's answers, for the backend: viewer id, and whether it may watch.
    verdicts: Vec<(u64, bool)>,
    /// Addresses (without the port) the user turned down, and when.
    turned_down: Vec<(String, Instant)>,
    /// The status changed since [`Sharing::take_changed`] last looked.
    changed: bool,
}

/// An address without its port: `192.168.1.30:51234` is `192.168.1.30`.
fn host(address: &str) -> &str {
    match address.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => address,
    }
}

impl Sharing {
    pub fn new(port: u16) -> Sharing {
        Sharing {
            available: false,
            port,
            wanted: false,
            running: false,
            error: None,
            watching: None,
            waiting: None,
            starting: Vec::new(),
            watchers: Vec::new(),
            verdicts: Vec::new(),
            turned_down: Vec::new(),
            changed: false,
        }
    }

    pub fn status(&self) -> ShareStatus {
        let state = if !self.available {
            ShareState::Unavailable
        } else if self.running {
            ShareState::On
        } else {
            ShareState::Off
        };
        let viewer = match (&self.watching, &self.waiting) {
            (Some(v), _) => Some(ShareViewer { address: v.address.clone(), allowed: true }),
            (None, Some(v)) => Some(ShareViewer { address: v.address.clone(), allowed: false }),
            (None, None) => None,
        };
        ShareStatus { state, port: self.port, viewer, error: self.error.clone() }
    }

    fn status_value(&self) -> serde_json::Value {
        serde_json::to_value(self.status()).expect("serializes")
    }

    /// Tell every watcher the new status.
    fn notify(&mut self, out: &mut Vec<Out>) {
        self.changed = true;
        let data = self.status_value();
        for &id in &self.watchers {
            out.push(Out::Part { id, data: data.clone() });
        }
    }

    // --- The bus ---------------------------------------------------------------

    /// `share_start` (request `id`): answered once the backend has started, or now
    /// if it can't or already has.
    pub fn start(&mut self, id: u64, out: &mut Vec<Out>) {
        if !self.available {
            let message = "this device can't share its screen: it needs a Raspberry Pi 4's video \
                           hardware and the KMS backend's direct scanout"
                .to_owned();
            let e = BusError { code: "unavailable".into(), message };
            return out.push(Out::Respond { id, result: Err(e) });
        }
        if self.running {
            return out.push(Out::Respond { id, result: Ok(self.status_value()) });
        }
        if !self.wanted {
            log::info!("share: turning on");
        }
        self.wanted = true;
        self.error = None;
        self.starting.push(id);
    }

    /// `share_stop` (request `id`, or the top bar's indicator with none).
    pub fn stop(&mut self, id: Option<u64>, out: &mut Vec<Out>) {
        if self.wanted || self.running {
            log::info!("share: turning off");
        }
        self.wanted = false;
        self.running = false;
        self.watching = None;
        self.waiting = None;
        for s in std::mem::take(&mut self.starting) {
            let e = BusError { code: "cancelled".into(), message: "sharing was turned off".into() };
            out.push(Out::Respond { id: s, result: Err(e) });
        }
        if let Some(id) = id {
            out.push(Out::Respond { id, result: Ok(self.status_value()) });
        }
        self.notify(out);
    }

    /// `share_watch` (streamed request `id`): the status now, then each change.
    pub fn watch(&mut self, id: u64, out: &mut Vec<Out>) {
        self.watchers.push(id);
        out.push(Out::Part { id, data: self.status_value() });
    }

    /// The caller gave up on request `id`. Returns whether it was one of ours.
    pub fn cancel(&mut self, id: u64) -> bool {
        let before = self.watchers.len() + self.starting.len();
        self.watchers.retain(|&w| w != id);
        self.starting.retain(|&s| s != id);
        before != self.watchers.len() + self.starting.len()
    }

    // --- The backend -----------------------------------------------------------

    /// The backend can share, on `port`.
    pub fn set_available(&mut self, port: u16) {
        self.available = true;
        self.port = port;
        self.changed = true;
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The user wants sharing on.
    pub fn wanted(&self) -> bool {
        self.wanted
    }

    /// The backend tried to start sharing.
    pub fn started(&mut self, result: Result<(), String>, out: &mut Vec<Out>) {
        match result {
            Ok(()) => {
                self.running = true;
                let status = self.status_value();
                for id in std::mem::take(&mut self.starting) {
                    out.push(Out::Respond { id, result: Ok(status.clone()) });
                }
            }
            Err(e) => {
                log::warn!("share: {e}");
                self.wanted = false;
                self.running = false;
                for id in std::mem::take(&mut self.starting) {
                    let err = BusError { code: "failed".into(), message: e.clone() };
                    out.push(Out::Respond { id, result: Err(err) });
                }
                self.error = Some(e);
            }
        }
        self.notify(out);
    }

    /// Sharing stopped on its own (the video hardware failed).
    pub fn stopped(&mut self, error: String, out: &mut Vec<Out>) {
        self.wanted = false;
        self.running = false;
        self.watching = None;
        self.waiting = None;
        self.error = Some(error);
        self.notify(out);
    }

    /// Viewer `id` connected from `address` at `now`. Returns whether to ask the
    /// user about it; if not (it was turned down lately), the backend drops it.
    pub fn viewer_joined(&mut self, id: u64, address: &str, now: Instant, out: &mut Vec<Out>) -> bool {
        self.turned_down.retain(|(_, at)| now.duration_since(*at) < TURNED_DOWN_FOR);
        if self.turned_down.iter().any(|(h, _)| h == host(address)) {
            log::info!("share: {address} was turned down lately; not asking again yet");
            return false;
        }
        log::info!("share: {address} wants to watch; asking");
        self.waiting = Some(Viewer { id, address: address.to_owned() });
        self.notify(out);
        true
    }

    /// Viewer `id` disconnected.
    pub fn viewer_left(&mut self, id: u64, out: &mut Vec<Out>) {
        let mut gone = false;
        for slot in [&mut self.watching, &mut self.waiting] {
            if slot.as_ref().is_some_and(|v| v.id == id) {
                *slot = None;
                gone = true;
            }
        }
        if gone {
            self.notify(out);
        }
    }

    /// The viewer waiting to watch, if any (the one a prompt asks about).
    pub fn waiting(&self) -> Option<&Viewer> {
        self.waiting.as_ref()
    }

    /// The user answered the prompt about viewer `id` at `now`.
    pub fn answer(&mut self, id: u64, allow: bool, now: Instant, out: &mut Vec<Out>) {
        let Some(v) = self.waiting.take_if(|v| v.id == id) else { return };
        if allow {
            log::info!("share: the user let {} watch", v.address);
            self.watching = Some(v);
        } else {
            log::info!("share: the user turned {} down", v.address);
            self.turned_down.push((host(&v.address).to_owned(), now));
        }
        self.verdicts.push((id, allow));
        self.notify(out);
    }

    /// The user's answers since the last call, for the backend.
    pub fn take_verdicts(&mut self) -> Vec<(u64, bool)> {
        std::mem::take(&mut self.verdicts)
    }

    /// Whether the status changed since the last call (for the top bar).
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The top bar's indicator text, or `None` to hide it.
    pub fn indicator(&self) -> Option<&'static str> {
        if !self.running {
            None
        } else if self.watching.is_some() {
            Some("● Sharing, watched")
        } else if self.waiting.is_some() {
            Some("● Sharing, asking")
        } else {
            Some("● Sharing")
        }
    }
}

/// `share_*` answers as JSON, for tests.
#[cfg(test)]
fn parts(out: &[Out]) -> Vec<serde_json::Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Part { data, .. } => Some(data.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn responses(out: &[Out]) -> Vec<(u64, Result<serde_json::Value, String>)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Respond { id, result } => Some((*id, result.clone().map_err(|e| e.code))),
                _ => None,
            })
            .collect()
    }

    fn on() -> Sharing {
        let mut s = Sharing::new(DEFAULT_PORT);
        s.set_available(5901);
        let mut out = Vec::new();
        s.start(1, &mut out);
        s.started(Ok(()), &mut out);
        s
    }

    #[test]
    fn off_until_asked_and_unavailable_without_video_hardware() {
        let mut s = Sharing::new(DEFAULT_PORT);
        assert_eq!(s.status().state, ShareState::Unavailable);
        let mut out = Vec::new();
        s.start(1, &mut out);
        assert_eq!(responses(&out), [(1, Err("unavailable".into()))]);
        assert!(!s.wanted());
        s.set_available(5901);
        assert_eq!(s.status().state, ShareState::Off);
        assert!(!s.wanted(), "available isn't on");
    }

    #[test]
    fn start_answers_once_the_backend_has_started() {
        let mut s = Sharing::new(DEFAULT_PORT);
        s.set_available(5901);
        let mut out = Vec::new();
        s.watch(7, &mut out);
        s.start(1, &mut out);
        assert!(s.wanted() && responses(&out).is_empty(), "waits for the backend");
        s.started(Ok(()), &mut out);
        let r = responses(&out);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].1.as_ref().unwrap()["state"], "on");
        let p = parts(&out);
        assert_eq!((p[0]["state"].as_str(), p[1]["state"].as_str()), (Some("off"), Some("on")));
        assert_eq!(s.indicator(), Some("● Sharing"));
    }

    #[test]
    fn a_failed_start_says_why_and_stays_off() {
        let mut s = Sharing::new(DEFAULT_PORT);
        s.set_available(5901);
        let mut out = Vec::new();
        s.start(1, &mut out);
        s.started(Err("no encoder".into()), &mut out);
        assert_eq!(responses(&out), [(1, Err("failed".into()))]);
        assert!(!s.wanted());
        assert_eq!(s.status().error.as_deref(), Some("no encoder"));
        assert_eq!(s.indicator(), None);
    }

    #[test]
    fn a_viewer_waits_for_the_user_and_doesnt_bump_the_one_watching() {
        let mut s = on();
        let (mut out, now) = (Vec::new(), Instant::now());
        assert!(s.viewer_joined(10, "192.168.1.30:5000", now, &mut out));
        assert_eq!(
            s.status().viewer,
            Some(ShareViewer { address: "192.168.1.30:5000".into(), allowed: false })
        );
        assert_eq!(s.indicator(), Some("● Sharing, asking"));
        s.answer(10, true, now, &mut out);
        assert_eq!(s.take_verdicts(), [(10, true)]);
        assert_eq!(s.indicator(), Some("● Sharing, watched"));
        // Another connects: it waits, and the first keeps watching.
        assert!(s.viewer_joined(11, "192.168.1.40:6000", now, &mut out));
        assert_eq!(s.status().viewer.unwrap().address, "192.168.1.30:5000", "the watching one is shown");
        assert_eq!(s.waiting().map(|v| v.id), Some(11));
        s.viewer_left(11, &mut out);
        assert_eq!(s.waiting(), None);
        assert!(s.status().viewer.unwrap().allowed);
    }

    #[test]
    fn a_turned_down_address_cant_ask_again_for_a_minute() {
        let mut s = on();
        let (mut out, now) = (Vec::new(), Instant::now());
        assert!(s.viewer_joined(10, "192.168.1.30:5000", now, &mut out));
        s.answer(10, false, now, &mut out);
        assert_eq!(s.take_verdicts(), [(10, false)]);
        assert_eq!(s.status().viewer, None);
        assert!(
            !s.viewer_joined(11, "192.168.1.30:5001", now + Duration::from_secs(5), &mut out),
            "another port"
        );
        assert!(s.viewer_joined(12, "192.168.1.31:5001", now, &mut out), "another host may");
        s.answer(12, false, now, &mut out);
        assert!(s.viewer_joined(13, "192.168.1.30:5002", now + TURNED_DOWN_FOR, &mut out), "after a minute");
    }

    #[test]
    fn stopping_drops_viewers_and_tells_watchers() {
        let mut s = on();
        let (mut out, now) = (Vec::new(), Instant::now());
        s.watch(7, &mut out);
        s.viewer_joined(10, "[::1]:5000", now, &mut out);
        s.answer(10, true, now, &mut out);
        out.clear();
        s.stop(Some(2), &mut out);
        assert!(!s.wanted());
        assert_eq!(responses(&out)[0].1.as_ref().unwrap()["state"], "off");
        assert_eq!(parts(&out).last().unwrap()["state"], "off");
        assert_eq!(s.status().viewer, None);
        assert_eq!(s.indicator(), None);
        assert!(s.cancel(7) && !s.cancel(7));
    }

    #[test]
    fn hosts_lose_their_port() {
        assert_eq!(host("192.168.1.30:5000"), "192.168.1.30");
        assert_eq!(host("[::1]:5000"), "[::1]");
        assert_eq!(host("pi.local"), "pi.local");
    }
}
