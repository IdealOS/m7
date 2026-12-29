//! How bright the display's own backlight is, and the gamma it shows the picture with.
//!
//! Both are the hardware's to do: nothing is drawn differently, so they cost no frame
//! time and cover the pointer and every plane. Where there's no backlight (a monitor
//! over HDMI) or no gamma table (the Pi 4), the setting does nothing, and `screen` says
//! so for Settings to leave it out.
//!
//! The gamma table comes after the colours of Night Shift ([`crate::night`]) and the
//! monitor's correction ([`crate::monitor`]), which are drawn in linear light: it bends
//! the encoded picture that comes out of them, and black and white stay as they were.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The backlight's setting: a percentage, [`DIMMEST`] to 100. Left as it is without one.
pub const BRIGHTNESS_KEY: &str = "display.brightness";
/// The gamma's setting: the power the picture's values are raised to. Over 1 darkens
/// what's between black and white, under 1 lightens it. 1 without it.
pub const GAMMA_KEY: &str = "display.gamma";

/// Never fully off: the way back up has to be seen.
pub const DIMMEST: u8 = 5;
/// How far a brightness key goes.
const STEP: u8 = 5;
pub const GAMMAS: (f64, f64) = (0.6, 1.6);

/// Where the kernel lists backlights.
pub const BACKLIGHTS: &str = "/sys/class/backlight";

pub fn brightness_from(value: Option<&Value>) -> Option<u8> {
    let v = value?.as_f64().filter(|v| v.is_finite())?;
    Some(v.round().clamp(f64::from(DIMMEST), 100.0) as u8)
}

pub fn gamma_from(value: Option<&Value>) -> f32 {
    value
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .map_or(1.0, |v| v.clamp(GAMMAS.0, GAMMAS.1) as f32)
}

/// The brightness a key press gives from `percent`, on the steps' grid.
pub fn stepped(percent: u8, up: bool) -> u8 {
    let next = if up { (percent / STEP + 1) * STEP } else { percent.div_ceil(STEP).saturating_sub(1) * STEP };
    next.clamp(DIMMEST, 100)
}

/// A gamma table of `size` entries for `gamma`, or `None` when it would change nothing.
pub fn table(gamma: f32, size: usize) -> Option<Vec<u16>> {
    if gamma == 1.0 || size < 2 {
        return None;
    }
    let last = (size - 1) as f64;
    let entry = |i| ((i as f64 / last).powf(f64::from(gamma)) * f64::from(u16::MAX)).round() as u16;
    Some((0..size).map(entry).collect())
}

/// What the display can do of this, and what's asked of it.
#[derive(Debug, Clone, Default)]
pub struct Panel {
    /// The backlight's level now, where there is one.
    pub brightness: Option<u8>,
    /// The brightness setting's document, to change rather than make another.
    pub doc: Option<String>,
    pub gamma: f32,
    /// The display has a gamma table.
    pub has_gamma: bool,
}

impl Panel {
    pub fn new() -> Panel {
        Panel { gamma: 1.0, ..Panel::default() }
    }
}

/// A display's backlight, through sysfs.
#[derive(Debug)]
pub struct Backlight {
    dir: PathBuf,
    max: u32,
}

impl Backlight {
    /// The backlight in `class` ([`BACKLIGHTS`]), if there's one. Of several for the same
    /// panel, the firmware's knows it best and the graphics chip's own least, as the
    /// kernel's documentation says.
    pub fn find(class: &Path) -> Option<Backlight> {
        let mut found: Vec<(usize, PathBuf, u32)> = std::fs::read_dir(class)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let dir = e.path();
                let kind = std::fs::read_to_string(dir.join("type")).unwrap_or_default();
                let rank =
                    ["firmware", "platform", "raw"].iter().position(|k| *k == kind.trim()).unwrap_or(3);
                let max = number(&dir.join("max_brightness")).filter(|&m| m > 0)?;
                Some((rank, dir, max))
            })
            .collect();
        found.sort();
        found.into_iter().next().map(|(_, dir, max)| Backlight { dir, max })
    }

    pub fn name(&self) -> String {
        self.dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// Its level now, as a percentage.
    pub fn level(&self) -> Option<u8> {
        let now = u64::from(number(&self.dir.join("brightness"))?.min(self.max));
        Some((now * 100).div_ceil(u64::from(self.max)) as u8)
    }

    pub fn set(&self, percent: u8) -> std::io::Result<()> {
        let percent = u64::from(percent.clamp(DIMMEST, 100));
        let raw = (u64::from(self.max) * percent / 100).max(1);
        std::fs::write(self.dir.join("brightness"), raw.to_string())
    }
}

fn number(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_brightness_is_never_off() {
        assert_eq!(brightness_from(None), None);
        assert_eq!(brightness_from(Some(&json!("bright"))), None);
        assert_eq!(brightness_from(Some(&json!(0))), Some(DIMMEST));
        assert_eq!(brightness_from(Some(&json!(62.4))), Some(62));
        assert_eq!(brightness_from(Some(&json!(400))), Some(100));
    }

    #[test]
    fn keys_step_on_a_grid_between_dimmest_and_full() {
        assert_eq!(stepped(50, true), 55);
        assert_eq!(stepped(50, false), 45);
        assert_eq!(stepped(71, true), 75, "a level from elsewhere joins the steps");
        assert_eq!(stepped(71, false), 70);
        assert_eq!(stepped(100, true), 100);
        assert_eq!(stepped(DIMMEST, false), DIMMEST);
    }

    #[test]
    fn a_table_bends_the_middle_and_keeps_the_ends() {
        assert_eq!(table(1.0, 256), None, "neutral is no table at all");
        assert_eq!(table(1.4, 0), None);
        let darker = table(1.4, 1024).unwrap();
        assert_eq!((darker.len(), darker[0], darker[1023]), (1024, 0, u16::MAX));
        assert!(darker[512] < 0x7000);
        assert!(darker.is_sorted(), "never back down");
        assert!(table(0.7, 1024).unwrap()[512] > 0x9000);
    }

    #[test]
    fn a_gamma_is_a_sensible_number_or_neutral() {
        assert_eq!(gamma_from(None), 1.0);
        assert_eq!(gamma_from(Some(&json!("x"))), 1.0);
        assert_eq!(gamma_from(Some(&json!(1.2))), 1.2);
        assert_eq!(gamma_from(Some(&json!(9))), 1.6);
    }

    #[test]
    fn a_backlight_is_found_read_and_set() {
        let class = std::env::temp_dir().join(format!("backlights-{}", std::process::id()));
        assert!(Backlight::find(&class).is_none(), "no backlight");
        for (name, kind, now, max) in [("intel_backlight", "raw", 13552, 19200), ("acpi", "firmware", 3, 10)]
        {
            let dir = class.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("type"), format!("{kind}\n")).unwrap();
            std::fs::write(dir.join("brightness"), format!("{now}\n")).unwrap();
            std::fs::write(dir.join("max_brightness"), format!("{max}\n")).unwrap();
        }
        assert_eq!(Backlight::find(&class).unwrap().name(), "acpi");
        std::fs::remove_dir_all(class.join("acpi")).unwrap();
        let light = Backlight::find(&class).unwrap();
        assert_eq!(light.level(), Some(71));
        light.set(50).unwrap();
        assert_eq!(number(&class.join("intel_backlight/brightness")), Some(9600));
        light.set(0).unwrap();
        assert_eq!(light.level(), Some(DIMMEST));
        std::fs::remove_dir_all(&class).unwrap();
    }
}
