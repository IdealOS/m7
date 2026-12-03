//! Shared buffers: files with no name, which only the descriptors passed over
//! the bus can reach. (browser-host has the same; it builds outside this
//! workspace.)

use std::fs::File;
use std::io;

/// A new, empty shared buffer of `len` bytes.
pub fn buffer(len: u64) -> io::Result<File> {
    let file = anonymous()?;
    file.set_len(len)?;
    Ok(file)
}

#[cfg(target_os = "linux")]
fn anonymous() -> io::Result<File> {
    use std::os::fd::FromRawFd;
    // A memfd: memory, with no path on any filesystem.
    let fd = unsafe { libc::memfd_create(c"pdf-page".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(not(target_os = "linux"))]
fn anonymous() -> io::Result<File> {
    // macOS has no memfd: a file in the temporary directory, removed at once,
    // so only its descriptors reach it.
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "pdfd-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}
