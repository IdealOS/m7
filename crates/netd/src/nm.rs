//! NetworkManager, over its D-Bus API on the system bus.
//!
//! Only the parts netd needs: the overall state and Wi-Fi switch, active
//! connections and their addresses, a Wi-Fi device's access points (and asking
//! it to scan), saved connection profiles, and activating, adding, deactivating
//! and deleting connections. Properties are read fresh each time (no caching,
//! no signal subscriptions), which is plenty for a settings screen.

use std::collections::HashMap;
use std::time::Duration;

use protocol::net::{BandSignal, Connection, NetState, NetStatus, WifiBand, WifiNetwork};
use zbus::proxy::CacheProperties;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use crate::Error;

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
/// `NM_DEVICE_TYPE_WIFI`.
const TYPE_WIFI: u32 = 2;
/// `NM_ACTIVE_CONNECTION_STATE_*`.
const ACTIVATED: u32 = 2;
const DEACTIVATED: u32 = 4;
/// How long joining a network may take. NetworkManager gives a failed try up
/// after about 25 s and tries again, so this leaves room for a second one.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

pub struct Nm {
    conn: zbus::Connection,
}

impl From<zbus::Error> for Error {
    fn from(e: zbus::Error) -> Error {
        Error::unavailable(format!("NetworkManager: {e}"))
    }
}

type Settings = HashMap<String, HashMap<String, OwnedValue>>;

/// The settings group of a Wi-Fi profile, and the one with its password.
const WIFI_GROUP: &str = "802-11-wireless";
const SECURITY_GROUP: &str = "802-11-wireless-security";

/// A saved Wi-Fi network.
struct Profile {
    path: String,
    /// The only band it may be joined by.
    band: Option<WifiBand>,
}

/// An access point in range.
#[derive(Debug, Clone)]
struct Ap {
    path: String,
    ssid: String,
    strength: u8,
    secure: bool,
    band: Option<WifiBand>,
}

/// NetworkManager's name for a band.
fn nm_band(band: WifiBand) -> &'static str {
    match band {
        WifiBand::Two => "bg",
        WifiBand::Five => "a",
    }
}

fn text(v: &OwnedValue) -> Option<String> {
    v.try_clone().ok()?.try_into().ok()
}

/// Whether the network the device is on is kept to one band, and it's on the other.
fn strayed(on: &WifiNetwork) -> bool {
    on.band.is_some() && on.on_band.is_some() && on.band != on.on_band
}

/// The networks `aps` (strongest first) make up, one per SSID, the device being on `active`.
fn group(aps: &[Ap], active: &str, known: &HashMap<String, Profile>) -> Vec<WifiNetwork> {
    let mut out: Vec<WifiNetwork> = Vec::new();
    for ap in aps {
        let i = out.iter().position(|n| n.ssid == ap.ssid).unwrap_or_else(|| {
            let profile = known.get(&ap.ssid);
            out.push(WifiNetwork {
                ssid: ap.ssid.clone(),
                strength: ap.strength,
                secure: ap.secure,
                active: false,
                known: profile.is_some(),
                bands: Vec::new(),
                on_band: None,
                band: profile.and_then(|p| p.band),
            });
            out.len() - 1
        });
        let n = &mut out[i];
        if ap.path == active {
            (n.active, n.strength, n.on_band) = (true, ap.strength, ap.band);
        }
        if let Some(band) = ap.band
            && !n.bands.iter().any(|b| b.band == band)
        {
            n.bands.push(BandSignal { band, strength: ap.strength });
            n.bands.sort_by_key(|b| b.band);
        }
    }
    out
}

impl Nm {
    pub async fn connect() -> Result<Nm, Error> {
        let conn = zbus::Connection::system().await?;
        let nm = Nm { conn };
        // Fail now, not on the first request, if NetworkManager isn't there.
        nm.prop::<u32>(NM_PATH, NM, "State").await?;
        Ok(nm)
    }

