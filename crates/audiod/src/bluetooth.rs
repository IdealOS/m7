//! Connected Bluetooth headsets as sound outputs, by name.
//!
//! bluez-alsa makes a connected headset an ALSA device (`bluealsa:DEV=…`), but
//! not one in ALSA's device list, and cpal can open only what's listed. So for
//! each connected headset audiod writes a named PCM, described by the
//! headset's name, to [`CONF`]: a file in a directory ALSA loads, linked from
//! `/var/lib/alsa/conf.d` by the image. cpal then lists "AirPods Pro" beside
//! the sound cards, with an id ([`id`]) that names that headset.
//!
//! The list is refreshed ([`refresh`]) whenever outputs are listed or opened,
//! and every few seconds to notice a headset connecting ([`crate::auto`]).
//! Headsets come from bluez-alsa over D-Bus (its A2DP playback PCMs), names
//! from BlueZ. Elsewhere than Linux, and with no bluez-alsa, there are none.

/// Where the PCMs are written. `/var/lib/alsa/conf.d` links to its directory.
pub const CONF: &str = "/run/audiod/alsa/bluetooth.conf";

/// The start of every headset's output id.
pub const PREFIX: &str = "bluetooth_";

/// A connected headset that can play.
#[derive(Debug, Clone, PartialEq)]
pub struct Headset {
    /// Its Bluetooth address, `38:C4:3A:17:C7:53`.
    pub address: String,
    /// The name to show, BlueZ's alias for it ("AirPods Pro").
    pub name: String,
}

/// The output id for the headset at `address`: `bluetooth_38C43A17C753`.
/// ALSA PCM names can't hold the address's colons.
pub fn id(address: &str) -> String {
    format!("{PREFIX}{}", address.replace(':', "").to_ascii_uppercase())
}

