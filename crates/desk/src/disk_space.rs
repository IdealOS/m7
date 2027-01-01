//! Whether the disk documents are kept on is nearly full.
//!
//! A full disk is the failure the database can't recover from by itself: a write
//! fails part way. So the top bar says so while there is still room to act (#1431).

use std::path::Path;

/// The notice shows with less than this share of the disk free.
const LOW: f64 = 0.10;
/// And goes once this much is free again, so it doesn't flicker at the line.
const ENOUGH: f64 = 0.12;

/// Whether the notice shows, given whether it does now and the disk's size and free
/// space in bytes.
pub fn is_low(was_low: bool, total: u64, free: u64) -> bool {
    if total == 0 {
        return false;
    }
    let share = free as f64 / total as f64;
    if was_low { share < ENOUGH } else { share < LOW }
}

/// The size of the file system holding `path` and what an ordinary program may still
/// use of it, in bytes.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills in `st`, a plain C struct, from a NUL-terminated path.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    // The block counts are 32-bit on macOS and 64-bit on Linux.
    #[allow(clippy::useless_conversion)]
    let (blocks, avail, size) = (u64::from(st.f_blocks), u64::from(st.f_bavail), u64::from(st.f_frsize));
    Some((blocks * size, avail * size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_under_a_tenth_free_and_not_again_until_a_little_more_is() {
        let gb = 1u64 << 30;
        assert!(!is_low(false, 12 * gb, 2 * gb));
        assert!(is_low(false, 12 * gb, gb)); // 8%
        assert!(is_low(true, 12 * gb, 12 * gb / 9)); // 11%: still shown
        assert!(!is_low(false, 12 * gb, 12 * gb / 9)); // but not newly
        assert!(!is_low(true, 12 * gb, 2 * gb));
        assert!(!is_low(false, 0, 0), "no disk to speak of");
    }

    #[test]
    fn a_disks_size_and_free_space_are_read() {
        let (total, free) = space(&std::env::temp_dir()).unwrap();
        assert!(total >= free && total > 0);
        assert!(space(Path::new("/no/such/dir")).is_none());
    }
}
