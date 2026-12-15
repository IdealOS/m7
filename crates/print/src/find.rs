//! Finding printers: AirPrint and IPP Everywhere printers advertise themselves over
//! Bonjour, with what they can do in a TXT record (Apple's Bonjour Printing
//! Specification, and PWG 5100.14). What one advertises is a summary, for a list to
//! choose from; what it takes exactly is asked of it ([`crate::client`]).

use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

use mdns::browse::{Browse, Found, IPP, IPPS, browse};

use crate::printer::PWG_RASTER;

/// The path to print to, for a printer that doesn't say.
const PATH: &str = "ipp/print";
const PORT: u16 = 631;

/// A printer on the network, as it advertises itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advert {
    /// The name it shows: "Brother HL-L2350DW series".
    pub name: String,
    /// Where to print to: `ipp://HOST/ipp/print`, or `ipps://` if that's all it offers.
    pub uri: String,
    /// The same printer keeps its UUID when its name or address changes.
    pub uuid: Option<String>,
    /// Its make and model, if it says.
    pub model: Option<String>,
    /// Where it is, as its owner put it: "Upstairs".
    pub place: Option<String>,
    /// The formats it takes.
    pub formats: Vec<String>,
    /// Whether it prints in colour, and on both sides, if it says.
    pub color: Option<bool>,
    pub duplex: Option<bool>,
}

impl Advert {
    /// Whether it can be printed to from here: it takes PWG raster, over `ipp://`.
    pub fn usable(&self) -> bool {
        self.uri.starts_with("ipp://") && self.formats.iter().any(|f| f == PWG_RASTER)
    }
}

/// Ask the network for printers, listening for `wait` and a little longer if answers
/// leave things out. Blocks.
pub fn find(wait: Duration) -> io::Result<Vec<Advert>> {
    Ok(adverts(browse(Browse { services: &[IPP, IPPS], txt: true, wait })?))
}