/// Whether the output `id` is a Bluetooth headset's.
pub fn is_headset(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// The ALSA configuration giving each of `headsets` a listed PCM.
pub fn config(headsets: &[Headset]) -> String {
    let mut out = String::from("# Written by audiod: a sound output for each connected Bluetooth headset.\n");
    for h in headsets {
        out += &format!(
            "pcm.{} {{\n\ttype plug\n\tslave.pcm \"bluealsa:DEV={},PROFILE=a2dp\"\n\thint {{\n\t\tshow on\n\t\tdescription \"{}\"\n\t}}\n}}\n",
            id(&h.address),
            h.address,
            quoted(&h.name),
        );
    }
    out
}

/// `s` for the inside of an ALSA config string.
fn quoted(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .flat_map(|c| match c {
            '"' | '\\' => vec!['\\', c],
            _ => vec![c],
        })
        .collect()
}

/// The address in a BlueZ device's object path:
/// `/org/bluez/hci0/dev_38_C4_3A_17_C7_53` → `38:C4:3A:17:C7:53`.
pub fn address(path: &str) -> Option<String> {
    let hex = path.rsplit('/').next()?.strip_prefix("dev_")?;
    let parts: Vec<&str> = hex.split('_').collect();
    let ok =
        parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
    ok.then(|| parts.join(":").to_ascii_uppercase())
}

/// Whether a bluez-alsa PCM with these `Transport` and `Mode` properties is
/// one to play to: A2DP (music, not a call's HFP/HSP), with the headset the
/// sink.
pub fn plays(transport: &str, mode: &str) -> bool {
    transport.starts_with("A2DP") && mode == "sink"
}

/// Make [`CONF`] list the headsets connected now, and return their output
/// ids, or `None` if the system bus didn't answer in time (so it isn't known).
/// Failures are logged and leave it as it was. `bus` is the connection to the
/// system bus, kept by the caller from one refresh to the next.
pub async fn refresh(bus: &mut Bus) -> Option<Vec<String>> {
    #[cfg(target_os = "linux")]
    return linux::refresh(&mut bus.conn, &mut bus.heard)
        .await
        .map(|h| h.iter().map(|h| id(&h.address)).collect());
    #[cfg(not(target_os = "linux"))]
    {
        let _ = bus;
        Some(Vec::new())
    }
}

/// A connection to the system bus, made by the first [`refresh`] and kept for
/// the next ones (audiod looks every few seconds). Its owner keeps it: a
/// connection works only while the tokio runtime that made it runs.
#[derive(Default)]
pub struct Bus {
    #[cfg(target_os = "linux")]
    conn: Option<zbus::Connection>,
    /// The connected headsets (by address) whose own volume has been seen to,
    /// once each time they connect: see [`audible`].
    #[cfg(target_os = "linux")]
    heard: std::collections::HashSet<String>,
}

/// A headset's own volume (AVRCP's, 0 to 127) below which it counts as silent.
const SILENT: u16 = 8;

/// The volume a silent headset is given: half.
const HALF: u16 = 64;

/// What to set a newly connected headset's own volume to, if anything.
///
/// A headset has a volume of its own, apart from audiod's, and plays nothing
/// at 0 however loud the sound sent to it. AirPods start a connection there:
/// they wait for the player to say a volume, and nothing here did, so music
/// "played" to them in silence. A headset found silent as it connects is set
/// to half; one that says a volume keeps it, and so does one turned down later.
pub fn audible(volume: u16) -> Option<u16> {
    (volume < SILENT).then_some(HALF)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::{HashMap, HashSet};
    use std::time::Duration;

    use zbus::{OwnedObjectPath, OwnedVariant};

    use super::{CONF, Headset, address, audible, config, plays};

    /// Longest a look at the headsets may take: audiod answers nothing meanwhile.
    const PATIENCE: Duration = Duration::from_secs(1);

    pub async fn refresh(
        conn: &mut Option<zbus::Connection>,
        heard: &mut HashSet<String>,
    ) -> Option<Vec<Headset>> {
        let headsets = match tokio::time::timeout(PATIENCE, connected(conn)).await {
            Ok(Ok(h)) => h,
            // No bluez-alsa (or no system bus): no headsets.
            Ok(Err(e)) => {
                log::debug!("audiod: no Bluetooth headsets: {e}");
                // bluez-alsa not running is an answer; a broken connection isn't.
                if matches!(e, zbus::Error::InputOutput(_)) {
                    *conn = None;
                }
                Vec::new()
            }
            Err(_) => {
                log::warn!("audiod: the system bus didn't answer about Bluetooth headsets");
                *conn = None;
                return None;
            }
        };
        if let Err(e) = write(&headsets) {
            log::debug!("audiod: can't write {CONF}: {e}");
        }
        // One that went is looked at again when it's back.
        heard.retain(|a| headsets.iter().any(|h| &h.address == a));
        if let Some(conn) = conn.as_ref()
            && headsets.iter().any(|h| !heard.contains(&h.address))
        {
            match tokio::time::timeout(PATIENCE, make_audible(conn, &headsets, heard)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => log::debug!("audiod: can't see to a headset's volume: {e}"),
                Err(_) => log::warn!("audiod: the system bus didn't answer about a headset's volume"),
            }
        }
        Some(headsets)
    }

    /// Give each of `headsets` not yet in `heard` a volume if it has none (see
    /// [`audible`]), and note it. One whose sound stream BlueZ doesn't show
    /// yet, or shows without a volume, is left for the next look.
    async fn make_audible(
        conn: &zbus::Connection,
        headsets: &[Headset],
        heard: &mut HashSet<String>,
    ) -> zbus::Result<()> {
        let manager = zbus::Proxy::new(conn, "org.bluez", "/", "org.freedesktop.DBus.ObjectManager").await?;
        let objects: HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedVariant>>> =
            manager.call("GetManagedObjects", &()).await?;
        for (path, mut interfaces) in objects {
            let Some(mut props) = interfaces.remove("org.bluez.MediaTransport1") else { continue };
            let Some(device) = props.remove("Device").and_then(|v| OwnedObjectPath::try_from(v).ok()) else {
                continue;
            };
            let Some(headset) =
                headsets.iter().find(|h| address(device.as_str()).as_ref() == Some(&h.address))
            else {
                continue;
            };
            let Some(volume) = props.remove("Volume").and_then(|v| u16::try_from(v).ok()) else { continue };
            if heard.contains(&headset.address) {
                continue;
            }
            if let Some(to) = audible(volume) {
                let transport =
                    zbus::Proxy::new(conn, "org.bluez", path.as_str(), "org.bluez.MediaTransport1").await?;
                transport.set_property("Volume", to).await?;
                log::info!("audiod: {} was at volume {volume} of 127; set to {to}", headset.name);
            } else {
                log::info!("audiod: {} is at volume {volume} of 127", headset.name);
            }
            heard.insert(headset.address.clone());
        }
        Ok(())
    }

    async fn connected(kept: &mut Option<zbus::Connection>) -> zbus::Result<Vec<Headset>> {
        let conn = match kept {
            Some(c) => c.clone(),
            None => kept.insert(zbus::Connection::system().await?).clone(),
        };
        // bluez-alsa 4 makes each PCM an object (org.bluealsa.PCM1) under its
        // object manager.
        let manager =
            zbus::Proxy::new(&conn, "org.bluealsa", "/org/bluealsa", "org.freedesktop.DBus.ObjectManager")
                .await?;
        let objects: HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedVariant>>> =
            manager.call("GetManagedObjects", &()).await?;
        let mut headsets = Vec::new();
        for (_, mut interfaces) in objects {
            let Some(mut props) = interfaces.remove("org.bluealsa.PCM1") else { continue };
            let text = |v: Option<OwnedVariant>| v.and_then(|v| String::try_from(v).ok()).unwrap_or_default();
            let (transport, mode) = (text(props.remove("Transport")), text(props.remove("Mode")));
            let Some(device) = props.remove("Device").and_then(|v| OwnedObjectPath::try_from(v).ok()) else {
                continue;
            };
            let Some(address) = address(device.as_str()) else { continue };
            if !plays(&transport, &mode) || headsets.iter().any(|h: &Headset| h.address == address) {
                continue;
            }
            let bluez = zbus::Proxy::new(&conn, "org.bluez", device.as_str(), "org.bluez.Device1").await?;
            let name = bluez.get_property::<String>("Alias").await.unwrap_or_else(|_| address.clone());
            headsets.push(Headset { address, name });
        }
        headsets.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(headsets)
    }

    /// Write [`CONF`] for `headsets` (removing it for none), and have ALSA
    /// read its configuration again if that changed it.
    fn write(headsets: &[Headset]) -> std::io::Result<()> {
        let path = std::path::Path::new(CONF);
        let want = (!headsets.is_empty()).then(|| config(headsets));
        if std::fs::read_to_string(path).ok() == want {
            return Ok(());
        }
        match &want {
            Some(text) => {
                std::fs::create_dir_all(path.parent().expect("CONF is in a directory"))?;
                let tmp = path.with_extension("tmp");
                std::fs::write(&tmp, text)?;
                std::fs::rename(&tmp, path)?;
            }
            None => std::fs::remove_file(path)?,
        }
        // ALSA keeps its configuration once read; this drops it, so the next
        // device list reads it afresh. Streams already open keep theirs.
        if let Err(e) = alsa::config::update_free_global() {
            log::warn!("audiod: ALSA didn't reload its configuration: {e}");
        }
        log::info!("audiod: Bluetooth headsets: {:?}", headsets.iter().map(|h| &h.name).collect::<Vec<_>>());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_headsets_id_is_its_address_without_colons() {
        assert_eq!(id("38:c4:3a:17:C7:53"), "bluetooth_38C43A17C753");
        assert!(is_headset("bluetooth_38C43A17C753"));
        assert!(!is_headset("sysdefault:CARD=Headphones"));
    }

    #[test]
    fn writes_a_listed_pcm_for_each_headset_by_name() {
        let text = config(&[Headset { address: "38:C4:3A:17:C7:53".into(), name: "AirPods Pro".into() }]);
        assert!(text.contains("pcm.bluetooth_38C43A17C753 {"), "{text}");
        assert!(text.contains("slave.pcm \"bluealsa:DEV=38:C4:3A:17:C7:53,PROFILE=a2dp\""), "{text}");
        assert!(text.contains("show on"), "{text}");
        assert!(text.contains("description \"AirPods Pro\""), "{text}");
    }

    #[test]
    fn a_name_cant_break_out_of_its_string() {
        let text =
            config(&[Headset { address: "00:11:22:33:44:55".into(), name: "Josh's \"Buds\"\\\n}".into() }]);
        assert!(text.contains(r#"description "Josh's \"Buds\"\\}""#), "{text}");
    }

    #[test]
    fn a_headset_that_connects_silent_is_set_to_half() {
        // AirPods, as they connect: 0.
        assert_eq!(audible(0), Some(64));
        assert_eq!(audible(7), Some(64));
        // One that says a volume keeps it, quiet or loud.
        assert_eq!(audible(8), None);
        assert_eq!(audible(45), None);
        assert_eq!(audible(127), None);
    }

    #[test]
    fn no_headsets_no_pcms() {
        assert!(!config(&[]).contains("pcm."));
    }

    #[test]
    fn reads_the_address_from_a_bluez_device_path() {
        assert_eq!(address("/org/bluez/hci0/dev_38_C4_3A_17_C7_53").as_deref(), Some("38:C4:3A:17:C7:53"));
        assert_eq!(address("/org/bluez/hci0"), None);
        assert_eq!(address("/org/bluez/hci0/dev_38_C4"), None);
        assert_eq!(address("/org/bluez/hci0/dev_zz_C4_3A_17_C7_53"), None);
    }

    #[test]
    fn plays_to_a2dp_sinks_only() {
        assert!(plays("A2DP-source", "sink"));
        assert!(!plays("A2DP-source", "source"));
        assert!(!plays("HFP-AG", "sink"));
    }
}
