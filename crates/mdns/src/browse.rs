//! Finding what's offered on the local network: Bonjour, that is multicast DNS (RFC
//! 6762) asking who serves `_smb._tcp.local`, say (DNS-SD, RFC 6763). macOS, NAS
//! boxes, printers and Linux with Avahi answer.
//!
//! The query goes from an ordinary port, so responders answer it straight back
//! ("legacy unicast", RFC 6762 §6.7) and a service needn't share port 5353 with a
//! responder of its own. An answer names each instance (PTR), where it is (SRV: a
//! host name and port), that host's IPv4 address (A) and what it says about itself
//! (TXT); whatever an answer leaves out is asked for in a second round. What's
//! heard is untrusted, so there are limits on everything kept.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use crate::GROUP;
use crate::dns::{Data, Record, TYPE_A, TYPE_PTR, TYPE_SRV, TYPE_TXT, query, records};

/// The service computers sharing files over SMB advertise.
pub const SMB: &str = "_smb._tcp.local";
/// The services printers advertise: IPP, and IPP over TLS.
pub const IPP: &str = "_ipp._tcp.local";
pub const IPPS: &str = "_ipps._tcp.local";

/// The most instances kept.
const MAX_INSTANCES: usize = 64;
/// The most of each other kind of record kept.
const MAX_KEPT: usize = 256;

/// What to look for.
#[derive(Debug, Clone, Copy)]
pub struct Browse<'a> {
    /// Service types, lowercase: [`SMB`].
    pub services: &'a [&'a str],
    /// Whether to ask for TXT records that answers leave out.
    pub txt: bool,
    /// How long to listen before asking for what's missing.
    pub wait: Duration,
}

/// Something offering a service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The name it shows: "Joshua's MacBook Air".
    pub name: String,
    /// Which of the services asked for it offers.
    pub service: String,
    /// Its host name: "Joshuas-MacBook-Air.local".
    pub host: String,
    pub port: u16,
    /// Its IPv4 address, if one was given.
    pub address: Option<Ipv4Addr>,
    /// What its TXT record says, by lowercase key.
    pub txt: BTreeMap<String, String>,
}

/// What everything heard so far says.
struct Heard<'a> {
    ask: Browse<'a>,
    /// Instance names (lowercase), and their own spelling without the service.
    instances: BTreeMap<String, Instance>,
    srv: HashMap<String, (u16, String)>,
    txt: HashMap<String, BTreeMap<String, String>>,
    a: HashMap<String, Ipv4Addr>,
}

struct Instance {
    /// In full, as sent: "nas._smb._tcp.local".
    full: String,
    name: String,
    service: String,
}

/// Keep `value`, unless there are too many already.
fn keep<V>(kept: &mut HashMap<String, V>, name: String, value: V) {
    if kept.len() < MAX_KEPT || kept.contains_key(&name) {
        kept.insert(name, value);
    }
}

