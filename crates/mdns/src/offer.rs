//! Offering a service on the home network: answering those who browse for it.
//!
//! It answers questions for what it offers and nothing else, always with everything
//! about it (PTR, SRV, TXT and A records), so one answer is enough. Those
//! asking from an ordinary port, as [`crate::browse`] does, get theirs straight back
//! (RFC 6762 §6.7); the rest hear it in the group. Nothing is announced unasked.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::GROUP;
use crate::dns::{TYPE_A, TYPE_PTR, TYPE_SRV, TYPE_TXT, questions, write_name};

/// How long an answer may be kept, in seconds.
const TTL: u32 = 120;
/// How often the group is joined afresh: the network may have come up, or changed.
const REJOIN: Duration = Duration::from_secs(60);
/// The longest [`Offering`] takes to notice it's dropped.
const TICK: Duration = Duration::from_millis(500);
const TYPE_ANY: u16 = 255;

/// What's offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// Its type, "_moxon-control._tcp.local", and any other it also goes by: someone
    /// asking for one of them hears of that one.
    pub services: Vec<String>,
    /// This one's name, unlike any other's on the network. No longer than 63 bytes,
    /// letters, digits and hyphens.
    pub instance: String,
    pub port: u16,
    /// `key=value` strings, each at most 255 bytes.
    pub txt: Vec<String>,
}

impl Offer {
    /// The answer to `query`, which came from `from`, saying this computer is at `me`.
    /// None if it asks about something else.
    pub fn answer(&self, query: &[u8], from: SocketAddr, me: Ipv4Addr) -> Option<Vec<u8>> {
        let host = format!("{}.local", self.instance.to_ascii_lowercase());
        // Each service, and this one's name in it.
        let mut named_in: Vec<(String, String)> = self
            .services
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .map(|s| (s.clone(), format!("{}.{s}", self.instance.to_ascii_lowercase())))
            .collect();
        let asked = questions(query)?;
        let is = |rtype: u16, t: &[u16]| rtype == TYPE_ANY || t.contains(&rtype);
        let about = |(name, rtype): &(String, u16), (service, instance): &(String, String)| {
            (name == service && is(*rtype, &[TYPE_PTR]))
                || (name == instance && is(*rtype, &[TYPE_SRV, TYPE_TXT]))
        };
        let host_asked = |(name, rtype): &(String, u16)| *name == host && is(*rtype, &[TYPE_A]);
        let (name, rtype) = asked.iter().find(|q| host_asked(q) || named_in.iter().any(|n| about(q, n)))?;
        // Those asked about, or the first for a question about the host alone.
        if named_in.iter().any(|n| asked.iter().any(|q| about(q, n))) {
            named_in.retain(|n| asked.iter().any(|q| about(q, n)));
        } else {
            named_in.truncate(1);
        }

        let direct = from.port() != GROUP.port();
        let mut p = Vec::with_capacity(256);
        // Who asks from an ordinary port expects its own id and question back.
        p.extend_from_slice(if direct { &query[..2] } else { &[0, 0] });
        p.extend_from_slice(&[0x84, 0]); // an authoritative answer
        p.extend_from_slice(&[0, direct.into(), 0, 3 * named_in.len() as u8 + 1, 0, 0, 0, 0]);
        if direct {
            write_name(&mut p, name);
            p.extend_from_slice(&rtype.to_be_bytes());
            p.extend_from_slice(&[0, 1]);
        }
        let mut record = |owner: &str, rtype: u16, shared: bool, data: &[u8]| {
            write_name(&mut p, owner);
            p.extend_from_slice(&rtype.to_be_bytes());
            // Ours alone replace what's kept, but not for those who can't know that bit.
            p.extend_from_slice(if shared || direct { &[0, 1] } else { &[0x80, 1] });
            p.extend_from_slice(&TTL.to_be_bytes());
            p.extend_from_slice(&(data.len() as u16).to_be_bytes());
            p.extend_from_slice(data);
        };
        let named = |name: &str| {
            let mut v = Vec::new();
            write_name(&mut v, name);
            v
        };
        let srv = [&[0, 0, 0, 0], &self.port.to_be_bytes()[..], &named(&host)].concat();
        let txt: Vec<u8> = self
            .txt
            .iter()
            .filter(|s| s.len() <= 255)
            .flat_map(|s| [&[s.len() as u8], s.as_bytes()].concat())
            .collect();
        for (service, instance) in &named_in {
            record(service, TYPE_PTR, true, &named(instance));
            record(instance, TYPE_SRV, false, &srv);
            record(instance, TYPE_TXT, false, if txt.is_empty() { &[0] } else { &txt });
        }
        record(&host, TYPE_A, false, &me.octets());
        Some(p)
    }
}

/// An [`Offer`] being answered for, on a thread of its own, until it's dropped.
pub struct Offering {
    stop: Arc<AtomicBool>,
}

