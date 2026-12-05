//! `osctl bluetooth ...`: drive btd. Devices are named by address
//! (`38:C4:3A:17:C7:53`) or by name ("AirPods Pro"), matched among those btd
//! lists, whatever their case.

use std::io::Write;
use std::time::Duration;

use bus_client::Client;
use protocol::bluetooth::{BtDevice, BtKind, BtStatus, SERVICE, method};
use serde_json::{Value, json};

/// How long `scan` looks, unless `--seconds` says.
const SCAN_DEFAULT: u64 = 10;

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Bluetooth {
    Status,
    /// Print each change until interrupted.
    Watch,
    Power(bool),
    /// Look for devices for this long, print what's there, and stop.
    Scan(u64),
    /// `pair`, `connect`, `disconnect` or `forget` a device.
    Device(&'static str, String),
}

/// `osctl bluetooth SUB ARGS...`.
pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Bluetooth, String> {
    if let Some((f, _)) = flags.iter().find(|(f, _)| !(sub == "scan" && f == "seconds")) {
        return Err(format!("bluetooth {sub} has no --{f}"));
    }
    let none = |b: Bluetooth| {
        if positional.is_empty() { Ok(b) } else { Err(format!("bluetooth {sub} takes no arguments")) }
    };
    match sub {
        "status" => none(Bluetooth::Status),
        "watch" => none(Bluetooth::Watch),
        "scan" => {
            let secs = match flags.first() {
                Some((_, v)) => v.parse().map_err(|_| format!("--seconds takes a number, not {v}"))?,
                None => SCAN_DEFAULT,
            };
            none(Bluetooth::Scan(secs))
        }
        "power" => match positional {
            [on] if on == "on" => Ok(Bluetooth::Power(true)),
            [off] if off == "off" => Ok(Bluetooth::Power(false)),
            _ => Err("bluetooth power takes on or off".into()),
        },
        "pair" | "connect" | "disconnect" | "forget" => {
            let m = [method::PAIR, method::CONNECT, method::DISCONNECT, method::FORGET]
                .into_iter()
                .find(|m| *m == sub)
                .expect("listed above");
            match positional {
                [] => Err(format!("bluetooth {sub} needs a device: its address or name")),
                // A name can be given unquoted: `pair AirPods Pro`.
                words => Ok(Bluetooth::Device(m, words.join(" "))),
            }
        }
        other => Err(format!("unknown bluetooth subcommand {other}")),
    }
}

pub async fn run(bus: &Client, what: Bluetooth, out: &mut impl Write) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    let status = match what {
        Bluetooth::Status => status(bus).await?,
        Bluetooth::Watch => {
            let mut stream =
                bus.request_stream(SERVICE, method::WATCH, Value::Null).await.map_err(|e| e.to_string())?;
            while let Some(part) = stream.next().await {
                let s: BtStatus = serde_json::from_value(part.map_err(|e| e.to_string())?)
                    .map_err(|e| format!("btd answered oddly: {e}"))?;
                writeln!(out, "{}", describe(&s)).map_err(w)?;
                out.flush().map_err(w)?;
            }
            return Ok(());
        }
        Bluetooth::Power(on) => {
            call(bus, method::POWER, json!({"on": on})).await?;
            status(bus).await?
        }
        Bluetooth::Scan(secs) => {
            call(bus, method::SCAN, json!({"on": true})).await?;
            writeln!(out, "looking for {secs} s...").map_err(w)?;
            out.flush().map_err(w)?;
            tokio::time::sleep(Duration::from_secs(secs)).await;
            // What was found stays listed after the scan stops.
            call(bus, method::SCAN, json!({"on": false})).await?;
            status(bus).await?
        }
        Bluetooth::Device(m, target) => {
            let address = resolve(&status(bus).await?.devices, &target)?;
            call(bus, m, json!({"address": address})).await?;
            status(bus).await?
        }
    };
    writeln!(out, "{}", describe(&status)).map_err(w)?;
    Ok(())
}

async fn status(bus: &Client) -> Result<BtStatus, String> {
    let v = call(bus, method::STATUS, Value::Null).await?;
    serde_json::from_value(v).map_err(|e| format!("btd answered oddly: {e}"))
}

async fn call(bus: &Client, m: &str, params: Value) -> Result<Value, String> {
    bus.request(SERVICE, m, params).await.map_err(|e| e.to_string())
}

