//! Finding computers that share files on the local network: Bonjour, that is
//! multicast DNS (RFC 6762) asking who serves `_smb._tcp.local` (DNS-SD, RFC
//! 6763). macOS File Sharing, NAS boxes and Samba with Avahi answer; Windows
//! answers when it advertises SMB over mDNS.
//!
//! The query goes from an ordinary port, so responders answer it straight back
//! ("legacy unicast", RFC 6762 §6.7) and importd needn't share port 5353 with a
//! responder of its own. An answer names each computer (PTR), where its server
//! is (SRV: a host name and port) and that host's IPv4 address (A); whatever an
//! answer leaves out is asked for in a second round. Packets are untrusted
//! input: every read is bounds-checked, compressed names may only point back,
//! and there are limits on everything.

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;

/// The service computers sharing files over SMB advertise.
pub const SMB: &str = "_smb._tcp.local";
const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_SRV: u16 = 33;
const CLASS_IN: u16 = 1;
/// The most records read from one packet, and computers kept.
const MAX_RECORDS: usize = 256;
const MAX_COMPUTERS: usize = 64;

/// A computer sharing files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The name it shows: "Joshua's MacBook Air".
    pub name: String,
    /// Its host name: "Joshuas-MacBook-Air.local".
    pub host: String,
    pub port: u16,
    /// Its IPv4 address, if one was given.
    pub address: Option<Ipv4Addr>,
}

/// What a record says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    Ptr(String),
    Srv { port: u16, target: String },
    A(Ipv4Addr),
    Other,
}

/// One resource record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Its owner name, lowercase, without the final dot.
    pub name: String,
    /// The owner name as sent (an instance's own spelling, for showing).
    pub shown: String,
    pub data: Data,
}

/// A DNS query for `name`'s records of `rtype` (class IN), with id `id`.
pub fn query(id: u16, name: &str, rtype: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(64);
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0, 0]); // a standard query
    p.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]); // one question
    for label in split_name(name) {
        let bytes = label.as_bytes();
        p.push(bytes.len().min(63) as u8);
        p.extend_from_slice(&bytes[..bytes.len().min(63)]);
    }
    p.push(0);
    p.extend_from_slice(&rtype.to_be_bytes());
    p.extend_from_slice(&CLASS_IN.to_be_bytes());
    p
}

/// `name`'s labels. An instance name's first label may hold dots ("My NAS v1.2
/// ._smb._tcp.local"), so everything before the service type is one label.
fn split_name(name: &str) -> Vec<&str> {
    let lower = name.to_ascii_lowercase();
    match lower.find("._smb._tcp.local") {
        Some(at) if at > 0 => {
            let mut v = vec![&name[..at]];
            v.extend(name[at + 1..].split('.').filter(|l| !l.is_empty()));
            v
        }
        _ => name.split('.').filter(|l| !l.is_empty()).collect(),
    }
}

/// Read the name at `at` in `p`: its labels and where the name ends (after a
/// pointer, where the pointer ends). Pointers must point back, so a loop can't
/// be made; names are at most 255 bytes.
fn read_name(p: &[u8], mut at: usize) -> Option<(Vec<String>, usize)> {
    let mut labels = Vec::new();
    let mut end = None;
    let mut length = 0;
    let mut start = at;
    loop {
        let len = *p.get(at)? as usize;
        match len {
            0 => {
                return Some((labels, end.unwrap_or(at + 1)));
            }
            l if l & 0xC0 == 0xC0 => {
                let target = ((l & 0x3F) << 8) | *p.get(at + 1)? as usize;
                if target >= start {
                    return None; // not back: a loop, or nonsense
                }
                end.get_or_insert(at + 2);
                start = target;
                at = target;
            }
            l if l <= 63 => {
                let label = p.get(at + 1..at + 1 + l)?;
                length += l + 1;
                if length > 255 {
                    return None;
                }
                labels.push(String::from_utf8_lossy(label).into_owned());
                at += 1 + l;
            }
            _ => return None,
        }
    }
}

fn u16_at(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*p.get(at)?, *p.get(at + 1)?]))
}

