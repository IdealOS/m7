//! How much memory the pages on screen may take on this device.

const MB: u64 = 1024 * 1024;
/// The least: a Reader window at its biggest zoom keeps about 70 MB of pages
/// attached, so one always fits, with room for others at ordinary sizes.
const LEAST: u64 = 128 * MB;
/// The most, and what a computer that doesn't say how much memory it has allows.
const MOST: u64 = 256 * MB;

/// The attached pages' buffers' share of this device's memory, in bytes: a
/// sixteenth, from 128 to 256 MB. So a 2 GB Pi gets 128 MB and a 4 GB one 240.
pub fn buffer_bytes() -> u64 {
    std::fs::read_to_string("/proc/meminfo").ok().and_then(|text| total(&text)).map_or(MOST, share)
}

fn share(total: u64) -> u64 {
    (total / 16).clamp(LEAST, MOST)
}

/// `MemTotal` from /proc/meminfo's text, in bytes.
fn total(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
    line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_grows_with_the_device_within_limits() {
        assert_eq!(total("MemTotal:        3884108 kB\nMemFree: 9 kB\n"), Some(3_884_108 * 1024));
        assert_eq!(total("nothing here"), None);
        assert_eq!(share(1024 * MB), LEAST);
        assert_eq!(share(1900 * MB), LEAST, "a 2 GB Pi");
        assert_eq!(share(3840 * MB), 240 * MB, "a 4 GB Pi");
        assert_eq!(share(64 * 1024 * MB), MOST);
    }
}
