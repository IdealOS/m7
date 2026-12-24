//! The disk and the clock, asked directly.

use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// How much of the file system holding `path` an ordinary process may still use, in
/// bytes.
pub fn free(path: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: statvfs fills in `st`, a plain C struct, from a NUL-terminated path.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // The block counts are 32-bit on macOS and 64-bit on Linux.
    #[allow(clippy::useless_conversion)]
    let (avail, size) = (u64::from(st.f_bavail), u64::from(st.f_frsize));
    Ok(avail * size)
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_is_read_from_the_file_system() {
        assert!(free(&std::env::temp_dir()).unwrap() > 0);
        assert!(free(Path::new("/no/such/dir")).is_err());
    }
}
