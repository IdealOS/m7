//! Putting the whole machine to sleep (S3): everything stops, memory stays powered, and
//! it goes on where it was when it wakes.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use protocol::session::{SuspendParams, Suspended};

/// How long after waking it won't sleep again, so requests that piled up can't put it
/// straight back.
const AWAKE: Duration = Duration::from_secs(5);

/// This program, which is the helper too (see drive-guard).
const ITSELF: &str = "/proc/self/exe";

/// How much shorter than asked a sleep the alarm ended may be, in seconds.
const ALARM_SLACK: u64 = 10;

/// Sleeps the machine.
pub struct Suspend {
    woke: Option<Instant>,
    /// Whether to check, after each wake, that the drive Moxon runs from is still there
    /// (see drive-guard).
    check_drive: bool,
    /// The compositor's process id: if the drive is gone, a message takes its screen.
    pub compositor: Option<u32>,
    /// What the checks after the wakes so far said, for the message to tell.
    checks: Vec<String>,
}

impl Suspend {
    pub fn new(check_drive: bool) -> Suspend {
        Suspend { woke: None, check_drive, compositor: None, checks: Vec::new() }
    }

    /// Sleep until something wakes the machine, and return how long it slept. With the
    /// lid closed, nothing on USB or the network wakes it: a mouse may be knocked in a
    /// bag. What's in memory for the disks is written first, as the battery may run out
    /// before it wakes. `root` is `/`, but for tests.
    pub fn sleep(&mut self, root: &Path, params: &SuspendParams) -> Result<Suspended, String> {
        let closed = params.lid_closed;
        if self.woke.is_some_and(|t| t.elapsed() < AWAKE) {
            return Err("it woke only just now".into());
        }
        let sys = &root.join("sys");
        let state = sys.join("power/state");
        let offers = |file: &str, word: &str| {
            fs::read_to_string(sys.join("power").join(file))
                .is_ok_and(|s| s.split_whitespace().any(|w| w.trim_matches(['[', ']']) == word))
        };
        if !offers("state", "mem") || !offers("mem_sleep", "deep") {
            return Err("this device can't sleep".into());
        }
        if let Some(secs) = params.wake_after
            && let Err(e) = set_alarm(sys, Some(secs))
        {
            say!("cannot set the clock's alarm, so nothing looks at the battery meanwhile: {e}");
        }
        // Ready in memory before the drive can go.
        let guard =
            self.check_drive.then(|| drive_guard::Helper::start(ITSELF, self.compositor, &self.checks));
        let guard =
            guard.and_then(|g| g.inspect_err(|e| say!("nothing checks the drive when it wakes: {e}")).ok());
        let quiet = if closed { quieten(sys) } else { Vec::new() };
        say!("going to sleep{}", if closed { ", its lid closed" } else { "" });
        // SAFETY: sync takes nothing and can't fail.
        unsafe { libc::sync() };
        let before = slept();
        // Opened while that was being written, the lid would have nothing left to wake it by.
        let result = if closed && lid_is_open(root) {
            Err("the lid was opened again".into())
        } else {
            // The write returns once the machine is awake again.
            fs::write(&state, "mem").map_err(|e| format!("cannot sleep: {e}"))
        };
        // First of all. If the drive is gone, this goes no further.
        if let (Some(guard), Ok(())) = (guard, &result) {
            match guard.woke() {
                // Too quick to notice, mostly.
                Ok(said) => {
                    say!("the drive answered: {said}");
                    self.checks.push(said);
                }
                Err(e) => say!("the drive wasn't checked: {e}"),
            }
        }
        let asleep = slept().saturating_sub(before);
        for file in quiet {
            if let Err(e) = fs::write(&file, "enabled") {
                say!("{} no longer wakes the device: {e}", file.display());
            }
        }
        if params.wake_after.is_some() {
            // Gone off, or not wanted any more.
            let _ = set_alarm(sys, None);
        }
        self.woke = Some(Instant::now());
        result?;
        say!("awake again after {:.0} s asleep", asleep.as_secs_f64());
        // The clock's alarm counts whole seconds, and going to sleep takes a few.
        let timed = params.wake_after.is_some_and(|s| asleep.as_secs() + ALARM_SLACK >= s);
        Ok(Suspended { secs: asleep.as_secs(), timed })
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

/// Have the clock wake the machine in `secs` seconds, or not at all. It takes no new
/// alarm while one is set.
fn set_alarm(sys: &Path, secs: Option<u64>) -> std::io::Result<()> {
    let alarm = sys.join("class/rtc/rtc0/wakealarm");
    fs::write(&alarm, "0")?;
    secs.map_or(Ok(()), |s| fs::write(&alarm, format!("+{s}")))
}

/// Whether there's a lid that says it's open.
fn lid_is_open(root: &Path) -> bool {
    let lids = fs::read_dir(root.join("proc/acpi/button/lid")).into_iter().flatten().flatten();
    lids.into_iter().any(|l| {
        fs::read_to_string(l.path().join("state")).is_ok_and(|s| s.split_whitespace().last() == Some("open"))
    })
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

    const SHUT: SuspendParams = SuspendParams { lid_closed: true, wake_after: None };

    /// The files of a laptop with a USB mouse that wakes it, and a camera that can't.
    fn laptop(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("suspend-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (file, says) in [
            ("sys/power/state", "freeze mem disk\n"),
            ("sys/power/mem_sleep", "s2idle [deep]\n"),
            ("sys/bus/usb/devices/1-1/power/wakeup", "enabled\n"),
            ("sys/bus/usb/devices/1-8/power/wakeup", "\n"),
            ("sys/bus/usb/devices/1-7/power/wakeup", "disabled\n"),
            ("sys/class/net/eth0/device/power/wakeup", "enabled\n"),
        ] {
            let at = root.join(file);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, says).unwrap();
        }
        root
    }

    #[test]
    fn sleeps_and_not_again_at_once() {
        let root = laptop("again");
        let sys = root.join("sys");
        let mut s = Suspend::new(false);
        s.sleep(&root, &SHUT).unwrap();
        assert_eq!(fs::read_to_string(sys.join("power/state")).unwrap(), "mem");
        let wakeup =
            |d: &str| fs::read_to_string(sys.join(format!("bus/usb/devices/{d}/power/wakeup"))).unwrap();
        assert_eq!(wakeup("1-1"), "enabled", "it wakes it again next time");
        assert_eq!((wakeup("1-7").trim(), wakeup("1-8").trim()), ("disabled", ""), "the rest as they were");
        assert!(s.sleep(&root, &SHUT).unwrap_err().contains("only just"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn usb_and_the_network_are_quiet_meanwhile() {
        let root = laptop("usb");
        let sys = root.join("sys");
        let quiet = quieten(&sys);
        let was = ["bus/usb/devices/1-1/power/wakeup", "class/net/eth0/device/power/wakeup"];
        assert_eq!(quiet, was.map(|f| sys.join(f)));
        assert_eq!(fs::read_to_string(&quiet[0]).unwrap(), "disabled");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_pi_refuses() {
        let root = laptop("pi");
        let sys = root.join("sys");
        fs::write(sys.join("power/mem_sleep"), "[s2idle]\n").unwrap();
        assert_eq!(
            Suspend::new(false).sleep(&root, &SuspendParams::default()).unwrap_err(),
            "this device can't sleep"
        );
        assert_eq!(fs::read_to_string(sys.join("power/state")).unwrap(), "freeze mem disk\n", "untouched");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_lid_opened_meanwhile_keeps_it_awake() {
        let root = laptop("lid");
        let lid = root.join("proc/acpi/button/lid/LID0/state");
        fs::create_dir_all(lid.parent().unwrap()).unwrap();
        fs::write(&lid, "state:      open\n").unwrap();
        assert_eq!(Suspend::new(false).sleep(&root, &SHUT).unwrap_err(), "the lid was opened again");
        // Chosen in the Apps menu, it's open, of course.
        Suspend::new(false).sleep(&root, &SuspendParams::default()).unwrap();
        fs::write(&lid, "state:      closed\n").unwrap();
        Suspend::new(false).sleep(&root, &SHUT).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_alarm_is_set_and_cleared_only_when_asked_for() {
        let root = laptop("alarm");
        let alarm = root.join("sys/class/rtc/rtc0/wakealarm");
        fs::create_dir_all(alarm.parent().unwrap()).unwrap();
        fs::write(&alarm, "1798570000").unwrap();
        let slept = Suspend::new(false).sleep(&root, &SHUT).unwrap();
        assert!(!slept.timed);
        assert_eq!(fs::read_to_string(&alarm).unwrap(), "1798570000", "someone else's stays");
        set_alarm(&root.join("sys"), Some(3600)).unwrap();
        assert_eq!(fs::read_to_string(&alarm).unwrap(), "+3600");
        let hour = SuspendParams { wake_after: Some(3600), ..SHUT };
        let slept = Suspend::new(false).sleep(&root, &hour).unwrap();
        assert!(!slept.timed, "woken before the hour was up");
        assert_eq!(fs::read_to_string(&alarm).unwrap(), "0");
        // Without a clock it sleeps all the same.
        fs::remove_dir_all(root.join("sys/class/rtc")).unwrap();
        Suspend::new(false).sleep(&root, &hour).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }
}
