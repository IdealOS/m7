//! The `bluetooth` service: pairing and connecting devices, headphones first,
//! over BlueZ ([`bluez`]) or, for development and tests, pretend devices
//! ([`fake`]).
//!
//! Requests run in their own tasks (pairing takes seconds). `watch` streams the
//! status when it starts and whenever it changes: btd looks every [`POLL`], and
//! at once after anything it was asked to change. Each look also does btd's
//! housekeeping ([`Backend::tick`]): ending a scan after
//! [`SCAN_SECONDS`](protocol::bluetooth::SCAN_SECONDS), and connecting a
//! headset for music when it connected without (see [`bluez`]).

pub mod bluez;
pub mod fake;

use std::sync::Arc;
use std::time::Duration;

use bus_client::{Client, Incoming};
use protocol::BusError;
use protocol::bluetooth::{AddressParams, BtDevice, BtKind, BtStatus, PowerParams, ScanParams, code, method};
use protocol::bus::code as bus_code;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Mutex, Notify};

/// How often btd looks for changes nobody asked it for.
pub const POLL: Duration = Duration::from_secs(2);

/// Why a request failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn unavailable(m: impl Into<String>) -> Error {
        Error { code: code::UNAVAILABLE, message: m.into() }
    }
    pub fn failed(m: impl Into<String>) -> Error {
        Error { code: code::FAILED, message: m.into() }
    }
    pub fn not_found(address: &str) -> Error {
        Error { code: code::NOT_FOUND, message: format!("no Bluetooth device {address} is paired or nearby") }
    }
}

impl From<Error> for BusError {
    fn from(e: Error) -> BusError {
        BusError { code: e.code.into(), message: e.message }
    }
}

/// Where btd gets Bluetooth from.
pub enum Backend {
    Bluez(bluez::Bluez),
    Fake(fake::Fake),
    /// No BlueZ or no adapter: every status says so.
    None,
}

impl Backend {
    pub async fn status(&self) -> Result<BtStatus, Error> {
        match self {
            Backend::Bluez(b) => b.status().await,
            Backend::Fake(f) => Ok(f.status()),
            Backend::None => {
                Ok(BtStatus { present: false, powered: false, scanning: false, devices: Vec::new() })
            }
        }
    }