impl<'a> Heard<'a> {
    fn new(ask: Browse<'a>) -> Heard<'a> {
        Heard { ask, instances: BTreeMap::new(), srv: HashMap::new(), txt: HashMap::new(), a: HashMap::new() }
    }

    fn add(&mut self, records: Vec<Record>) {
        for r in records {
            if r.ttl == 0 {
                continue; // it's leaving
            }
            match r.data {
                Data::Ptr(full) if self.ask.services.contains(&r.name.as_str()) => {
                    let key = full.to_ascii_lowercase();
                    // An instance of another service than it's listed under is nonsense.
                    let Some(name) = key.strip_suffix(&r.name).and_then(|n| n.strip_suffix('.')) else {
                        continue;
                    };
                    if !name.is_empty() && self.instances.len() < MAX_INSTANCES {
                        let name = full[..name.len()].to_owned();
                        self.instances.insert(key, Instance { full, name, service: r.name });
                    }
                }
                Data::Srv { port, target } => keep(&mut self.srv, r.name, (port, target)),
                Data::Txt(pairs) => keep(&mut self.txt, r.name, pairs.into_iter().collect()),
                Data::A(ip) => keep(&mut self.a, r.name, ip),
                _ => {}
            }
        }
    }

    /// The questions still open: an instance's SRV and TXT, a host's A.
    fn missing(&self) -> Vec<(String, u16)> {
        let mut out = Vec::new();
        for (key, instance) in &self.instances {
            match self.srv.get(key) {
                None => out.push((instance.full.clone(), TYPE_SRV)),
                Some((_, host)) if !self.a.contains_key(&host.to_ascii_lowercase()) => {
                    out.push((host.clone(), TYPE_A))
                }
                Some(_) => {}
            }
            if self.ask.txt && !self.txt.contains_key(key) {
                out.push((instance.full.clone(), TYPE_TXT));
            }
        }
        out
    }

    fn found(&self) -> Vec<Found> {
        let mut out: Vec<Found> = self
            .instances
            .iter()
            .filter_map(|(key, instance)| {
                let (port, host) = self.srv.get(key)?;
                Some(Found {
                    name: instance.name.chars().take(100).collect(),
                    service: instance.service.clone(),
                    host: host.chars().take(255).collect(),
                    port: *port,
                    address: self.a.get(&host.to_ascii_lowercase()).copied(),
                    txt: self.txt.get(key).cloned().unwrap_or_default(),
                })
            })
            .collect();
        out.sort_by_key(|a| a.name.to_lowercase());
        out
    }
}

/// Ask the local network who offers `what`: listen for its `wait`, then ask for
/// what's missing and listen a little longer. Blocks for at least the `wait`.
pub fn browse(what: Browse) -> io::Result<Vec<Found>> {
    browse_at(what, SocketAddr::V4(GROUP))
}

/// As [`browse`], but asking `to`.
///
/// The question goes out three times in the first `wait` (at the start, a
/// quarter and half way in), as RFC 6762 §5.2 has queriers repeat: multicast over
/// Wi-Fi gets no link-layer retries, and a Pi's first packet after a quiet spell
/// was seen lost. Answers to the repeats are the same records, which `Heard`
/// keeps once.
pub fn browse_at(what: Browse, to: SocketAddr) -> io::Result<Vec<Found>> {
    let wait = what.wait;
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_multicast_ttl_v4(255)?;
    let mut heard = Heard::new(what);
    let mut id: u16 = (std::process::id() as u16).wrapping_mul(31);
    let mut ask = |questions: &[(String, u16)]| -> io::Result<()> {
        for (name, rtype) in questions {
            id = id.wrapping_add(1);
            socket.send_to(&query(id, name, *rtype), to)?;
        }
        Ok(())
    };
    let browse: Vec<(String, u16)> = what.services.iter().map(|s| ((*s).to_owned(), TYPE_PTR)).collect();
    ask(&browse)?;
    let start = Instant::now();
    let mut repeats = vec![start + wait / 2, start + wait / 4];
    let mut buf = vec![0u8; 9000];
    for round in 0..3 {
        let until = Instant::now() + if round == 0 { wait } else { wait / 3 };
        loop {
            let now = Instant::now();
            if repeats.last().is_some_and(|&at| at <= now) {
                repeats.pop();
                ask(&browse)?;
                continue;
            }
            let next = repeats.last().map_or(until, |&at| at.min(until));
            let left = next.saturating_duration_since(now);
            if left.is_zero() {
                break;
            }
            // A timeout under a microsecond would round to none at all.
            socket.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
            match socket.recv_from(&mut buf) {
                Ok((n, _)) => {
                    if let Some(r) = records(&buf[..n]) {
                        heard.add(r);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        let missing = heard.missing();
        if missing.is_empty() {
            break;
        }
        ask(&missing)?;
    }
    Ok(heard.found())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::made::{name, record, response, txt};

    fn heard<'a>(services: &'a [&'a str], txt: bool) -> Heard<'a> {
        Heard::new(Browse { services, txt, wait: Duration::ZERO })
    }

    #[test]
    fn an_answer_with_its_srv_and_address_names_a_computer() {
        // As macOS answers: the PTR, then SRV and A as additional records, with
        // compression (the SRV's owner points at the PTR's target).
        let instance = name("Joshua’s MacBook Air._smb._tcp.local");
        let mut body = record(&name(SMB), TYPE_PTR, &instance);
        let instance_at = 12 + name(SMB).len() + 10; // where the PTR's rdata starts
        let host = name("Joshuas-MacBook-Air.local");
        let mut srv = vec![0, 0, 0, 0, 0x01, 0xBD]; // priority, weight, port 445
        srv.extend_from_slice(&host);
        body.extend(record(&[0xC0, instance_at as u8], TYPE_SRV, &srv));
        let host_at = body.len() - host.len() + 12;
        body.extend(record(&[0xC0, host_at as u8], TYPE_A, &[192, 168, 86, 20]));
        let p = response(1, 2, &body);
        let mut h = heard(&[SMB], false);
        h.add(records(&p).unwrap());
        assert_eq!(
            h.found(),
            [Found {
                name: "Joshua’s MacBook Air".into(),
                service: SMB.into(),
                host: "Joshuas-MacBook-Air.local".into(),
                port: 445,
                address: Some(Ipv4Addr::new(192, 168, 86, 20)),
                txt: BTreeMap::new(),
            }]
        );
    }

    #[test]
    fn what_an_answer_leaves_out_is_asked_for_and_joined_up() {
        let ptr = response(1, 0, &record(&name(SMB), TYPE_PTR, &name("nas._smb._tcp.local")));
        let mut h = heard(&[SMB], false);
        h.add(records(&ptr).unwrap());
        assert_eq!(h.missing(), [("nas._smb._tcp.local".to_string(), TYPE_SRV)]);
        let mut srv = vec![0, 0, 0, 0, 0x01, 0xBD];
        srv.extend_from_slice(&name("nas.local"));
        h.add(records(&response(1, 0, &record(&name("nas._smb._tcp.local"), TYPE_SRV, &srv))).unwrap());
        assert_eq!(h.missing(), [("nas.local".to_string(), TYPE_A)]);
        assert_eq!(h.found()[0].address, None, "found, but no address yet");
        h.add(records(&response(1, 0, &record(&name("NAS.local"), TYPE_A, &[10, 0, 0, 9]))).unwrap());
        assert!(h.missing().is_empty());
        assert_eq!(h.found()[0].address, Some(Ipv4Addr::new(10, 0, 0, 9)), "names match in any case");
    }

    #[test]
    fn txt_is_asked_for_only_if_wanted_and_missing() {
        let of = |service: &str| name(&format!("Laser 2.0.{service}"));
        let ptr = |service: &str| records(&response(1, 0, &record(&name(service), TYPE_PTR, &of(service))));
        let mut h = heard(&[IPP, IPPS], true);
        h.add(ptr(IPP).unwrap());
        h.add(ptr(SMB).unwrap());
        let asked = format!("Laser 2.0.{IPP}");
        assert_eq!(
            h.missing(),
            [(asked.clone(), TYPE_SRV), (asked, TYPE_TXT)],
            "not SMB: it wasn't asked for"
        );
        let mut body = record(&of(IPP), TYPE_TXT, &txt(&["rp=ipp/print"]));
        body.extend(record(&of(IPP), TYPE_SRV, &[vec![0, 0, 0, 0, 2, 0x77], name("laser.local")].concat()));
        body.extend(record(&name("laser.local"), TYPE_A, &[10, 0, 0, 9]));
        h.add(records(&response(3, 0, &body)).unwrap());
        assert!(h.missing().is_empty());
        let found = h.found();
        assert_eq!(
            (found[0].name.as_str(), found[0].service.as_str(), found[0].port),
            ("Laser 2.0", IPP, 631)
        );
        assert_eq!(found[0].txt["rp"], "ipp/print");
    }

    #[test]
    fn what_is_kept_is_limited_and_must_make_sense() {
        let mut h = heard(&[IPP], true);
        let ptr = |full: &str, ttl| Record {
            name: IPP.into(),
            shown: IPP.into(),
            ttl,
            data: Data::Ptr(full.into()),
        };
        h.add(vec![
            ptr("x.local", 9),
            ptr(IPP, 9),
            ptr(&format!(".{IPP}"), 9),
            ptr(&format!("gone.{IPP}"), 0),
            ptr("nas._smb._tcp.local", 9),
        ]);
        assert!(h.instances.is_empty());
        for n in 0..1000 {
            let a = |data| Record { name: format!("h{n}"), shown: String::new(), ttl: 9, data };
            h.add(vec![
                ptr(&format!("p{n}.{IPP}"), 9),
                a(Data::A(Ipv4Addr::LOCALHOST)),
                a(Data::Txt(vec![])),
                a(Data::Srv { port: 1, target: "h".into() }),
            ]);
        }
        assert_eq!(h.instances.len(), MAX_INSTANCES);
        assert_eq!([h.a.len(), h.txt.len(), h.srv.len()], [MAX_KEPT; 3]);
    }
}
