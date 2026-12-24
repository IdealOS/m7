//! `decode-probe --watch-display [SECONDS]`: whether the Pi's display controller (HVS)
//! runs out of data while something else drives the display (#1312).
//!
//! The kernel's own count, debugfs's `hvs_underrun`, can't be used: the image's kernel
//! never turns the interrupt on that adds to it, so it's always 0. The controller
//! flags an underrun in its status register all the same, and debugfs's `hvs_regs`
//! reads that. The flag stays until the driver next clears it, so this looks often.
//!
//! Needs debugfs: `mount -t debugfs none /sys/kernel/debug`. **No flag doesn't prove a
//! picture**: whether the controller raises it with the interrupt off hasn't been seen
//! yet. Look at the monitor too.

use std::path::PathBuf;
use std::time::{Duration, Instant};

const DRI: &str = "/sys/kernel/debug/dri";
/// Each output's bits are 8 apart, after `SCALER_DISPSTAT_EUFLOW`.
const EUFLOW: u32 = 1 << 9;
const OUTPUTS: u32 = 3;

/// The controller's registers, where debugfs has them.
fn registers() -> Option<PathBuf> {
    let dirs = std::fs::read_dir(DRI).ok()?;
    dirs.flatten().map(|d| d.path().join("hvs_regs")).find(|p| p.exists())
}

/// Register `name` in `hvs_regs`' text.
fn register(text: &str, name: &str) -> Option<u32> {
    let line = text.lines().find(|l| l.split('=').next().is_some_and(|n| n.trim() == name))?;
    u32::from_str_radix(line.split('=').nth(1)?.trim().trim_start_matches("0x"), 16).ok()
}

/// The outputs whose underrun is flagged in `status`.
fn flagged(status: u32) -> Vec<u32> {
    (0..OUTPUTS).filter(|n| status & (EUFLOW << (8 * n)) != 0).collect()
}

/// Whether an underrun is flagged now, if the kernel lets us see.
pub fn underran() -> Option<bool> {
    let text = std::fs::read_to_string(registers()?).ok()?;
    Some(!flagged(register(&text, "SCALER_DISPSTAT")?).is_empty())
}

/// Watch for `time`, and say how many looks found each output's flag up.
pub fn run(time: Duration) -> Result<Vec<String>, String> {
    let path = registers().ok_or(format!(
        "no {DRI}/*/hvs_regs: is debugfs mounted? (mount -t debugfs none /sys/kernel/debug)"
    ))?;
    let (start, mut looks, mut up) = (Instant::now(), 0u32, [0u32; OUTPUTS as usize]);
    let mut first = None;
    while start.elapsed() < time {
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let status = register(&text, "SCALER_DISPSTAT").ok_or("no SCALER_DISPSTAT in hvs_regs")?;
        looks += 1;
        for n in flagged(status) {
            up[n as usize] += 1;
            first.get_or_insert(start.elapsed());
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    let mut out = vec![format!("{looks} looks in {:.1} s", start.elapsed().as_secs_f64())];
    out.extend((0..).zip(up).map(|(n, up)| format!("- output {n}: underrun flagged in {up}")));
    if let Some(at) = first {
        out.push(format!("- first after {:.2} s", at.as_secs_f64()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGS: &str =
        "  SCALER_DISPCTRL = 0xaa0c800e\n  SCALER_DISPSTAT = 0x40007100\n SCALER_DISPSTAT0 = 0x800d80ae\n";

    #[test]
    fn the_status_register_is_found_among_the_others() {
        assert_eq!(register(REGS, "SCALER_DISPSTAT"), Some(0x4000_7100));
        assert_eq!(register(REGS, "SCALER_DISPSTAT0"), Some(0x800d_80ae));
        assert_eq!(register(REGS, "SCALER_DISPSTAT1"), None);
    }

    #[test]
    fn each_outputs_flag_is_its_own() {
        assert_eq!(flagged(0x4000_7100), Vec::<u32>::new());
        assert_eq!(flagged(0x4000_7300), [0]);
        assert_eq!(flagged(1 << 17 | 1 << 25), [1, 2]);
    }
}
