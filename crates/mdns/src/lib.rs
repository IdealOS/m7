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

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant};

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

/// A query for `name`'s IPv4 address, with id `id`.
pub fn query(id: u16, name: &str) -> Vec<u8> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 0]); // flags; one question
    for label in name.trim_end_matches('.').split('.') {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&[0, 1, 0, 1]); // type A, class IN
    q
}

/// Read a name at `at` in `msg` (following compression pointers): the name, in
/// lower case, and where the bytes after it start.
fn read_name(msg: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut end = None;
    for _ in 0..64 {
        let len = *msg.get(at)? as usize;
        if len == 0 {
            return Some((name, end.unwrap_or(at + 1)));
        }
        if len & 0xc0 == 0xc0 {
            let ptr = ((len & 0x3f) << 8) | *msg.get(at + 1)? as usize;
            end.get_or_insert(at + 2);
            at = ptr;
            continue;
        }
        let label = msg.get(at + 1..at + 1 + len)?;
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&String::from_utf8_lossy(label).to_ascii_lowercase());
        at += 1 + len;
    }
    None
}

/// The IPv4 address for `name` in answer `msg`, and how long it may be kept.
pub fn answer(msg: &[u8], name: &str) -> Option<(Ipv4Addr, Duration)> {
    let want = name.trim_end_matches('.').to_ascii_lowercase();
    let count = |i: usize| u16::from_be_bytes([msg[i], msg[i + 1]]) as usize;
    if msg.len() < 12 || msg[2] & 0x80 == 0 {
        return None; // not a response
    }
    let (questions, records) = (count(4), count(6) + count(8) + count(10));
    let mut at = 12;
    for _ in 0..questions {
        at = read_name(msg, at)?.1 + 4;
    }
    for _ in 0..records {
        let (owner, next) = read_name(msg, at)?;
        let head = msg.get(next..next + 10)?;
        let (kind, ttl, len) = (
            u16::from_be_bytes([head[0], head[1]]),
            u32::from_be_bytes([head[4], head[5], head[6], head[7]]),
            u16::from_be_bytes([head[8], head[9]]) as usize,
        );
        let data = msg.get(next + 10..next + 10 + len)?;
        if kind == 1 && len == 4 && owner == want {
            return Some((
                Ipv4Addr::new(data[0], data[1], data[2], data[3]),
                Duration::from_secs(ttl.into()),
            ));
        }
        at = next + 10 + len;
    }
    None
}

/// Ask `to` for `name`'s IPv4 address, waiting up to `wait`.
pub fn lookup_at(name: &str, to: SocketAddr, wait: Duration) -> io::Result<Option<(Ipv4Addr, Duration)>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let _ = socket.set_multicast_ttl_v4(255);
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let id = (std::process::id() as u16) ^ (nanos as u16);
    let q = query(id, name);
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
