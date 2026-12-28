//! The device's battery, from `/sys/class/power_supply`: each supply's `uevent` file,
//! which has all of its properties in one read.
//!
//! Drivers differ. Some count charge (`CHARGE_*`, in µAh, with `CURRENT_NOW` in µA),
//! some energy (`ENERGY_*`, in µWh, with `POWER_NOW` in µW), and any may leave some out.
//! Charge times the present voltage is energy, so both, and several batteries, add up.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use protocol::sysmon::{Battery, BatteryState};

/// How often a battery is read with nothing said by the kernel: its charge creeps.
const EVERY: Duration = Duration::from_secs(60);
/// How long after the kernel says something changed it's read, and read again: the
/// adapter is heard of first, and the battery takes a few seconds to catch up.
const SETTLE: Duration = Duration::from_millis(300);
const AGAIN: Duration = Duration::from_secs(5);
/// A time left longer than this is a rate too near none to go by.
const LONGEST_SECS: f64 = 100.0 * 3600.0;

/// The battery the supplies in `dir` make up, or None without one.
pub fn read(dir: &Path) -> Option<Battery> {
    let mut names: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    names.sort();
    let supplies: Vec<String> =
        names.iter().filter_map(|p| std::fs::read_to_string(p.join("uevent")).ok()).collect();
    battery(supplies.iter().map(String::as_str))
}

/// One battery's part. The amounts are in µWh, or µAh for one that gives no voltage.
struct Cell {
    percent: Option<f64>,
    now: Option<f64>,
    full: Option<f64>,
    design: Option<f64>,
    rate: Option<f64>,
    /// Whether `rate` is in µW.
    energy: bool,
    state: BatteryState,
    cycles: Option<u32>,
}

/// The battery that the supplies with these `uevent` files make up.
pub fn battery<'a>(uevents: impl Iterator<Item = &'a str>) -> Option<Battery> {
    let mut cells = Vec::new();
    let mut plugged_in = false;
    for text in uevents {
        let p: HashMap<&str, &str> = text
            .lines()
            .filter_map(|l| l.strip_prefix("POWER_SUPPLY_")?.split_once('='))
            .map(|(k, v)| (k, v.trim()))
            .collect();
        // A mouse's or a headset's, not what the device runs from.
        if p.get("SCOPE") == Some(&"Device") {
            continue;
        }
        match p.get("TYPE") {
            Some(&"Battery") if p.get("PRESENT") != Some(&"0") => cells.extend(cell(&p)),
            Some(&"Battery") | None => {}
            // Mains, USB: 1 is online, 2 online and adjustable.
            Some(_) => plugged_in |= p.get("ONLINE").is_some_and(|o| *o != "0"),
        }
    }
    together(&cells, plugged_in)
}

fn cell(p: &HashMap<&str, &str>) -> Option<Cell> {
    let number = |k: &str| p.get(k)?.parse::<f64>().ok();
    // Some drivers give a discharging battery's rate as negative.
    let some = |k: &str| number(k).map(f64::abs).filter(|v| *v > 0.0);
    let volts = some("VOLTAGE_NOW").or(some("VOLTAGE_MIN_DESIGN")).map(|v| v / 1e6);
    let by_energy = p.contains_key("ENERGY_NOW") || p.contains_key("ENERGY_FULL");
    let scale = if by_energy { 1.0 } else { volts.unwrap_or(1.0) };
    let amount = |what: &str| {
        let k = format!("{}_{what}", if by_energy { "ENERGY" } else { "CHARGE" });
        number(&k).filter(|v| *v >= 0.0).map(|v| v * scale)
    };
    let full = amount("FULL").filter(|v| *v > 0.0);
    let now = amount("NOW");
    let rate = if by_energy {
        some("POWER_NOW").or_else(|| Some(some("CURRENT_NOW")? * volts?))
    } else {
        some("CURRENT_NOW").map(|c| c * scale).or_else(|| volts.and(some("POWER_NOW")))
    };
    let percent = number("CAPACITY").or_else(|| Some(now? / full? * 100.0))?;
    Some(Cell {
        percent: Some(percent.clamp(0.0, 100.0)),
        now,
        full,
        design: amount("FULL_DESIGN").filter(|v| *v > 0.0),
        rate,
        energy: by_energy || volts.is_some(),
        state: match p.get("STATUS").copied() {
            Some("Charging") => BatteryState::Charging,
            Some("Discharging") => BatteryState::Discharging,
            Some("Full") => BatteryState::Full,
            Some("Not charging") => BatteryState::NotCharging,
            _ => BatteryState::Unknown,
        },
        // Many that don't count say 0.
        cycles: some("CYCLE_COUNT").map(|c| c as u32),
    })
}

