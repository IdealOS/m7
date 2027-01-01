//! Restarting, turning off, and the lid and the battery. None of it needs a drive.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use crate::watch::Around;

/// How long the kernel gets to restart or turn off in its usual way, which tells every
/// device first, and how long the firmware gets to write its variable.
const PATIENCE: Duration = Duration::from_secs(10);

/// What a restart needs, opened ahead.
pub struct Power {
    sysrq: Option<File>,
    /// The firmware's variables; `None` on anything not started through EFI.
    variables: Result<Option<&'static Path>, String>,
}

impl Power {
    /// Call it before starting any thread: they then see the firmware's variables too.
    pub fn open() -> Power {
        Power {
            sysrq: File::options().write(true).open("/proc/sysrq-trigger").ok(),
            variables: efi::variables(),
        }
    }

    /// Whether the firmware should start Moxon next if asked to. Only looks.
    pub fn can_choose(&self) -> Result<(), String> {
        self.variables.clone()?.map_or(Ok(()), efi::can_choose)
    }

    /// Ask the firmware to start Moxon next, once, as the usual Restart does.
    pub fn choose(&self) -> Result<String, String> {
        let Some(dir) = self.variables.clone()? else { return Ok("nothing to ask the firmware".into()) };
        let (send, said) = channel();
        // On a thread, as firmware may take its time, or never return.
        std::thread::Builder::new()
            .spawn(move || send.send(efi::next_is_this(dir)))
            .map_err(|e| format!("a thread to ask with: {e}"))?;
        said.recv_timeout(PATIENCE).unwrap_or_else(|_| Err("the firmware didn't answer".into()))
    }

    pub fn restart(&mut self) -> ! {
        self.end(libc::RB_AUTOBOOT, b"b")
    }

    pub fn turn_off(&mut self) -> ! {
        self.end(libc::RB_POWER_OFF, b"o")
    }

    /// End everything the kernel's usual way; if that hangs on a device that's gone, at
    /// once. Nothing is written to the drive first: there's none, and trying could hang.
    fn end(&mut self, how: libc::c_int, at_once: &[u8]) -> ! {
        let usual = std::thread::Builder::new().spawn(move || {
            // SAFETY: a plain value; it returns only if it's refused.
            unsafe { libc::reboot(how) };
        });
        if usual.is_ok() {
            std::thread::sleep(PATIENCE);
        }
        loop {
            if let Some(sysrq) = &mut self.sysrq {
                let _ = sysrq.write_all(at_once);
            }
            std::thread::sleep(PATIENCE);
        }
    }
}

/// The lid, the charger and the battery now.
pub fn around() -> Around {
    let root = Path::new("/");
    Around { lid_closed: lid_closed(root), charger: charger(root), draining: draining(root) }
}

fn lid_closed(root: &Path) -> bool {
    each(&root.join("proc/acpi/button/lid")).any(|lid| word(&lid, "state").ends_with("closed"))
}

/// Whether a charger is plugged in. The battery's word won't do: a full one may say it's
/// discharging with the charger in.
fn charger(root: &Path) -> bool {
    each(&root.join("sys/class/power_supply"))
        .filter(|s| matches!(&*word(s, "type"), "Mains" | "USB") && word(s, "scope") != "Device")
        // 2 is a USB charger that gives more. What isn't known doesn't count.
        .any(|s| matches!(&*word(&s, "online"), "1" | "2"))
}

/// The charge in percent of the computer's own battery, if it's running from that.
fn draining(root: &Path) -> Option<u8> {
    each(&root.join("sys/class/power_supply"))
        // A mouse's own battery says it's a device's.
        .filter(|s| word(s, "type") == "Battery" && word(s, "scope") != "Device")
        .filter(|s| word(s, "status") == "Discharging")
        .find_map(|s| word(&s, "capacity").parse().ok())
}

fn each(dir: &Path) -> impl Iterator<Item = std::path::PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
}

fn word(dir: &Path, file: &str) -> String {
    fs::read_to_string(dir.join(file)).unwrap_or_default().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_lid_the_charger_and_the_computers_own_battery() {
        let root = std::env::temp_dir().join(format!("drive-guard-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let put = |file: &str, says: &str| {
            let at = root.join(file);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, says).unwrap();
        };
        assert_eq!((lid_closed(&root), draining(&root)), (false, None), "a PC with neither");
        put("proc/acpi/button/lid/LID0/state", "state:      closed\n");
        let supply = "sys/class/power_supply";
        for (file, says) in [
            ("mouse/type", "Battery"),
            ("mouse/scope", "Device"),
            ("mouse/status", "Discharging"),
            ("mouse/capacity", "2"),
            ("BAT0/type", "Battery"),
            ("BAT0/status", "Discharging"),
            ("BAT0/capacity", "41"),
        ] {
            put(&format!("{supply}/{file}"), &format!("{says}\n"));
        }
        assert_eq!((lid_closed(&root), draining(&root)), (true, Some(41)));
        put(&format!("{supply}/ADP1/type"), "Mains\n");
        put(&format!("{supply}/ADP1/online"), "0\n");
        assert!(!charger(&root), "not plugged in");
        put(&format!("{supply}/ADP1/online"), "1\n");
        assert!(charger(&root));
        put(&format!("{supply}/BAT0/status"), "Charging\n");
        put("proc/acpi/button/lid/LID0/state", "state:      open\n");
        assert_eq!((lid_closed(&root), draining(&root)), (false, None));
        fs::remove_dir_all(&root).unwrap();
    }
}