/// The address of the device `target` names: an address, or a name.
pub fn resolve(devices: &[BtDevice], target: &str) -> Result<String, String> {
    let is_address = target.len() == 17
        && target.split(':').all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
    if is_address {
        return Ok(target.to_ascii_uppercase());
    }
    let named: Vec<&BtDevice> = devices.iter().filter(|d| d.name.eq_ignore_ascii_case(target)).collect();
    match named.as_slice() {
        [d] => Ok(d.address.clone()),
        [] => Err(format!("no device called {target:?}: paired, or found by `osctl bluetooth scan`")),
        _ => Err(format!(
            "{} devices are called {target:?}; give an address: {}",
            named.len(),
            named.iter().map(|d| d.address.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The adapter's state, then a line per device.
pub fn describe(s: &BtStatus) -> String {
    if !s.present {
        return "no Bluetooth".into();
    }
    let mut out = String::from(if s.powered { "on" } else { "off" });
    if s.scanning {
        out += ", scanning";
    }
    for d in &s.devices {
        let kind = match d.kind {
            BtKind::Audio => "audio",
            BtKind::Input => "input",
            BtKind::Phone => "phone",
            BtKind::Computer => "computer",
            BtKind::Other => "other",
        };
        let state = match (d.paired, d.connected, d.audio) {
            (_, true, true) => "connected, a sound output",
            (_, true, false) => "connected",
            (true, false, _) => "paired",
            (false, ..) => "nearby",
        };
        out += &format!("\n  {}  ({}, {kind})  {state}", d.name, d.address);
    }
    if s.devices.is_empty() {
        out += "\n  no devices: pair one after `osctl bluetooth scan`";
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    fn dev(address: &str, name: &str) -> BtDevice {
        BtDevice {
            address: address.into(),
            name: name.into(),
            kind: BtKind::Audio,
            paired: true,
            connected: true,
            audio: true,
        }
    }

    #[test]
    fn bluetooth_commands_parse() {
        assert_eq!(parse("status", &[], &[]), Ok(Bluetooth::Status));
        assert_eq!(parse("scan", &[], &[]), Ok(Bluetooth::Scan(10)));
        assert_eq!(parse("scan", &[], &[("seconds".into(), "20".into())]), Ok(Bluetooth::Scan(20)));
        assert!(parse("scan", &[], &[("seconds".into(), "soon".into())]).is_err());
        assert!(parse("status", &[], &[("seconds".into(), "2".into())]).is_err());
        assert_eq!(parse("power", &strings(&["off"]), &[]), Ok(Bluetooth::Power(false)));
        assert!(parse("power", &strings(&["maybe"]), &[]).is_err());
        assert_eq!(
            parse("pair", &strings(&["AirPods", "Pro"]), &[]),
            Ok(Bluetooth::Device(method::PAIR, "AirPods Pro".into()))
        );
        assert!(parse("forget", &[], &[]).is_err());
        assert!(parse("status", &strings(&["x"]), &[]).is_err());
        assert!(parse("dance", &[], &[]).is_err());
    }

    #[test]
    fn devices_are_named_by_address_or_by_name() {
        let devices = [
            dev("38:C4:3A:17:C7:53", "AirPods Pro"),
            dev("AC:80:0A:11:22:33", "Buds"),
            dev("AC:80:0A:11:22:34", "Buds"),
        ];
        assert_eq!(resolve(&devices, "38:c4:3a:17:c7:53"), Ok("38:C4:3A:17:C7:53".into()));
        assert_eq!(resolve(&devices, "airpods pro"), Ok("38:C4:3A:17:C7:53".into()));
        assert!(resolve(&devices, "Nope").unwrap_err().contains("no device"));
        assert!(resolve(&devices, "Buds").unwrap_err().contains("AC:80:0A:11:22:33, AC:80:0A:11:22:34"));
    }

    #[test]
    fn describes_the_adapter_and_each_device() {
        let s = BtStatus {
            present: true,
            powered: true,
            scanning: true,
            devices: vec![dev("38:C4:3A:17:C7:53", "AirPods Pro")],
        };
        assert_eq!(
            describe(&s),
            "on, scanning\n  AirPods Pro  (38:C4:3A:17:C7:53, audio)  connected, a sound output"
        );
        let none = BtStatus { present: false, powered: false, scanning: false, devices: vec![] };
        assert_eq!(describe(&none), "no Bluetooth");
    }
}
