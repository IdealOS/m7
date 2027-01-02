//! Noticing a Wi-Fi link that has gone deaf.
//!
//! On the Pi (2027-01-01) the radio stopped passing traffic while everything still
//! said connected: no kernel message, no NetworkManager event, the address and the
//! route in place. Nothing reached the Pi and it reached nothing for an hour and a
//! half, until someone at it turned Wi-Fi off and on. This does that by itself.
//!
//! The check needs no privilege and no internet: a datagram to the router makes the
//! kernel ask for the router's hardware address if it hasn't heard from it lately,
//! and the kernel's own table (`/proc/net/arp`) then says whether the router
//! answered. A router that answers is a live link, whatever lies beyond it.

use std::net::Ipv4Addr;
use std::time::Duration;

use tokio::time::Instant;

/// How often the link is checked.
pub const EVERY: Duration = Duration::from_secs(60);
/// How long the kernel gets to hear from the router after the datagram: a stale
/// entry waits 5 s, then asks three times a second apart, and only then is marked
/// as unanswered. Read sooner and a deaf link still looks alive.
const SETTLE: Duration = Duration::from_secs(12);
/// Checks in a row with no answer before Wi-Fi is turned off and on.
pub const FAILS: u32 = 3;
/// The shortest time between two resets, and the longest: it doubles while resets
/// don't bring the link back (a router that is off, not a deaf radio).
pub const WAIT: Duration = Duration::from_secs(10 * 60);
pub const WAIT_MAX: Duration = Duration::from_secs(60 * 60);

/// The Wi-Fi device the default route goes out of and the router's address, from
/// the text of `/proc/net/route`. None when the default route isn't over Wi-Fi.
pub fn router(route: &str) -> Option<(String, Ipv4Addr)> {
    route.lines().skip(1).find_map(|line| {
        let mut f = line.split_whitespace();
        let (device, destination, gateway, flags) = (f.next()?, f.next()?, f.next()?, f.next()?);
        let flags = u32::from_str_radix(flags, 16).ok()?;
        // Up (1) through a gateway (2), to anywhere.
        if destination != "00000000" || flags & 3 != 3 || !device.starts_with("wl") {
            return None;
        }
        // Hexadecimal, in the machine's byte order: little-endian on every board.
        let gateway = u32::from_str_radix(gateway, 16).ok()?;
        Some((device.to_owned(), Ipv4Addr::from(gateway.to_le_bytes())))
    })
}

/// Whether the kernel has heard from `ip`, from the text of `/proc/net/arp`: its
/// entry is complete (flag 2). None when it has no entry at all yet.
pub fn heard(arp: &str, ip: Ipv4Addr) -> Option<bool> {
    let ip = ip.to_string();
    arp.lines().skip(1).find_map(|line| {
        let mut f = line.split_whitespace();
        if f.next()? != ip {
            return None;
        }
        let flags = f.nth(1)?.trim_start_matches("0x");
        Some(u32::from_str_radix(flags, 16).ok()? & 2 != 0)
    })
}

/// Counts the checks and says when to reset Wi-Fi.
#[derive(Debug)]
pub struct Watch {
    fails: u32,
    wait: Duration,
    not_before: Option<Instant>,
}

impl Default for Watch {
    fn default() -> Watch {
        Watch { fails: 0, wait: WAIT, not_before: None }
    }
}

impl Watch {
    /// One check's result: whether the router answered. True when Wi-Fi should be
    /// turned off and on now.
    pub fn saw(&mut self, alive: bool, now: Instant) -> bool {
        if alive {
            *self = Watch::default();
            return false;
        }
        self.fails += 1;
        if self.fails < FAILS || self.not_before.is_some_and(|t| now < t) {
            return false;
        }
        self.fails = 0;
        self.not_before = Some(now + self.wait);
        self.wait = (self.wait * 2).min(WAIT_MAX);
        true
    }
}

/// Whether the router answers now. None when there is nothing to check: no default
/// route over Wi-Fi (not connected, or wired), or not Linux.
pub async fn check() -> Option<bool> {
    // Two small reads of the kernel's own tables: no disk, so no waiting.
    let route = std::fs::read_to_string("/proc/net/route").ok()?;
    let (_, ip) = router(&route)?;
    // Port 9 is "discard": nothing listens, and nothing need. Sending is what makes
    // the kernel look for the router.
    let socket = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    let _ = socket.send_to(&[0], (ip, 9)).await;
    tokio::time::sleep(SETTLE).await;
    let arp = std::fs::read_to_string("/proc/net/arp").ok()?;
    // No entry after a send is as good as no answer.
    Some(heard(&arp, ip).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTE: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
        wlan0\t00000000\t0156A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
        wlan0\t0056A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n";

    #[test]
    fn the_router_is_the_default_routes_gateway_over_wifi() {
        assert_eq!(router(ROUTE), Some(("wlan0".into(), Ipv4Addr::new(192, 168, 86, 1))));
        // Wired, or no default route: nothing of Wi-Fi's to reset.
        assert_eq!(router(&ROUTE.replace("wlan0", "eth0")), None);
        assert_eq!(router("Iface\tDestination\tGateway\n"), None);
        assert_eq!(router(""), None);
    }

    #[test]
    fn heard_reads_the_routers_entry() {
        let arp = "IP address       HW type     Flags       HW address            Mask     Device\n\
            192.168.86.30    0x1         0x2         6c:62:6d:02:9a:72     *        wlan0\n\
            192.168.86.1     0x1         0x2         b0:26:28:be:20:82     *        wlan0\n";
        let ip = Ipv4Addr::new(192, 168, 86, 1);
        assert_eq!(heard(arp, ip), Some(true));
        // A deaf radio: the kernel asked and nobody answered.
        let deaf = arp.replace("0x2         b0:26:28:be:20:82", "0x0         00:00:00:00:00:00");
        assert_eq!(heard(&deaf, ip), Some(false));
        assert_eq!(heard(arp, Ipv4Addr::new(192, 168, 86, 10)), None, "no entry; .1 isn't .10");
    }

    #[test]
    fn three_silent_checks_reset_wifi_and_then_it_waits_longer_each_time() {
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(60 * minutes);
        let mut w = Watch::default();
        assert!(!w.saw(false, at(1)));
        assert!(!w.saw(false, at(2)));
        assert!(w.saw(false, at(3)), "the third in a row");
        // Still silent: not again for ten minutes, then for twenty.
        let resets: Vec<u64> = (4..=60).filter(|m| w.saw(false, at(*m))).collect();
        assert_eq!(resets, [13, 33]);
        // One answer and it starts over.
        assert!(!w.saw(true, at(61)));
        assert!(!w.saw(false, at(62)));
        assert!(!w.saw(true, at(63)), "an answer between clears the count");
        assert!(!w.saw(false, at(64)));
        assert!(!w.saw(false, at(65)));
        assert!(w.saw(false, at(66)));
    }
}