/// The records in a DNS message (answers, authority and additional), or None
/// if it isn't a well-formed response.
pub fn records(p: &[u8]) -> Option<Vec<Record>> {
    let flags = u16_at(p, 2)?;
    if flags & 0x8000 == 0 {
        return None; // a query, not a response
    }
    let questions = u16_at(p, 4)? as usize;
    let count = (u16_at(p, 6)? as usize + u16_at(p, 8)? as usize + u16_at(p, 10)? as usize).min(MAX_RECORDS);
    let mut at = 12;
    for _ in 0..questions.min(16) {
        let (_, end) = read_name(p, at)?;
        at = end + 4;
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let (labels, end) = read_name(p, at)?;
        let rtype = u16_at(p, end)?;
        let rdlength = u16_at(p, end + 8)? as usize;
        let rdata = end + 10;
        let rdata_end = rdata + rdlength;
        p.get(rdata..rdata_end)?;
        let data = match rtype {
            TYPE_PTR => Data::Ptr(read_name(p, rdata)?.0.join(".")),
            TYPE_SRV if rdlength >= 7 => {
                Data::Srv { port: u16_at(p, rdata + 4)?, target: read_name(p, rdata + 6)?.0.join(".") }
            }
            TYPE_A if rdlength == 4 => {
                Data::A(Ipv4Addr::new(p[rdata], p[rdata + 1], p[rdata + 2], p[rdata + 3]))
            }
            _ => Data::Other,
        };
        let shown = labels.join(".");
        out.push(Record { name: shown.to_ascii_lowercase(), shown, data });
        at = rdata_end;
    }
    Some(out)
}

/// What everything heard so far says.
#[derive(Default)]
struct Heard {
    /// Instance names (lowercase) and their own spelling.
    instances: BTreeMap<String, String>,
    srv: HashMap<String, (u16, String)>,
    a: HashMap<String, Ipv4Addr>,
}

impl Heard {
    fn add(&mut self, records: Vec<Record>) {
        for r in records {
            match r.data {
                Data::Ptr(target) if r.name == SMB && self.instances.len() < MAX_COMPUTERS => {
                    self.instances.insert(target.to_ascii_lowercase(), target);
                }
                Data::Srv { port, target } => {
                    self.srv.insert(r.name, (port, target));
                }
                Data::A(ip) => {
                    self.a.insert(r.name, ip);
                }
                _ => {}
            }
        }
    }

    /// The questions still open: an instance's SRV, a host's A.
    fn missing(&self) -> Vec<(String, u16)> {
        let mut out = Vec::new();
        for (key, instance) in &self.instances {
            match self.srv.get(key) {
                None => out.push((instance.clone(), TYPE_SRV)),
                Some((_, host)) if !self.a.contains_key(&host.to_ascii_lowercase()) => {
                    out.push((host.clone(), TYPE_A))
                }
                Some(_) => {}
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
                let name = instance.strip_suffix(&format!(".{SMB}")).unwrap_or(instance);
                let name = name.trim_end_matches(&format!(".{}", SMB.to_ascii_lowercase())[..]).to_owned();
                Some(Found {
                    name: name.chars().take(100).collect(),
                    host: host.chars().take(255).collect(),
                    port: *port,
                    address: self.a.get(&host.to_ascii_lowercase()).copied(),
                })
            })
            .collect();
        out.sort_by_key(|a| a.name.to_lowercase());
        out
    }
}

/// What the records heard say about the computers sharing files.
pub fn computers(heard: impl IntoIterator<Item = Vec<Record>>) -> Vec<Found> {
    let mut h = Heard::default();
    for r in heard {
        h.add(r);
    }
    h.found()
}

