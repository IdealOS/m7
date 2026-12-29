//! Putting the whole machine to sleep (S3): everything stops, memory stays powered, and
//! it goes on where it was when it wakes.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long after waking it won't sleep again, so requests that piled up can't put it
/// straight back.
const AWAKE: Duration = Duration::from_secs(5);

/// Sleeps the machine whose `/sys` is at `sys`.
pub struct Suspend {
    woke: Option<Instant>,
}

impl Suspend {
    pub fn new() -> Suspend {
        Suspend { woke: None }
    }

    /// Sleep until something wakes the machine, and return how long it slept. With the
    /// lid `closed`, nothing on USB or the network wakes it: a mouse may be knocked in a
    /// bag. What's in memory for the disks is written first, as the battery may run out
    /// before it wakes.
    pub fn sleep(&mut self, sys: &Path, closed: bool) -> Result<Duration, String> {
        if self.woke.is_some_and(|t| t.elapsed() < AWAKE) {
            return Err("it woke only just now".into());
        }
        let state = sys.join("power/state");
        let offers = |file: &str, word: &str| {
            fs::read_to_string(sys.join("power").join(file))
                .is_ok_and(|s| s.split_whitespace().any(|w| w.trim_matches(['[', ']']) == word))
        };
        if !offers("state", "mem") || !offers("mem_sleep", "deep") {
            return Err("this device can't sleep".into());
        }
        let quiet = if closed { quieten(sys) } else { Vec::new() };
        say!("going to sleep{}", if closed { ", its lid closed" } else { "" });
        // SAFETY: sync takes nothing and can't fail.
        unsafe { libc::sync() };
        let before = slept();
        // The write returns once the machine is awake again.
        let result = fs::write(&state, "mem").map_err(|e| format!("cannot sleep: {e}"));
        let asleep = slept().saturating_sub(before);
        for file in quiet {
            if let Err(e) = fs::write(&file, "enabled") {
                say!("{} no longer wakes the device: {e}", file.display());
            }
        }
        self.woke = Some(Instant::now());
        result?;
        say!("awake again after {:.0} s asleep", asleep.as_secs_f64());
        Ok(asleep)
    }
}

/// Have no USB or network device wake the machine; returns those that would have, to be
/// put back.
fn quieten(sys: &Path) -> Vec<std::path::PathBuf> {
    let each = |dir: &str| fs::read_dir(sys.join(dir)).into_iter().flatten().flatten().map(|d| d.path());
    each("bus/usb/devices")
        .chain(each("class/net").map(|d| d.join("device")))
        .map(|d| d.join("power/wakeup"))
        .filter(|f| fs::read_to_string(f).is_ok_and(|s| s.trim() == "enabled"))
        .filter(|f| fs::write(f, "disabled").is_ok())
        .collect()
}

/// How long the machine has slept since it started: the clock that counts sleep, less
/// the one that doesn't.
fn slept() -> Duration {
    #[cfg(target_os = "linux")]
    {
        let read = |clock| {
            let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // SAFETY: `t` is a valid timespec to write to, and both clocks always exist.
            unsafe { libc::clock_gettime(clock, &mut t) };
            Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
        };
        let awake = read(libc::CLOCK_MONOTONIC);
        read(libc::CLOCK_BOOTTIME).saturating_sub(awake)
    }
    #[cfg(not(target_os = "linux"))]
    Duration::ZERO
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `/sys` of a laptop with a USB mouse that wakes it, and a camera that can't.
    fn laptop(name: &str) -> std::path::PathBuf {
        let sys = std::env::temp_dir().join(format!("suspend-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&sys);
        for (file, says) in [
            ("power/state", "freeze mem disk\n"),
            ("power/mem_sleep", "s2idle [deep]\n"),
            ("bus/usb/devices/1-1/power/wakeup", "enabled\n"),
            ("bus/usb/devices/1-8/power/wakeup", "\n"),
            ("bus/usb/devices/1-7/power/wakeup", "disabled\n"),
            ("class/net/eth0/device/power/wakeup", "enabled\n"),
        ] {
            let at = sys.join(file);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, says).unwrap();
        }
        sys
    }

    #[test]
    fn sleeps_and_not_again_at_once() {
        let sys = laptop("again");
        let mut s = Suspend::new();
        s.sleep(&sys, true).unwrap();
        assert_eq!(fs::read_to_string(sys.join("power/state")).unwrap(), "mem");
        let wakeup =
            |d: &str| fs::read_to_string(sys.join(format!("bus/usb/devices/{d}/power/wakeup"))).unwrap();
        assert_eq!(wakeup("1-1"), "enabled", "it wakes it again next time");
        assert_eq!((wakeup("1-7").trim(), wakeup("1-8").trim()), ("disabled", ""), "the rest as they were");
        assert!(s.sleep(&sys, true).unwrap_err().contains("only just"));
        fs::remove_dir_all(&sys).unwrap();
    }

    #[test]
    fn usb_and_the_network_are_quiet_meanwhile() {
        let sys = laptop("usb");
        let quiet = quieten(&sys);
        let was = ["bus/usb/devices/1-1/power/wakeup", "class/net/eth0/device/power/wakeup"];
        assert_eq!(quiet, was.map(|f| sys.join(f)));
        assert_eq!(fs::read_to_string(&quiet[0]).unwrap(), "disabled");
        fs::remove_dir_all(&sys).unwrap();
    }

    #[test]
    fn a_pi_refuses() {
        let sys = laptop("pi");
        fs::write(sys.join("power/mem_sleep"), "[s2idle]\n").unwrap();
        assert_eq!(Suspend::new().sleep(&sys, false).unwrap_err(), "this device can't sleep");
        assert_eq!(fs::read_to_string(sys.join("power/state")).unwrap(), "freeze mem disk\n", "untouched");
        fs::remove_dir_all(&sys).unwrap();
    }
}
