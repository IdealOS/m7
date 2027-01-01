//! The compositor's own memory: kept out of swap, and given back once freed.
//!
//! The device swaps to compressed memory when it runs short (etc/init.d/S06swap).
//! Unpacking a page takes microseconds, but a frame that needs a few thousand of
//! them is late, so the device's compositor locks what it uses, its code included.

/// From now on, keep every page this process uses in memory, from when it's first
/// used. Needs root (or CAP_IPC_LOCK): without, it says so and goes on.
#[cfg(target_os = "linux")]
pub fn lock() {
    if let Err(e) = lock_used() {
        log::warn!("compositor: its memory can be swapped out: {e}");
    } else {
        LOCKED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(target_os = "linux")]
static LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "linux")]
fn lock_used() -> std::io::Result<()> {
    // ONFAULT: only pages as they're used, not all that's mapped (a 64 MB heap
    // and every thread's stack from end to end).
    // SAFETY: mlockall takes only flags.
    match unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE | libc::MCL_ONFAULT) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Hand the memory of freed pixels back to the system. glibc keeps freed
/// buffers in its heap for the next ones, and decoded pictures are most of
/// what the compositor allocates: without this, dropping them frees nothing
/// anyone else can use.
pub fn release_freed() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // The kernel refuses to take back locked pages, so unlock them meanwhile.
        let locked = LOCKED.load(std::sync::atomic::Ordering::Relaxed);
        // SAFETY: munlockall takes nothing, and malloc_trim only releases free memory.
        unsafe {
            if locked {
                libc::munlockall();
            }
            libc::malloc_trim(0);
        }
        if locked {
            lock();
        }
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    fn locked_kb() -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find_map(|l| l.strip_prefix("VmLck:")).unwrap();
        line.trim().trim_end_matches(" kB").parse().unwrap()
    }

    #[test]
    fn what_is_locked_stays_locked_after_giving_memory_back() {
        super::lock();
        if locked_kb() == 0 {
            return; // Not allowed here (no CAP_IPC_LOCK).
        }
        super::release_freed();
        assert!(locked_kb() > 0);
        // SAFETY: takes nothing. The other tests needn't run locked.
        unsafe { libc::munlockall() };
        super::LOCKED.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}