/// Ask the local network which computers share files: listen for `wait`, then
/// ask for what's missing and listen a little longer.
///
/// The question goes out three times in the first `wait` (at the start, a
/// quarter and half way in), as RFC 6762 §5.2 has queriers repeat: multicast over
/// Wi-Fi gets no link-layer retries, and a Pi's first packet after a quiet spell
/// was seen lost. Answers to the repeats are the same records, which `Heard`
/// keeps once.
pub async fn browse(wait: Duration) -> std::io::Result<Vec<Found>> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.set_multicast_ttl_v4(255)?;
    let mut heard = Heard::default();
    let mut id: u16 = (std::process::id() as u16).wrapping_mul(31);
    let mut ask = async |questions: &[(String, u16)]| -> std::io::Result<()> {
        for (name, rtype) in questions {
            id = id.wrapping_add(1);
            socket.send_to(&query(id, name, *rtype), GROUP).await?;
        }
        Ok(())
    };
    let browse = [(SMB.to_owned(), TYPE_PTR)];
    ask(&browse).await?;
    let start = Instant::now();
    let mut repeats = vec![start + wait / 2, start + wait / 4];
    let mut buf = vec![0u8; 9000];
    for round in 0..3 {
        let until = Instant::now() + if round == 0 { wait } else { wait / 3 };
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            if repeats.last().is_some_and(|&at| at <= Instant::now()) {
                repeats.pop();
                ask(&browse).await?;
                continue;
            }
            let left =
                repeats.last().map_or(left, |&at| left.min(at.saturating_duration_since(Instant::now())));
            match tokio::time::timeout(left, socket.recv_from(&mut buf)).await {
                Ok(Ok((n, _))) => {
                    if let Some(r) = records(&buf[..n]) {
                        heard.add(r);
                    }
                }
                Ok(Err(e)) => return Err(e),
                Err(_) => continue,
            }
        }
        let missing = heard.missing();
        if missing.is_empty() {
            break;
        }
        ask(&missing).await?;
    }
    Ok(heard.found())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name, written out uncompressed.
    fn name(n: &str) -> Vec<u8> {
        let mut v = Vec::new();
        for l in split_name(n) {
            v.push(l.len() as u8);
            v.extend_from_slice(l.as_bytes());
        }
        v.push(0);
        v
    }

    fn record(owner: &[u8], rtype: u16, rdata: &[u8]) -> Vec<u8> {
        let mut v = owner.to_vec();
        v.extend_from_slice(&rtype.to_be_bytes());
        v.extend_from_slice(&[0x80, 0x01]); // IN, cache flush
        v.extend_from_slice(&120u32.to_be_bytes());
        v.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        v.extend_from_slice(rdata);
        v
    }

    fn response(answers: usize, additional: usize, body: &[u8]) -> Vec<u8> {
        let mut p = vec![0, 7, 0x84, 0x00, 0, 0, 0, answers as u8, 0, 0, 0, additional as u8];
        p.extend_from_slice(body);
        p
    }

    #[test]
    fn a_query_asks_one_question_and_keeps_an_instance_name_one_label() {
        let q = query(9, SMB, TYPE_PTR);
        assert_eq!(&q[..12], &[0, 9, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&q[12..], &[b"\x04_smb\x04_tcp\x05local\x00".as_slice(), &[0, 12, 0, 1]].concat()[..]);
        assert_eq!(split_name("My NAS v1.2._smb._tcp.local"), ["My NAS v1.2", "_smb", "_tcp", "local"]);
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
        let found = computers([records(&p).unwrap()]);
        assert_eq!(
            found,
            [Found {
                name: "Joshua’s MacBook Air".into(),
                host: "Joshuas-MacBook-Air.local".into(),
                port: 445,
                address: Some(Ipv4Addr::new(192, 168, 86, 20)),
            }]
        );
    }

    #[test]
    fn what_an_answer_leaves_out_is_asked_for_and_joined_up() {
        let ptr = response(1, 0, &record(&name(SMB), TYPE_PTR, &name("nas._smb._tcp.local")));
        let mut h = Heard::default();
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
    fn broken_and_hostile_packets_are_refused() {
        let good = response(1, 0, &record(&name(SMB), TYPE_PTR, &name("nas._smb._tcp.local")));
        // Cut anywhere: no panic, and nothing half-read is used.
        for n in 0..good.len() {
            assert!(records(&good[..n]).is_none(), "cut at {n}");
        }
        // A pointer to itself, or forwards: refused, not followed forever.
        let looped = response(1, 0, &record(&[0xC0, 12], TYPE_PTR, &name("x.local")));
        assert!(records(&looped).is_none());
        // A query (not a response) is ignored.
        let mut q = good.clone();
        q[2] = 0;
        assert!(records(&q).is_none());
        // Random bytes never panic.
        let mut seed: u32 = 7;
        for _ in 0..5000 {
            let len = (seed % 200) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (seed >> 16) as u8
                })
                .collect();
            let _ = records(&bytes);
        }
    }
}