fn together(cells: &[Cell], plugged_in: bool) -> Option<Battery> {
    let sum = |f: fn(&Cell) -> Option<f64>| cells.iter().map(f).sum::<Option<f64>>();
    let (now, full) = (sum(|c| c.now), sum(|c| c.full));
    let percent = match cells {
        [] => return None,
        [one] => one.percent?,
        // Of what they hold together, or the average with one that doesn't say.
        many => match (now, full) {
            (Some(now), Some(full)) => now / full * 100.0,
            _ => sum(|c| c.percent)? / many.len() as f64,
        },
    };
    let any = |s| cells.iter().any(|c| c.state == s);
    let state = [BatteryState::Charging, BatteryState::Discharging, BatteryState::NotCharging]
        .into_iter()
        .find(|s| any(*s))
        .or_else(|| cells.iter().all(|c| c.state == BatteryState::Full).then_some(BatteryState::Full))
        .unwrap_or(BatteryState::Unknown);
    let rate = match state {
        BatteryState::Charging | BatteryState::Discharging => {
            // One of two is often idle, with no rate.
            Some(cells.iter().filter(|c| c.state == state).filter_map(|c| c.rate).sum::<f64>())
                .filter(|r| *r > 0.0)
        }
        _ => None,
    };
    let to_go = if state == BatteryState::Charging { full.zip(now).map(|(f, n)| f - n) } else { now };
    let secs_left =
        to_go.zip(rate).map(|(a, r)| a.max(0.0) / r * 3600.0).filter(|s| *s > 0.0 && *s <= LONGEST_SECS);
    Some(Battery {
        percent: percent.clamp(0.0, 100.0).round() as u8,
        state,
        plugged_in,
        secs_left: secs_left.map(|s| s as u64),
        watts: rate.filter(|_| cells.iter().all(|c| c.energy)).map(|r| (r / 1e6) as f32),
        health: full.zip(sum(|c| c.design)).map(|(f, d)| (f / d).min(1.0) as f32),
        cycles: cells.iter().filter_map(|c| c.cycles).max(),
    })
}

/// When to look at the battery again.
pub struct Changes {
    uevents: Option<uevents::Uevents>,
    again: bool,
}

impl Changes {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Changes {
        let uevents = uevents::Uevents::open()
            .map_err(|e| log::info!("battery: can't hear the kernel's changes, so once a minute: {e}"))
            .ok();
        Changes { uevents, again: false }
    }

    /// Wait until the battery may have changed. With none (`present` false) there's
    /// nothing to look at until the kernel says one came.
    pub async fn next(&mut self, present: bool) {
        let wait = if self.again { AGAIN } else { EVERY };
        self.again = false;
        let Some(uevents) = &self.uevents else { return tokio::time::sleep(wait).await };
        let heard = if present || wait == AGAIN {
            tokio::time::timeout(wait, uevents.power_supply()).await.is_ok()
        } else {
            uevents.power_supply().await;
            true
        };
        if heard {
            tokio::time::sleep(SETTLE).await;
            self.again = true;
        }
    }
}

#[cfg(target_os = "linux")]
mod uevents {
    use std::io::{Error, Result};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    use tokio::io::unix::AsyncFd;

    /// The kernel's own announcements (not udev's).
    const KERNEL: u32 = 1;

    /// What the kernel announces of its devices.
    pub struct Uevents(AsyncFd<OwnedFd>);

    impl Uevents {
        pub fn open() -> Result<Uevents> {
            let kind = libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC;
            // SAFETY: plain socket calls; the address is a zeroed sockaddr_nl, given with
            // its own size, the descriptor is owned as soon as it's known to be one, and an
            // OwnedFd always gives that same one, open until it's dropped.
            unsafe {
                let fd = libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_KOBJECT_UEVENT);
                if fd < 0 {
                    return Err(Error::last_os_error());
                }
                let fd = OwnedFd::from_raw_fd(fd);
                let mut addr: libc::sockaddr_nl = std::mem::zeroed();
                addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
                addr.nl_groups = KERNEL;
                let size = std::mem::size_of_val(&addr) as libc::socklen_t;
                if libc::bind(fd.as_raw_fd(), (&raw const addr).cast(), size) < 0 {
                    return Err(Error::last_os_error());
                }
                // Registered for as long as it's open: the AsyncFd owns it.
                let fd = AsyncFd::register(fd).map_err(|e| Error::other(e.to_string()))?;
                Ok(Uevents(fd))
            }
        }

