//! BlueZ, over its D-Bus API on the system bus.
//!
//! The state comes from BlueZ's object manager, read fresh each time: the
//! adapter (`Adapter1`), its devices (`Device1`), and which of them have a
//! music stream set up (a `MediaTransport1`, which bluez-alsa makes a sound
//! output).
//!
//! Pairing needs an agent, which BlueZ asks to confirm a pairing or a
//! connection. btd's ([`Agent`]) says yes only for the device btd is pairing
//! at that moment, so nothing nearby can pair itself (a "keyboard" typing into
//! the device, say) while nobody's looking. The adapter is also pairable
//! (bondable, to the kernel) only while btd pairs. Headphones pair with no code
//! ("just works"); entering or comparing codes isn't supported yet.
//!
//! A headset can connect without its music profile, A2DP: AirPods often do,
//! coming out of their case. [`Bluez::tick`] connects that profile when a
//! connected headset hasn't had a music stream for [`AUDIO_GRACE`]. Trusted
//! devices (btd trusts what it pairs) reconnect by themselves, as BlueZ lets
//! them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use protocol::bluetooth::{BtDevice, BtStatus, SCAN_SECONDS, method};
use zbus::proxy::CacheProperties;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

use crate::{Error, kind, order};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const TRANSPORT: &str = "org.bluez.MediaTransport1";
const AGENT_MANAGER: &str = "org.bluez.AgentManager1";
/// Where btd's agent is.
const AGENT_PATH: &str = "/org/idealos/btd/agent";
/// The A2DP Audio Sink profile: a headset's music.
const AUDIO_SINK: &str = "0000110b-0000-1000-8000-00805f9b34fb";
/// How long a connected headset may go without a music stream before btd
/// connects one: BlueZ usually sets it up by itself within a second or two.
pub const AUDIO_GRACE: Duration = Duration::from_secs(4);
/// The least time between btd's tries at one headset's music profile.
const AUDIO_RETRY: Duration = Duration::from_secs(15);

type Interfaces = HashMap<String, HashMap<String, OwnedValue>>;
/// BlueZ's objects by path.
type Objects = HashMap<String, Interfaces>;
type Props = HashMap<String, OwnedValue>;

pub struct Bluez {
    conn: zbus::Connection,
    adapter: String,
    /// The device path being paired, which the agent may say yes to.
    pairing: Arc<Mutex<Option<String>>>,
    /// When the running scan started.
    scan: Mutex<Option<Instant>>,
    /// Connected headsets with no music stream: since when, and when btd last
    /// tried connecting one.
    silent: Mutex<HashMap<String, (Instant, Option<Instant>)>>,
}

impl From<zbus::Error> for Error {
    fn from(e: zbus::Error) -> Error {
        Error::unavailable(format!("BlueZ: {e}"))
    }
}

impl From<zbus::fdo::Error> for Error {
    fn from(e: zbus::fdo::Error) -> Error {
        Error::unavailable(format!("BlueZ: {e}"))
    }
}

/// A BlueZ method's error, as a request's: BlueZ says why in its message.
fn failed(e: zbus::Error) -> Error {
    match e {
        zbus::Error::MethodError(name, msg, _) => {
            Error::failed(msg.unwrap_or_else(|| name.trim_start_matches("org.bluez.Error.").to_owned()))
        }
        e => e.into(),
    }
}

fn get<T: TryFrom<OwnedValue>>(props: &Props, key: &str) -> Option<T> {
    T::try_from(props.get(key)?.try_clone().ok()?).ok()
}

impl Bluez {
    /// Find the adapter and register the agent. Fails if there's no BlueZ or
    /// no adapter.
    pub async fn connect() -> Result<Bluez, Error> {
        let conn = zbus::Connection::system().await?;
        let mut bluez = Bluez {
            conn,
            adapter: String::new(),
            pairing: Arc::default(),
            scan: Mutex::new(None),
            silent: Mutex::default(),
        };
        let objects = bluez.objects().await?;
        let mut adapters: Vec<&String> =
            objects.iter().filter(|(_, i)| i.contains_key(ADAPTER)).map(|(p, _)| p).collect();
        adapters.sort();
        let Some(adapter) = adapters.first() else { return Err(Error::unavailable("no Bluetooth adapter")) };
        bluez.adapter = adapter.to_string();
        let agent = Agent { pairing: bluez.pairing.clone() };
        bluez.conn.object_server().at(AGENT_PATH, agent).await?;
        let manager = bluez.proxy("/org/bluez", AGENT_MANAGER).await?;
        let path = ObjectPath::try_from(AGENT_PATH).map_err(zbus::Error::from)?;
        manager.call::<_, _, ()>("RegisterAgent", &(&path, "NoInputNoOutput")).await?;
        manager.call::<_, _, ()>("RequestDefaultAgent", &(&path,)).await?;
        // Not pairable (bondable) but while btd pairs: see `device`.
        let adapter = bluez.proxy(&bluez.adapter, ADAPTER).await?;
        adapter.set_property("Pairable", false).await?;
        log::info!("btd: adapter {}", bluez.adapter);
        Ok(bluez)
    }

