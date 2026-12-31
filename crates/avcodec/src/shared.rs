//! Memory the processor writes pictures to and the graphics read in place: a dma-buf made
//! from ordinary memory (Linux's `udmabuf`). Elsewhere, for tests, a file.

use std::fs::File;
use std::os::fd::{AsRawFd, OwnedFd};

/// The device that makes them.
#[cfg(target_os = "linux")]
const DEVICE: &str = "/dev/udmabuf";

/// Whether [`Shared::new`] can work here.
pub fn available() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    device()?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn device() -> Result<File, String> {
    File::options().read(true).write(true).open(DEVICE).map_err(|e| format!("{DEVICE}: {e}"))
}

pub struct Shared {
    ptr: *mut u8,
    len: usize,
}

// SAFETY: a mapping of its own, written only through `&mut self`.
unsafe impl Send for Shared {}

impl Shared {
    /// At least `len` bytes, and the descriptor to share them by.
    pub fn new(len: usize) -> Result<(Shared, OwnedFd), String> {
        // SAFETY: it takes a number.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        let len = len.max(1).next_multiple_of(page);
        let memory = memory(len).map_err(|e| format!("memory for a picture: {e}"))?;
        // SAFETY: a new shared mapping of a descriptor that's `len` bytes long.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                memory.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!("mapping a picture: {}", std::io::Error::last_os_error()));
        }
        let shared = Shared { ptr: ptr.cast(), len };
        Ok((shared, share(memory, len)?))
    }

    /// Have `write` fill it in, and see that the graphics will find what it wrote.
    pub fn write<T>(&mut self, write: impl FnOnce(&mut [u8]) -> T) -> T {
        // SAFETY: `len` bytes mapped until drop, and no other slice of them. Whoever has the
        // descriptor only reads, and only pictures that are done.
        let bytes = unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) };
        let out = write(bytes);
        flush(bytes);
        out
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `new`.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

/// Write what's in the processor's cache of `bytes` to memory. Small Intel chips' graphics
/// don't look in that cache, and `udmabuf` doesn't see to it.
fn flush(bytes: &[u8]) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: every x86-64 has these (SSE2), and the addresses are within `bytes`.
    unsafe {
        use std::arch::x86_64::{_mm_clflush, _mm_mfence};
        for line in bytes.chunks(64) {
            _mm_clflush(line.as_ptr());
        }
        _mm_mfence();
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = bytes;
}

#[cfg(target_os = "linux")]
fn memory(len: usize) -> std::io::Result<File> {
    use std::os::fd::FromRawFd;
    // SAFETY: a C string; the descriptor it returns is ours alone.
    let file = unsafe {
        let fd = libc::memfd_create(c"video".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        File::from_raw_fd(fd)
    };
    file.set_len(len as u64)?;
    // It must never shrink under the graphics.
    // SAFETY: plain numbers.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_SHRINK) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(file)
}

#[cfg(target_os = "linux")]
fn share(memory: File, len: usize) -> Result<OwnedFd, String> {
    use std::os::fd::FromRawFd;
    /// `struct udmabuf_create` (linux/udmabuf.h).
    #[repr(C)]
    struct Create {
        memfd: u32,
        flags: u32,
        offset: u64,
        size: u64,
    }
    /// `UDMABUF_CREATE`: _IOW('u', 0x42, struct udmabuf_create).
    const CREATE: u64 = 0x4018_7542;
    const CLOEXEC: u32 = 1;
    let device = device()?;
    let create = Create { memfd: memory.as_raw_fd() as u32, flags: CLOEXEC, offset: 0, size: len as u64 };
    // SAFETY: the request's one argument, which outlives the call; it returns a new
    // descriptor, ours alone.
    unsafe {
        let fd = libc::ioctl(device.as_raw_fd(), CREATE as _, &create);
        if fd < 0 {
            return Err(format!("sharing a picture: {}", std::io::Error::last_os_error()));
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

#[cfg(not(target_os = "linux"))]
fn memory(len: usize) -> std::io::Result<File> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = format!("video-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let path = std::env::temp_dir().join(name);
    let file = File::options().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(&path)?;
    file.set_len(len as u64)?;
    Ok(file)
}

#[cfg(not(target_os = "linux"))]
fn share(memory: File, _: usize) -> Result<OwnedFd, String> {
    Ok(memory.into())
}