    async fn proxy<'a>(&'a self, path: &'a str, iface: &'a str) -> Result<zbus::Proxy<'a>, Error> {
        Ok(zbus::proxy::Builder::new(&self.conn)
            .destination(NM)?
            .path(path)?
            .interface(iface)?
            .cache_properties(CacheProperties::No)
            .build()
            .await?)
    }

    async fn prop<T>(&self, path: &str, iface: &str, name: &str) -> Result<T, Error>
    where
        T: TryFrom<OwnedValue>,
        T::Error: Into<zbus::Error>,
    {
        Ok(self.proxy(path, iface).await?.get_property::<T>(name).await?)
    }

    async fn paths(&self, path: &str, iface: &str, name: &str) -> Result<Vec<String>, Error> {
        let v: Vec<OwnedObjectPath> = self.prop(path, iface, name).await?;
        Ok(v.into_iter().map(|p| p.to_string()).collect())
    }

    /// The first Wi-Fi device's path.
    async fn wifi_device(&self) -> Result<Option<String>, Error> {
        for dev in self.paths(NM_PATH, NM, "Devices").await? {
            if self.prop::<u32>(&dev, DEVICE, "DeviceType").await? == TYPE_WIFI {
                return Ok(Some(dev));
            }
        }
        Ok(None)
    }

    pub async fn status(&self) -> Result<NetStatus, Error> {
        let state = match self.prop::<u32>(NM_PATH, NM, "State").await? {
            70 => NetState::Connected,
            50 | 60 => NetState::Limited,
            40 => NetState::Connecting,
            0 => NetState::Unavailable,
            _ => NetState::Disconnected,
        };
        let mut connections = Vec::new();
        for active in self.paths(NM_PATH, NM, "ActiveConnections").await? {
            let name: String = self.prop(&active, ACTIVE, "Id").await?;
            let kind: String = self.prop(&active, ACTIVE, "Type").await?;
            let device = match self.paths(&active, ACTIVE, "Devices").await?.first() {
                Some(d) => self.prop::<String>(d, DEVICE, "Interface").await?,
                None => String::new(),
            };
            let ip4 = match self.prop::<OwnedObjectPath>(&active, ACTIVE, "Ip4Config").await {
                Ok(p) if p.as_str() != "/" => self.address(p.as_str()).await,
                _ => None,
            };
            let kind = match kind.as_str() {
                "802-11-wireless" => "wifi".to_owned(),
                "802-3-ethernet" => "ethernet".to_owned(),
                other => other.to_owned(),
            };
            if kind == "loopback" {
                continue;
            }
            connections.push(Connection { name, kind, device, ip4 });
        }
        Ok(NetStatus {
            state,
            connections,
            wifi_enabled: self.prop(NM_PATH, NM, "WirelessEnabled").await?,
            wifi_present: self.wifi_device().await?.is_some(),
        })
    }

    /// An IP4Config's first address, as `address/prefix`.
    async fn address(&self, config: &str) -> Option<String> {
        let data: Vec<HashMap<String, OwnedValue>> = self.prop(config, IP4, "AddressData").await.ok()?;
        let first = data.first()?;
        let address: String = first.get("address")?.try_clone().ok()?.try_into().ok()?;
        let prefix: u32 =
            first.get("prefix").and_then(|v| v.try_clone().ok()).and_then(|v| v.try_into().ok()).unwrap_or(0);
        Some(format!("{address}/{prefix}"))
    }

    /// Saved Wi-Fi profiles, by SSID.
    async fn profiles(&self) -> Result<HashMap<String, Profile>, Error> {
        let settings = self.proxy(SETTINGS_PATH, SETTINGS).await?;
        let list: Vec<OwnedObjectPath> = settings.call("ListConnections", &()).await?;
        let mut out = HashMap::new();
        for path in list {
            let s: Settings = self.proxy(path.as_str(), PROFILE).await?.call("GetSettings", &()).await?;
            let Some(wifi) = s.get(WIFI_GROUP) else { continue };
            if let Some(ssid) = wifi.get("ssid").and_then(|v| v.try_clone().ok())
                && let Ok(bytes) = Vec::<u8>::try_from(ssid)
            {
                let band = wifi.get("band").and_then(text);
                let band = [WifiBand::Two, WifiBand::Five]
                    .into_iter()
                    .find(|b| band.as_deref() == Some(nm_band(*b)));
                let profile = Profile { path: path.to_string(), band };
                out.insert(String::from_utf8_lossy(&bytes).into_owned(), profile);
            }
        }
        Ok(out)
    }

    /// Access points in range, strongest first.
    async fn access_points(&self, device: &str) -> Result<Vec<Ap>, Error> {
        let wireless = self.proxy(device, WIRELESS).await?;
        let list: Vec<OwnedObjectPath> = wireless.call("GetAllAccessPoints", &()).await?;
        let mut aps = Vec::new();
        for path in list {
            let p = path.as_str();
            let ssid: Vec<u8> = self.prop(p, ACCESS_POINT, "Ssid").await?;
            if ssid.is_empty() {
                continue; // hidden
            }
            let strength: u8 = self.prop(p, ACCESS_POINT, "Strength").await?;
            let flags: u32 = self.prop(p, ACCESS_POINT, "Flags").await?;
            let wpa: u32 = self.prop(p, ACCESS_POINT, "WpaFlags").await?;
            let rsn: u32 = self.prop(p, ACCESS_POINT, "RsnFlags").await?;
            let mhz: u32 = self.prop(p, ACCESS_POINT, "Frequency").await?;
            aps.push(Ap {
                path: p.to_owned(),
                ssid: String::from_utf8_lossy(&ssid).into_owned(),
                strength,
                secure: flags & 1 != 0 || wpa != 0 || rsn != 0,
                band: WifiBand::of(mhz),
            });
        }
        aps.sort_by_key(|a| std::cmp::Reverse(a.strength));
        Ok(aps)
    }

    pub async fn networks(&self, rescan: bool) -> Result<Vec<WifiNetwork>, Error> {
        let Some(device) = self.wifi_device().await? else { return Ok(Vec::new()) };
        if rescan {
            let wireless = self.proxy(&device, WIRELESS).await?;
            let opts: HashMap<&str, Value> = HashMap::new();
            // A scan already under way is fine.
            let _: Result<(), _> = wireless.call("RequestScan", &(opts,)).await;
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        let active: OwnedObjectPath = self.prop(&device, WIRELESS, "ActiveAccessPoint").await?;
        let known = self.profiles().await?;
        Ok(group(&self.access_points(&device).await?, active.as_str(), &known))
    }

    pub async fn connect_wifi(&self, ssid: &str, password: Option<&str>) -> Result<(), Error> {
        let device = self.wifi_device().await?.ok_or_else(|| Error::unavailable("no Wi-Fi device"))?;
        let nm = self.proxy(NM_PATH, NM).await?;
        let dev = ObjectPath::try_from(device.as_str()).map_err(zbus::Error::from)?;
        let none = ObjectPath::try_from("/").map_err(zbus::Error::from)?;
        let (active, made): (OwnedObjectPath, Option<OwnedObjectPath>) =
            match self.profiles().await?.get(ssid) {
                Some(profile) => {
                    let profile = ObjectPath::try_from(profile.path.as_str()).map_err(zbus::Error::from)?;
                    (nm.call("ActivateConnection", &(profile, &dev, &none)).await?, None)
                }
                None => {
                    let Ap { path: ap, secure, .. } =
                        self.access_points(&device).await?.into_iter().find(|a| a.ssid == ssid).ok_or_else(
                            || Error::not_found(format!("no network called {ssid:?} in range")),
                        )?;
                    let mut settings: HashMap<&str, HashMap<&str, Value>> = HashMap::new();
                    settings.insert(
                        "connection",
                        HashMap::from([("id", Value::from(ssid)), ("type", Value::from("802-11-wireless"))]),
                    );
                    settings.insert(
                        "802-11-wireless",
                        HashMap::from([
                            ("ssid", Value::from(ssid.as_bytes().to_vec())),
                            ("mode", Value::from("infrastructure")),
                        ]),
                    );
                    if secure {
                        let psk =
                            password.ok_or_else(|| Error::failed(format!("{ssid:?} needs a password")))?;
                        settings.insert(
                            "802-11-wireless-security",
                            HashMap::from([("key-mgmt", Value::from("wpa-psk")), ("psk", Value::from(psk))]),
                        );
                    }
                    let ap = ObjectPath::try_from(ap.as_str()).map_err(zbus::Error::from)?;
                    let (profile, active): (OwnedObjectPath, OwnedObjectPath) =
                        nm.call("AddAndActivateConnection", &(settings, &dev, ap)).await?;
                    (active, Some(profile))
                }
            };
        if self.joined(active.as_str()).await {
            return Ok(());
        }
        // Don't keep a profile with a password that didn't work.
        if let Some(profile) = made {
            let _: Result<(), _> = self.proxy(profile.as_str(), PROFILE).await?.call("Delete", &()).await;
        }
        Err(Error::failed(format!("couldn't join {ssid:?}: wrong password, or out of range?")))
    }

    /// Wait for active connection `active` to be up: whether it came up in time.
    async fn joined(&self, active: &str) -> bool {
        let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
        loop {
            // The active connection object goes away when activation fails.
            match self.prop::<u32>(active, ACTIVE, "State").await.unwrap_or(DEACTIVATED) {
                ACTIVATED => return true,
                DEACTIVATED => return false,
                _ if tokio::time::Instant::now() > deadline => return false,
                _ => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    }

    /// Join saved network `ssid` by `band` only (or any). If the device is on it,
    /// it joins again now; if it can't, the profile is put back and joined as it was.
    /// Asked for the band it's kept to already, it joins again if it's on another.
    pub async fn set_band(&self, ssid: &str, band: Option<WifiBand>) -> Result<(), Error> {
        let profiles = self.profiles().await?;
        let profile =
            profiles.get(ssid).ok_or_else(|| Error::not_found(format!("{ssid:?} isn't a saved network")))?;
        // Asked before the change, since nothing is active once it fails.
        let networks = self.networks(false).await?;
        let on = networks.iter().find(|n| n.active && n.ssid == ssid);
        let before = match (profile.band == band, on) {
            (true, Some(on)) if strayed(on) => None, // any band: it was on another
            (true, _) => return Ok(()),
            (false, _) => profile.band,
        };
        self.write_band(&profile.path, band).await?;
        if on.is_none() {
            return Ok(());
        }
        let Err(e) = self.connect_wifi(ssid, None).await else { return Ok(()) };
        log::warn!("netd: {ssid:?} by {band:?}: {}; going back", e.message);
        self.write_band(&profile.path, before).await?;
        self.connect_wifi(ssid, None).await?;
        Err(Error::failed(format!("couldn't join {ssid:?} on that band, so it's as it was")))
    }

    /// Save `band` in the profile at `path`. An update replaces the whole profile,
    /// and reading one leaves its password out, so that's asked for and put back in.
    async fn write_band(&self, path: &str, band: Option<WifiBand>) -> Result<(), Error> {
        let profile = self.proxy(path, PROFILE).await?;
        let mut settings: Settings = profile.call("GetSettings", &()).await?;
        if let Some(security) = settings.get_mut(SECURITY_GROUP) {
            let mut secrets: Settings = profile.call("GetSecrets", &(SECURITY_GROUP,)).await?;
            security.extend(secrets.remove(SECURITY_GROUP).unwrap_or_default());
        }
        let wifi = settings.entry(WIFI_GROUP.into()).or_default();
        // A profile tied to one channel of the other band couldn't be joined.
        wifi.remove("channel");
        match band {
            Some(b) => wifi.insert("band".into(), OwnedValue::from(zbus::zvariant::Str::from(nm_band(b)))),
            None => wifi.remove("band"),
        };
        let _: () = profile.call("Update", &(settings,)).await?;
        Ok(())
    }

    pub async fn disconnect(&self) -> Result<(), Error> {
        let device = self.wifi_device().await?.ok_or_else(|| Error::unavailable("no Wi-Fi device"))?;
        let _: () = self.proxy(&device, DEVICE).await?.call("Disconnect", &()).await?;
        Ok(())
    }

    pub async fn forget(&self, ssid: &str) -> Result<(), Error> {
        let profiles = self.profiles().await?;
        let profile =
            profiles.get(ssid).ok_or_else(|| Error::not_found(format!("{ssid:?} isn't a saved network")))?;
        let _: () = self.proxy(&profile.path, PROFILE).await?.call("Delete", &()).await?;
        Ok(())
    }

    pub async fn set_wifi(&self, on: bool) -> Result<(), Error> {
        self.proxy(NM_PATH, NM)
            .await?
            .set_property("WirelessEnabled", on)
            .await
            .map_err(zbus::Error::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ap(path: &str, ssid: &str, strength: u8, mhz: u32) -> Ap {
        Ap { path: path.into(), ssid: ssid.into(), strength, secure: true, band: WifiBand::of(mhz) }
    }

    #[test]
    fn access_points_of_one_name_are_one_network_with_its_bands() {
        // As the Pi hears them: two on 2.4 GHz and one on 5 GHz, on the weakest.
        let aps = [
            ap("/1", "Home", 63, 2412),
            ap("/2", "Home", 60, 2437),
            ap("/3", "Cafe", 57, 2452),
            ap("/4", "Home", 55, 5745),
        ];
        let known =
            HashMap::from([("Home".into(), Profile { path: "/p".into(), band: Some(WifiBand::Five) })]);
        let nets = group(&aps, "/4", &known);
        assert_eq!(nets.len(), 2);
        let home = &nets[0];
        assert!(home.active && home.known, "active by an access point that isn't the strongest");
        assert_eq!(
            (home.strength, home.on_band, home.band),
            (55, Some(WifiBand::Five), Some(WifiBand::Five))
        );
        let signal = |band, strength| BandSignal { band, strength };
        assert_eq!(home.bands, [signal(WifiBand::Two, 63), signal(WifiBand::Five, 55)]);
        assert!(!nets[1].active && !nets[1].known && nets[1].on_band.is_none() && nets[1].bands.len() == 1);
        assert!(!strayed(home));
        // Moved to another access point of the name, on the band it isn't to use.
        assert!(strayed(&group(&aps, "/1", &known)[0]));
        assert!(!strayed(&group(&aps, "/1", &HashMap::new())[0]), "kept to no band");
        assert!(!strayed(&group(&aps, "/", &known)[0]), "not on it");
        // 6 GHz is listed as a network, with no band to choose.
        assert!(group(&[ap("/5", "New", 50, 5975)], "/", &known)[0].bands.is_empty());
    }
}
