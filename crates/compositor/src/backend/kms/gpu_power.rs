//! Keeping the GPU awake while the display is on (#1238).
//!
//! The Pi 4's GPU driver (v3d) powers the GPU off after 50 ms without work. Turning it
//! on again takes 13 to 23 ms, nearly all of it messages to the firmware about its
//! clock, and the first frame after any pause waited for that: a key typed, a step of
//! the wheel, a window starting to move. So while the display is on the GPU stays on,
//! and while the desktop sleeps ([`crate::sleep`]) it may power off as the driver has it.
//! Staying on made no measurable difference to the Pi's temperature.
//!
//! The kernel's runtime power management takes this through sysfs: a negative
//! `autosuspend_delay_ms` keeps a device on, and turns it on if it's off.

use std::fs;
use std::path::{Path, PathBuf};

/// What v3d sets itself, for when the delay found is one an earlier compositor left.
const DRIVERS_OWN: &str = "50";

/// The GPU's idle timeout, put back when this is dropped.
pub struct GpuPower {
    delay: PathBuf,
    /// The delay it had.
    was: String,
}

impl GpuPower {
    /// The Pi's GPU among the DRM devices in `drm` (`/sys/class/drm`), if there is one
    /// and it powers itself off. Other GPUs are left as they are.
    pub fn find(drm: &Path) -> Option<GpuPower> {
        let delay = fs::read_dir(drm).ok()?.flatten().find_map(|entry| {
            let device = entry.path().join("device");
            let render = entry.file_name().to_string_lossy().starts_with("renderD");
            let v3d = || fs::canonicalize(device.join("driver")).is_ok_and(|d| d.ends_with("v3d"));
            (render && v3d()).then(|| device.join("power/autosuspend_delay_ms"))
        })?;
        // Reading it fails where the driver doesn't use the timeout.
        let was = fs::read_to_string(&delay).ok()?.trim().to_string();
        let was = if was.starts_with('-') { DRIVERS_OWN.into() } else { was };
        Some(GpuPower { delay, was })
    }

    /// Keep the GPU on, turning it on now if it's off, or let it power off when idle.
    pub fn stay_awake(&self, on: bool) -> Result<(), String> {
        fs::write(&self.delay, if on { "-1" } else { &self.was })
            .map_err(|e| format!("{}: {e}", self.delay.display()))
    }
}

impl Drop for GpuPower {
    fn drop(&mut self) {
        let _ = self.stay_awake(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A `/sys/class/drm` with a card and a render node of `driver`'s, and the delay's file.
    fn sysfs(name: &str, driver: &str, delay: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("gpu-power-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (device, drivers) = (root.join("devices/gpu"), root.join("drivers").join(driver));
        fs::create_dir_all(device.join("power")).unwrap();
        fs::create_dir_all(&drivers).unwrap();
        symlink(&drivers, device.join("driver")).unwrap();
        let file = device.join("power/autosuspend_delay_ms");
        fs::write(&file, delay).unwrap();
        for node in ["card0", "renderD128"] {
            fs::create_dir_all(root.join("drm").join(node)).unwrap();
            symlink(&device, root.join("drm").join(node).join("device")).unwrap();
        }
        (root, file)
    }

    #[test]
    fn stays_awake_until_told_or_dropped() {
        let (root, file) = sysfs("awake", "v3d", "50\n");
        let read = || fs::read_to_string(&file).unwrap();
        let gpu = GpuPower::find(&root.join("drm")).expect("found");
        assert_eq!(read(), "50\n", "finding it changes nothing");
        gpu.stay_awake(true).unwrap();
        assert_eq!(read(), "-1");
        gpu.stay_awake(false).unwrap();
        assert_eq!(read(), "50");
        gpu.stay_awake(true).unwrap();
        drop(gpu);
        assert_eq!(read(), "50");
        fs::remove_dir_all(root).unwrap();
    }

    /// A compositor that was killed never put the delay back.
    #[test]
    fn a_delay_left_behind_isnt_the_drivers() {
        let (root, file) = sysfs("left", "v3d", "-1\n");
        GpuPower::find(&root.join("drm")).expect("found").stay_awake(false).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "50");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn other_gpus_are_left_alone() {
        let (root, _) = sysfs("other", "amdgpu", "5000\n");
        assert!(GpuPower::find(&root.join("drm")).is_none());
        assert!(GpuPower::find(&root.join("nothing")).is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