impl Offering {
    pub fn start(offer: Offer) -> Offering {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let run = move || {
            let mut said = false;
            while !stopped.load(Ordering::Relaxed) {
                match listen(&offer, &stopped) {
                    Ok(()) => said = false,
                    Err(e) => {
                        // No network yet, most likely.
                        if !std::mem::replace(&mut said, true) {
                            log::info!("mdns: can't answer for {} yet: {e}", offer.instance);
                        }
                        std::thread::sleep(TICK);
                    }
                }
            }
        };
        if let Err(e) = std::thread::Builder::new().name("mdns-offer".into()).spawn(run) {
            log::warn!("mdns: no thread to answer on: {e}");
        }
        Offering { stop }
    }
}

impl Drop for Offering {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn listen(offer: &Offer, stop: &AtomicBool) -> io::Result<()> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, GROUP.port()).into())?;
    let socket = UdpSocket::from(socket);
    socket.join_multicast_v4(GROUP.ip(), &Ipv4Addr::UNSPECIFIED)?;
    socket.set_multicast_ttl_v4(255)?;
    socket.set_read_timeout(Some(TICK))?;
    let until = Instant::now() + REJOIN;
    let mut buf = [0; 1500];
    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
        let (n, from) = match socket.recv_from(&mut buf) {
            Ok(got) => got,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e),
        };
        let Some(me) = address_towards(from) else { continue };
        if let Some(answer) = offer.answer(&buf[..n], from, me) {
            let to = if from.port() == GROUP.port() { GROUP.into() } else { from };
            let _ = socket.send_to(&answer, to);
        }
    }
    Ok(())
}

/// This computer's address on the network that reaches `to`.
fn address_towards(to: SocketAddr) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(to).ok()?; // sends nothing
    match socket.local_addr().ok()? {
        SocketAddr::V4(a) => Some(*a.ip()),
        SocketAddr::V6(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::{Browse, browse_at};
    use crate::dns::{Data, query, records};

    fn offer() -> Offer {
        Offer {
            services: vec!["_moxon-control._tcp.local".into(), "_old-control._tcp.local".into()],
            instance: "moxon-a1b2c3".into(),
            port: 7381,
            txt: vec!["name=Kitchen".into()],
        }
    }

    #[test]
    fn answers_only_what_it_offers() {
        let me = Ipv4Addr::new(192, 168, 1, 9);
        let ask =
            |name: &str, rtype| offer().answer(&query(7, name, rtype), "10.0.0.2:5353".parse().unwrap(), me);
        assert!(ask("_smb._tcp.local", TYPE_PTR).is_none());
        assert!(ask("_moxon-control._tcp.local", TYPE_A).is_none());
        assert!(offer().answer(&[1, 2, 3], "10.0.0.2:5353".parse().unwrap(), me).is_none());
        for (name, rtype) in [
            ("_Moxon-control._tcp.local", TYPE_PTR),
            ("moxon-a1b2c3._moxon-control._tcp.local", TYPE_SRV),
            ("_old-control._tcp.local", TYPE_PTR),
            ("moxon-a1b2c3._old-control._tcp.local", TYPE_TXT),
            ("moxon-a1b2c3.local", TYPE_A),
        ] {
            let answer = ask(name, rtype).unwrap();
            assert_eq!(answer[..2], [0, 0], "to the group");
            let said: Vec<Data> = records(&answer).unwrap().into_iter().map(|r| r.data).collect();
            assert_eq!(said[1], Data::Srv { port: 7381, target: "moxon-a1b2c3.local".into() });
            assert_eq!((said.len(), &said[3]), (4, &Data::A(me)));
            assert!(questions(&answer).is_none(), "an answer isn't a question");
        }
    }

    #[test]
    fn browsing_finds_it_under_each_name() {
        // Without the group, which a test machine may not have.
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = socket.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0; 1500];
            while let Ok((n, from)) = socket.recv_from(&mut buf) {
                let me = address_towards(from).unwrap();
                if let Some(a) = offer().answer(&buf[..n], from, me) {
                    socket.send_to(&a, from).unwrap();
                }
            }
        });
        let (new, old) = ("_moxon-control._tcp.local", "_old-control._tcp.local");
        for services in [&[new][..], &[old], &[new, old]] {
            let what = Browse { services, txt: true, wait: Duration::from_millis(500) };
            let found = browse_at(what, at).unwrap();
            assert_eq!(found.iter().map(|f| f.service.as_str()).collect::<Vec<_>>(), services);
            for f in found {
                assert_eq!((f.name.as_str(), f.port), ("moxon-a1b2c3", 7381));
                assert_eq!((f.address, f.txt["name"].as_str()), (Some(Ipv4Addr::LOCALHOST), "Kitchen"));
            }
        }
    }
}
