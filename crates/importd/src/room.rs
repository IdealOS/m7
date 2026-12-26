//! Whether there's room on the disk for an import.
//!
//! A full disk is the failure the database can't recover from by itself: a write
//! fails part way. So an import that would fill the disk isn't started (#1431): it
//! must leave a twentieth of the disk free, which a disk already 95% full never can.

use std::path::Path;

/// The share of the disk an import must leave free.
const RESERVE: f64 = 0.05;

/// Where documents are kept on a device.
pub const DATA: &str = "/data";

/// Why an import of `bytes` can't start on a disk of `total` bytes with `free` of
/// them free, if it can't. What's stored is about the size of the files: pictures and
/// music are kept as they are.
pub fn refusal(total: u64, free: u64, bytes: u64) -> Option<String> {
    let reserve = (total as f64 * RESERVE) as u64;
    let mb = |b: u64| b.div_ceil(1 << 20);
    if free <= reserve {
        Some(format!("the disk is nearly full: {} MB is free; free some space first", mb(free)))
    } else if bytes > free - reserve {
        Some(format!(
            "not enough room: these files are {} MB, and {} MB can still be used",
            mb(bytes),
            mb(free - reserve)
        ))
    } else {
        None
    }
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

/// Why an import of `bytes` can't start on this device, if it can't. Off a device
/// (a developer's computer) there's no data disk to protect.
pub fn refusal_here(bytes: u64) -> Option<String> {
    let data = Path::new(DATA);
    if !data.join("etc").is_dir() {
        return None;
    }
    let (total, free) = space(data)?;
    refusal(total, free, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn an_import_must_leave_a_twentieth_of_the_disk_free() {
        // 20 GB disk: 1 GB is the reserve.
        assert_eq!(refusal(20 * GB, 5 * GB, 3 * GB), None);
        assert_eq!(refusal(20 * GB, 5 * GB, 4 * GB), None, "exactly what's left");
        let too_big = refusal(20 * GB, 5 * GB, 4 * GB + 1).unwrap();
        assert!(too_big.contains("4097 MB") && too_big.contains("4096 MB"), "{too_big}");
        // Nothing to import still needs a disk that isn't nearly full.
        assert_eq!(refusal(20 * GB, 2 * GB, 0), None);
        let full = refusal(20 * GB, GB, 0).unwrap();
        assert!(full.contains("nearly full") && full.contains("1024 MB"), "{full}");
        assert!(refusal(20 * GB, 0, 1).is_some());
    }

    #[test]
    fn a_disks_size_and_free_space_are_read() {
        let (total, free) = space(&std::env::temp_dir()).unwrap();
        assert!(total >= free && total > 0);
        assert!(space(Path::new("/no/such/dir")).is_none());
    }
}