/// The printers among what was found, each once, though most advertise both
/// `_ipp._tcp` and `_ipps._tcp`.
fn adverts(found: Vec<Found>) -> Vec<Advert> {
    // Plain IPP first, so that's the address kept.
    let (plain, secure): (Vec<_>, Vec<_>) = found.into_iter().partition(|f| f.service == IPP);
    let mut out: Vec<(String, Advert)> = Vec::new();
    for f in plain.into_iter().chain(secure) {
        let Some(advert) = advert(&f) else { continue };
        let host = f.host.to_ascii_lowercase();
        // One computer can share several printers; and only a printer's own host may
        // say it's that printer, or any device could take another's place.
        let same = |(h, a): &(String, Advert)| {
            *h == host && (a.name == advert.name || (a.uuid.is_some() && a.uuid == advert.uuid))
        };
        if !out.iter().any(same) {
            out.push((host, advert));
        }
    }
    let mut out: Vec<Advert> = out.into_iter().map(|(_, a)| a).collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn advert(f: &Found) -> Option<Advert> {
    // Port 0 says it offers the service's name, but not the service.
    if f.port == 0 {
        return None;
    }
    let scheme = if f.service == IPP { "ipp" } else { "ipps" };
    let host_name = f.host.trim_end_matches('.');
    let is_name = !host_name.is_empty()
        && host_name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
    let host = if is_name { host_name.to_owned() } else { f.address?.to_string() };
    let port = if f.port == PORT { String::new() } else { format!(":{}", f.port) };
    let says = |key: &str| said(&f.txt, key);
    // Put into an address, so only what a path may hold.
    let path = says("rp").map(|p| p.trim_start_matches('/').to_owned()).filter(|p| {
        !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~/%+=:@,".contains(&b))
    });
    let yes = |key: &str| match says(key)?.as_str() {
        "T" => Some(true),
        "F" => Some(false),
        _ => None, // "U": it doesn't know
    };
    Some(Advert {
        name: clean(&f.name),
        uri: format!("{scheme}://{host}{port}/{}", path.as_deref().unwrap_or(PATH)),
        uuid: says("uuid").map(|u| u.trim_start_matches("urn:uuid:").to_ascii_lowercase()),
        model: says("ty"),
        place: says("note"),
        formats: says("pdl")
            .map(|p| p.split(',').map(|f| f.trim().to_ascii_lowercase()).filter(|f| !f.is_empty()).collect())
            .unwrap_or_default(),
        color: yes("color"),
        duplex: yes("duplex"),
    })
}

/// What a TXT record has for `key`, unless it's empty.
fn said(txt: &BTreeMap<String, String>, key: &str) -> Option<String> {
    txt.get(key).map(|v| clean(v)).filter(|v| !v.is_empty())
}

/// Shown to people: nothing that could steer a terminal.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str, service: &str, host: &str, txt: &[(&str, &str)]) -> Found {
        Found {
            name: name.into(),
            service: service.into(),
            host: host.into(),
            port: 631,
            address: Some([10, 0, 0, 9].into()),
            txt: txt.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    /// As a Brother HL-L2350DW answers, less what isn't read.
    const MONO: &[(&str, &str)] = &[
        ("rp", "ipp/print"),
        ("note", ""),
        ("ty", "Brother HL-L2350DW series"),
        ("pdl", "application/octet-stream,image/urf,image/pwg-raster"),
        ("color", "F"),
        ("duplex", "T"),
        ("uuid", "e3248000-80ce-11db-8000-105bad4bacb7"),
    ];

    #[test]
    fn a_printer_says_where_it_is_and_what_it_can_do() {
        let a = adverts(vec![found("Laser", IPP, "BRW1.local", MONO)]).remove(0);
        assert_eq!((a.name.as_str(), a.uri.as_str()), ("Laser", "ipp://BRW1.local/ipp/print"));
        assert_eq!(a.model.as_deref(), Some("Brother HL-L2350DW series"));
        assert_eq!((a.place.as_deref(), a.color, a.duplex), (None, Some(false), Some(true)));
        assert_eq!(a.formats, ["application/octet-stream", "image/urf", "image/pwg-raster"]);
        assert!(a.usable());
    }

    #[test]
    fn a_printer_that_advertises_twice_is_listed_once() {
        let uuid = &[("uuid", "1")][..];
        let list = adverts(vec![
            found("A", IPPS, "a.local", MONO),
            found("A", IPP, "A.local", MONO),
            // Renamed for one service, but the same printer.
            found("B", IPP, "b.local", uuid),
            found("B secure", IPPS, "b.local", uuid),
            // Two printers one computer shares.
            found("C1", IPP, "mac.local", &[]),
            found("C2", IPP, "mac.local", &[]),
            // Another device with B's UUID isn't B.
            found("D", IPP, "d.local", uuid),
            found("E", IPPS, "e.local", MONO),
        ]);
        let names: Vec<&str> = list.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C1", "C2", "D", "E"]);
        assert_eq!(list[0].uri, "ipp://A.local/ipp/print", "plain IPP is the one kept");
        assert_eq!(list[5].uri, "ipps://e.local/ipp/print");
        assert!(!list[5].usable() && !list[2].usable());
    }

    #[test]
    fn what_a_printer_says_cant_bend_its_address() {
        let uri = |host: &str, rp: &str| {
            adverts(vec![found("P", IPP, host, &[("rp", rp)])]).first().map(|a| a.uri.clone())
        };
        assert_eq!(uri("p.local", "/printers/Laser_2").unwrap(), "ipp://p.local/printers/Laser_2");
        for bad in ["", "/", "a b", "x?y", "x#y", "a\nb c", "\u{e9}"] {
            assert_eq!(uri("p.local", bad).unwrap(), "ipp://p.local/ipp/print", "{bad:?}");
        }
        for bad in ["", "evil.com/x", "a@b", "a:1", "a b"] {
            assert_eq!(uri(bad, "ipp/print").unwrap(), "ipp://10.0.0.9/ipp/print", "{bad:?}");
        }
        let mut nowhere = found("P", IPP, "a b", &[]);
        nowhere.address = None;
        let mut no_port = found("P", IPP, "p.local", &[]);
        no_port.port = 0;
        assert!(adverts(vec![nowhere, no_port]).is_empty());
        let mut other = found("\u{1b}[31mP\n", IPP, "p.local", &[("color", "U")]);
        other.port = 8631;
        let a = adverts(vec![other]).remove(0);
        assert_eq!((a.name.as_str(), a.color), ("[31mP", None));
        assert_eq!(a.uri, "ipp://p.local:8631/ipp/print");
    }
}
