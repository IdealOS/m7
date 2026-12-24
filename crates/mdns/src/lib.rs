//! `.local` names, looked up over multicast DNS (what macOS calls Bonjour), for
//! servers on the home network such as a Jellyfin server at `tv.local:8096`.
//! The device's own resolver (glibc, with no nss-mdns or avahi in the image)
//! doesn't look them up.
//!
//! A lookup is a "one-shot" query (RFC 6762 §5.1): one question for the name's
//! IPv4 address, sent to the mDNS group from an ordinary port, which responders
//! answer straight back to that port. Answers are kept for their TTL (at most
//! [`MAX_KEEP`]), so playing a film doesn't ask before every request.
//!
//! [`Resolver`] is a ureq resolver that looks up `.local` names this way and
//! every other name as ureq would; [`agent`] makes an agent that uses it.
//!
//! [`browse`] finds what's offered on the network: file servers, printers.
//! [`offer`] offers something, so that others' browsing finds it.

pub mod browse;
pub mod dns;
pub mod offer;

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use dns::Data;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// Where mDNS questions go.
pub const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
/// How long to wait for an answer.
pub const WAIT: Duration = Duration::from_secs(2);
/// The longest an answer is kept, whatever its TTL says.
pub const MAX_KEEP: Duration = Duration::from_secs(120);

/// Whether `host` is a `.local` name.
pub fn is_local(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h.ends_with(".local") && h.len() > ".local".len()
}

/// The IPv4 address for `name` in answer `msg`, and how long it may be kept.
pub fn answer(msg: &[u8], name: &str) -> Option<(Ipv4Addr, Duration)> {
    let want = name.trim_end_matches('.').to_ascii_lowercase();
    dns::records(msg)?.into_iter().find_map(|r| match r.data {
        Data::A(ip) if r.name == want => Some((ip, Duration::from_secs(r.ttl.into()))),
        _ => None,
    })
}

/// Ask `to` for `name`'s IPv4 address, waiting up to `wait`.
pub fn lookup_at(name: &str, to: SocketAddr, wait: Duration) -> io::Result<Option<(Ipv4Addr, Duration)>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let _ = socket.set_multicast_ttl_v4(255);
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let id = (std::process::id() as u16) ^ (nanos as u16);
    let q = dns::query(id, name, dns::TYPE_A);
    let until = Instant::now() + wait;
    let mut sent = 0;
    let mut buf = [0u8; 1500];
    loop {
        // Ask again part way, in case the first was lost.
        if sent == 0 || (sent == 1 && Instant::now() + wait / 2 >= until) {
            socket.send_to(&q, to)?;
            sent += 1;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        socket.set_read_timeout(Some(left.min(wait / 4).max(Duration::from_millis(10))))?;
        match socket.recv_from(&mut buf) {
            Ok((n, _)) => {
                if let Some(found) = answer(&buf[..n], name) {
                    return Ok(Some(found));
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e),
        }
    }
}

static KEPT: Mutex<Option<HashMap<String, (Ipv4Addr, Instant)>>> = Mutex::new(None);

/// `name`'s IPv4 address, asked of the home network (or as kept from before).
pub fn lookup(name: &str) -> io::Result<Option<Ipv4Addr>> {
    let key = name.trim_end_matches('.').to_ascii_lowercase();
    let now = Instant::now();
    if let Some(&(ip, until)) =
        KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get(&key)
        && until > now
    {
        return Ok(Some(ip));
    }
    let found = lookup_at(&key, SocketAddr::V4(GROUP), WAIT)?;
    if let Some((ip, ttl)) = found {
        log::info!("mdns: {key} is {ip}");
        let keep = ttl.clamp(Duration::from_secs(5), MAX_KEEP);
        KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(key, (ip, now + keep));
    }
    Ok(found.map(|(ip, _)| ip))
}

/// A ureq resolver: `.local` names over mDNS, others as ureq does.
#[derive(Debug, Default)]
pub struct Resolver {
    system: DefaultResolver,
}

impl ureq::unversioned::resolver::Resolver for Resolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let Some(host) = uri.host().filter(|h| is_local(h)) else {
            return self.system.resolve(uri, config, timeout);
        };
        let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("https") { 443 } else { 80 });
        match lookup(host) {
            Ok(Some(ip)) => {
                let mut addrs = self.empty();
                addrs.push(SocketAddr::new(IpAddr::V4(ip), port));
                Ok(addrs)
            }
            Ok(None) => {
                log::info!("mdns: nothing on the network answered for {host}");
                // The device's resolver may know it after all.
                self.system.resolve(uri, config, timeout)
            }
            Err(e) => {
                log::info!("mdns: couldn't ask for {host}: {e}");
                self.system.resolve(uri, config, timeout)
            }
        }
    }
}

/// An agent with `config` that finds `.local` names with [`Resolver`].
pub fn agent(config: ureq::config::Config) -> ureq::Agent {
    ureq::Agent::with_parts(config, DefaultConnector::new(), Resolver::default())
}