    /// Housekeeping, every [`POLL`].
    pub async fn tick(&self) {
        match self {
            Backend::Bluez(b) => b.tick().await,
            Backend::Fake(f) => f.tick(),
            Backend::None => {}
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, BusError> {
        let none = || Err(Error::unavailable("this device has no Bluetooth").into());
        match method {
            method::STATUS => Ok(to_value(self.status().await?)),
            method::POWER => {
                let p: PowerParams = parse(params)?;
                match self {
                    Backend::Bluez(b) => b.power(p.on).await?,
                    Backend::Fake(f) => f.power(p.on),
                    Backend::None => return none(),
                }
                Ok(Value::Null)
            }
            method::SCAN => {
                let p: ScanParams = parse(params)?;
                match self {
                    Backend::Bluez(b) => b.scan(p.on).await?,
                    Backend::Fake(f) => f.scan(p.on)?,
                    Backend::None => return none(),
                }
                Ok(Value::Null)
            }
            method::PAIR | method::CONNECT | method::DISCONNECT | method::FORGET => {
                let p: AddressParams = parse(params)?;
                let address = p.address.to_ascii_uppercase();
                match self {
                    Backend::Bluez(b) => b.device(method, &address).await?,
                    Backend::Fake(f) => f.device(method, &address)?,
                    Backend::None => return none(),
                }
                log::info!("btd: {method} {address}: done");
                Ok(Value::Null)
            }
            other => Err(BusError {
                code: bus_code::BAD_REQUEST.into(),
                message: format!("bluetooth has no method {other:?}"),
            }),
        }
    }
}

/// What a device is, from the icon name BlueZ gives it (`audio-headset`,
/// `input-keyboard`, `phone`...).
pub fn kind(icon: Option<&str>) -> BtKind {
    let icon = icon.unwrap_or("");
    if icon.starts_with("audio-") {
        BtKind::Audio
    } else if icon.starts_with("input-") {
        BtKind::Input
    } else if icon.starts_with("phone") {
        BtKind::Phone
    } else if icon.starts_with("computer") {
        BtKind::Computer
    } else {
        BtKind::Other
    }
}

/// The devices to show, in order: paired first, then audio first, then by
/// name. Unpaired devices with no name of their own (beacons, mostly) go,
/// including those whose name is their address, in any case or spelling.
pub fn order(mut devices: Vec<BtDevice>) -> Vec<BtDevice> {
    let bare =
        |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_uppercase();
    devices.retain(|d| d.paired || bare(&d.name) != bare(&d.address));
    devices.sort_by(|a, b| {
        (!a.paired, a.kind != BtKind::Audio, a.name.to_lowercase()).cmp(&(
            !b.paired,
            b.kind != BtKind::Audio,
            b.name.to_lowercase(),
        ))
    });
    devices
}

/// Serve `backend` on `bus`, which must already have claimed `bluetooth`.
pub async fn serve(bus: Client, backend: Backend) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let backend = Arc::new(backend);
    let watchers: Arc<Mutex<Vec<u64>>> = Arc::default();
    let changed = Arc::new(Notify::new());
    // Housekeeping, and pushing the status to watchers when it changes.
    let watch_task = {
        let (bus, backend, watchers, changed) =
            (bus.clone(), backend.clone(), watchers.clone(), changed.clone());
        tokio::spawn(async move {
            let mut last: Option<BtStatus> = backend.status().await.ok();
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(POLL) => backend.tick().await,
                    _ = changed.notified() => {}
                }
                let Ok(now) = backend.status().await else { continue };
                if last.as_ref() != Some(&now) {
                    let v = to_value(&now);
                    for &w in watchers.lock().await.iter() {
                        let _ = bus.stream(w, v.clone()).await;
                    }
                    last = Some(now);
                }
            }
        })
    };
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, stream: true, .. } if method == method::WATCH => {
                match backend.status().await.map(to_value) {
                    Ok(v) => {
                        let _ = bus.stream(id, v).await;
                        watchers.lock().await.push(id);
                    }
                    Err(e) => {
                        let _ = bus.respond(id, Err(e.into())).await;
                    }
                }
            }
            Incoming::Request { id, method, .. } if method == method::WATCH => {
                let e = BusError {
                    code: bus_code::BAD_REQUEST.into(),
                    message: "watch must be sent as a streamed request".into(),
                };
                let _ = bus.respond(id, Err(e)).await;
            }
            Incoming::Request { id, method, params, .. } => {
                let (bus, backend, changed) = (bus.clone(), backend.clone(), changed.clone());
                tokio::spawn(async move {
                    let answer = backend.call(&method, params).await;
                    if let Err(e) = &answer {
                        log::warn!("btd: {method}: {}", e.message);
                    }
                    let _ = bus.respond(id, answer).await;
                    if method != method::STATUS {
                        changed.notify_one();
                    }
                });
            }
            Incoming::Cancel { id } => watchers.lock().await.retain(|w| *w != id),
        }
    }
    watch_task.abort();
    Ok(())
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, BusError> {
    serde_json::from_value(params)
        .map_err(|e| BusError { code: bus_code::BAD_REQUEST.into(), message: format!("bad params: {e}") })
}

fn to_value(v: impl Serialize) -> Value {
    serde_json::to_value(v).expect("results serialize")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(address: &str, name: &str, kind: BtKind, paired: bool) -> BtDevice {
        BtDevice { address: address.into(), name: name.into(), kind, paired, connected: false, audio: false }
    }

    #[test]
    fn kinds_come_from_bluez_icons() {
        assert_eq!(kind(Some("audio-headset")), BtKind::Audio);
        assert_eq!(kind(Some("audio-headphones")), BtKind::Audio);
        assert_eq!(kind(Some("input-keyboard")), BtKind::Input);
        assert_eq!(kind(Some("phone")), BtKind::Phone);
        assert_eq!(kind(Some("computer")), BtKind::Computer);
        assert_eq!(kind(None), BtKind::Other);
    }

    #[test]
    fn paired_then_audio_then_by_name_and_no_nameless_strangers() {
        let shown = order(vec![
            dev("00:00:00:00:00:01", "zebra speaker", BtKind::Audio, false),
            dev("00:00:00:00:00:02", "00:00:00:00:00:02", BtKind::Other, false),
            dev("00:00:00:00:00:03", "Keyboard", BtKind::Input, false),
            dev("00:00:00:00:00:04", "Phone", BtKind::Phone, true),
            dev("00:00:00:00:00:05", "AirPods", BtKind::Audio, true),
            dev("00:00:00:00:00:06", "00:00:00:00:00:06", BtKind::Other, true),
            dev("64:DB:A0:13:40:92", "64:db:a0:13:40:92", BtKind::Other, false),
            dev("64:DB:A0:13:40:93", "64-db-a0-13-40-93", BtKind::Other, false),
        ]);
        let names: Vec<&str> = shown.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["AirPods", "00:00:00:00:00:06", "Phone", "zebra speaker", "Keyboard"]);
    }
}