        /// Wait for a power supply to change.
        pub async fn power_supply(&self) {
            let mut buf = [0u8; 8192];
            loop {
                let Ok(mut ready) = self.0.readable().await else { return std::future::pending().await };
                let read = ready.try_io(|fd| {
                    // SAFETY: at most `buf`'s length is written to it.
                    let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
                    usize::try_from(n).map_err(|_| Error::last_os_error())
                });
                match read {
                    Ok(Ok(n)) if super::is_power_supply(&buf[..n]) => return,
                    // Too many came at once to keep: one may have been a battery's.
                    Ok(Err(e)) if e.raw_os_error() == Some(libc::ENOBUFS) => return,
                    _ => {}
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod uevents {
    pub struct Uevents;

    impl Uevents {
        pub fn open() -> std::io::Result<Uevents> {
            Err(std::io::ErrorKind::Unsupported.into())
        }

        pub async fn power_supply(&self) {
            std::future::pending().await
        }
    }
}

/// Whether the kernel's announcement `message` is about a power supply.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_power_supply(message: &[u8]) -> bool {
    message.split(|b| *b == 0).any(|l| l == b"SUBSYSTEM=power_supply")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The battery of `testdata/power/<name>`.
    fn on(name: &str) -> Option<Battery> {
        read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/power").join(name))
    }

    #[test]
    fn a_laptop_on_battery_by_charge() {
        let b = on("ideapad-discharging").unwrap();
        assert_eq!((b.percent, b.state, b.plugged_in), (78, BatteryState::Discharging, false));
        // 2795 of 3561 mAh at 706 mA, 7.811 V; 4300 mAh when new.
        assert_eq!(b.secs_left, Some(14252));
        assert!((b.watts.unwrap() - 5.51).abs() < 0.01, "{b:?}");
        assert!((b.health.unwrap() - 0.828).abs() < 0.001, "{b:?}");
        assert_eq!(b.cycles, Some(123));
    }

    #[test]
    fn a_laptop_charging_by_energy() {
        let b = on("energy-charging").unwrap();
        assert_eq!((b.percent, b.state, b.plugged_in), (50, BatteryState::Charging, true));
        // 25 Wh to go at 20 W.
        assert_eq!((b.secs_left, b.watts), (Some(4500), Some(20.0)));
        assert_eq!((b.health, b.cycles), (Some(1.0), None), "more than when new is as good as new");
    }

    #[test]
    fn a_full_battery_has_no_time_left() {
        let b = on("full").unwrap();
        assert_eq!((b.percent, b.state, b.plugged_in), (100, BatteryState::Full, true));
        assert_eq!((b.secs_left, b.watts), (None, None));
    }

    #[test]
    fn two_batteries_count_as_one() {
        // 5 of 25 Wh, idle, and 20 of 75 Wh going at 10 W (and its rate negative).
        let b = on("two").unwrap();
        assert_eq!((b.percent, b.state, b.plugged_in), (25, BatteryState::Discharging, false));
        assert_eq!((b.secs_left, b.watts), (Some(9000), Some(10.0)));
        assert_eq!((b.health, b.cycles), (Some(0.8), Some(300)));
    }

    #[test]
    fn a_battery_that_says_little() {
        let b = on("little").unwrap();
        assert_eq!((b.percent, b.state), (41, BatteryState::Discharging));
        assert_eq!((b.secs_left, b.watts, b.health, b.cycles), (None, None, None, None));
    }

    #[test]
    fn no_battery() {
        assert_eq!(on("none"), None, "an adapter, a mouse's battery and an empty bay");
        assert_eq!(on("not-there"), None);
    }

    #[test]
    fn the_kernels_announcements() {
        assert!(is_power_supply(
            b"change@/devices/x/ADP1\0ACTION=change\0SUBSYSTEM=power_supply\0SEQNUM=9\0"
        ));
        assert!(!is_power_supply(b"add@/devices/usb1\0ACTION=add\0SUBSYSTEM=usb\0"));
    }
}