    async fn proxy<'a>(&'a self, path: &'a str, iface: &'a str) -> Result<zbus::Proxy<'a>, Error> {
        Ok(zbus::proxy::Builder::new(&self.conn)
            .destination(BLUEZ)?
            .path(path)?
            .interface(iface)?
            .cache_properties(CacheProperties::No)
            .build()
            .await?)
    }

    async fn objects(&self) -> Result<Objects, Error> {
        let manager = self.proxy("/", "org.freedesktop.DBus.ObjectManager").await?;
        let objects: HashMap<OwnedObjectPath, Interfaces> = manager.call("GetManagedObjects", &()).await?;
        Ok(objects.into_iter().map(|(p, i)| (p.to_string(), i)).collect())
    }

    pub async fn status(&self) -> Result<BtStatus, Error> {
        let objects = self.objects().await?;
        let Some(adapter) = objects.get(self.adapter.as_str()).and_then(|i| i.get(ADAPTER)) else {
            return Ok(BtStatus { present: false, powered: false, scanning: false, devices: Vec::new() });
        };
        let streaming: Vec<String> = objects
            .values()
            .filter_map(|i| get::<OwnedObjectPath>(i.get(TRANSPORT)?, "Device"))
            .map(|p| p.to_string())
            .collect();
        let prefix = format!("{}/", self.adapter);
        let devices = objects
            .iter()
            .filter(|(p, _)| p.starts_with(&prefix))
            .filter_map(|(p, i)| Some((p, i.get(DEVICE)?)))
            .filter_map(|(path, d)| {
                let address: String = get(d, "Address")?;
                // Alias falls back to the address when there's no name.
                let name = get::<String>(d, "Name").map(|_| get(d, "Alias").unwrap_or_default());
                let connected = get(d, "Connected").unwrap_or(false);
                Some(BtDevice {
                    name: name.filter(|n: &String| !n.is_empty()).unwrap_or_else(|| address.clone()),
                    address,
                    kind: kind(get::<String>(d, "Icon").as_deref()),
                    paired: get(d, "Paired").unwrap_or(false),
                    connected,
                    audio: connected && streaming.contains(path),
                })
            })
            .collect();
        Ok(BtStatus {
            present: true,
            powered: get(adapter, "Powered").unwrap_or(false),
            scanning: get(adapter, "Discovering").unwrap_or(false),
            devices: order(devices),
        })
    }

    pub async fn power(&self, on: bool) -> Result<(), Error> {
        self.proxy(&self.adapter, ADAPTER).await?.set_property("Powered", on).await?;
        Ok(())
    }

    pub async fn scan(&self, on: bool) -> Result<(), Error> {
        let adapter = self.proxy(&self.adapter, ADAPTER).await?;
        let started = if on {
            adapter.call::<_, _, ()>("StartDiscovery", &()).await.map_err(failed)?;
            Some(Instant::now())
        } else {
            // Stopping a scan that isn't running is fine.
            let _ = adapter.call::<_, _, ()>("StopDiscovery", &()).await;
            None
        };
        *self.scan.lock().unwrap() = started;
        Ok(())
    }

    /// Pair, connect, disconnect or forget the device at `address`.
    pub async fn device(&self, method: &str, address: &str) -> Result<(), Error> {
        let path = format!("{}/dev_{}", self.adapter, address.replace(':', "_"));
        let objects = self.objects().await?;
        let Some(props) = objects.get(path.as_str()).and_then(|i| i.get(DEVICE)) else {
            return Err(Error::not_found(address));
        };
        let paired: bool = get(props, "Paired").unwrap_or(false);
        let device = self.proxy(&path, DEVICE).await?;
        match method {
            method::PAIR => {
                if !paired {
                    // `Pairable` is the kernel's "bondable": off, a pairing keeps
                    // no keys, even one btd starts, and is gone at the first
                    // disconnect. So it's on only while btd pairs; otherwise a
                    // device nearby can't bond with the Pi by asking.
                    let adapter = self.proxy(&self.adapter, ADAPTER).await?;
                    adapter.set_property("Pairable", true).await?;
                    *self.pairing.lock().unwrap() = Some(path.clone());
                    let paired = device.call::<_, _, ()>("Pair", &()).await;
                    *self.pairing.lock().unwrap() = None;
                    if let Err(e) = adapter.set_property("Pairable", false).await {
                        log::warn!("btd: couldn't make the adapter unpairable again: {e}");
                    }
                    paired.map_err(failed)?;
                }
                device.set_property("Trusted", true).await?;
                device.call::<_, _, ()>("Connect", &()).await.map_err(failed)?;
            }
            method::CONNECT => {
                if !paired {
                    return Err(Error::failed(format!("{address} isn't paired")));
                }
                device.call::<_, _, ()>("Connect", &()).await.map_err(failed)?;
            }
            method::DISCONNECT => device.call::<_, _, ()>("Disconnect", &()).await.map_err(failed)?,
            method::FORGET => {
                let adapter = self.proxy(&self.adapter, ADAPTER).await?;
                let path = ObjectPath::try_from(path.as_str()).map_err(zbus::Error::from)?;
                adapter.call::<_, _, ()>("RemoveDevice", &(&path,)).await.map_err(failed)?;
            }
            _ => unreachable!("lib.rs sends only device methods"),
        }
        Ok(())
    }

    /// End a scan that's run its time, and connect music for headsets that
    /// connected without.
    pub async fn tick(&self) {
        let ended =
            self.scan.lock().unwrap().is_some_and(|t| t.elapsed() >= Duration::from_secs(SCAN_SECONDS));
        if ended {
            let _ = self.scan(false).await;
        }
        let Ok(objects) = self.objects().await else { return };
        let streaming: Vec<String> = objects
            .values()
            .filter_map(|i| get::<OwnedObjectPath>(i.get(TRANSPORT)?, "Device"))
            .map(|p| p.to_string())
            .collect();
        let silent: Vec<String> = objects
            .iter()
            .filter_map(|(p, i)| Some((p.clone(), i.get(DEVICE)?)))
            .filter(|(p, d)| {
                let sink = get::<Vec<String>>(d, "UUIDs").is_some_and(|u| u.iter().any(|u| u == AUDIO_SINK));
                sink && get(d, "Paired").unwrap_or(false)
                    && get(d, "Connected").unwrap_or(false)
                    && !streaming.contains(p)
            })
            .map(|(p, _)| p)
            .collect();
        let now = Instant::now();
        let due: Vec<String> = {
            let mut seen = self.silent.lock().unwrap();
            seen.retain(|p, _| silent.contains(p));
            silent
                .into_iter()
                .filter(|p| {
                    let (since, tried) = seen.entry(p.clone()).or_insert((now, None));
                    let due = now.duration_since(*since) >= AUDIO_GRACE
                        && tried.is_none_or(|t| now.duration_since(t) >= AUDIO_RETRY);
                    if due {
                        *tried = Some(now);
                    }
                    due
                })
                .collect()
        };
        for path in due {
            log::info!("btd: {path} connected without music; connecting A2DP");
            let Ok(device) = self.proxy(&path, DEVICE).await else { continue };
            if let Err(e) = device.call::<_, _, ()>("ConnectProfile", &(AUDIO_SINK,)).await {
                log::warn!("btd: {path}: A2DP: {e}");
            }
        }
    }
}

/// btd's pairing agent: see the module docs.
struct Agent {
    pairing: Arc<Mutex<Option<String>>>,
}

impl Agent {
    fn allow(&self, device: &OwnedObjectPath, what: &str) -> zbus::fdo::Result<()> {
        if self.pairing.lock().unwrap().as_deref() == Some(device.as_str()) {
            log::info!("btd: agent: {what} {device}: yes");
            Ok(())
        } else {
            log::warn!("btd: agent: {what} {device}: no, btd isn't pairing it");
            Err(zbus::fdo::Error::AccessDenied(format!("btd isn't pairing {device}")))
        }
    }
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    fn request_pin_code(&self, device: OwnedObjectPath) -> zbus::fdo::Result<String> {
        Err(zbus::fdo::Error::NotSupported(format!("{device} wants a PIN code; btd can't ask for one yet")))
    }

    fn display_pin_code(&self, _device: OwnedObjectPath, _code: String) {}

    fn request_passkey(&self, device: OwnedObjectPath) -> zbus::fdo::Result<u32> {
        Err(zbus::fdo::Error::NotSupported(format!("{device} wants a passkey; btd can't ask for one yet")))
    }

    fn display_passkey(&self, _device: OwnedObjectPath, _passkey: u32, _entered: u16) {}

    fn request_confirmation(&self, device: OwnedObjectPath, _passkey: u32) -> zbus::fdo::Result<()> {
        self.allow(&device, "confirm pairing")
    }

    fn request_authorization(&self, device: OwnedObjectPath) -> zbus::fdo::Result<()> {
        self.allow(&device, "authorize pairing")
    }

    fn authorize_service(&self, device: OwnedObjectPath, _uuid: String) -> zbus::fdo::Result<()> {
        self.allow(&device, "authorize connection")
    }

    fn cancel(&self) {}
}
