//! glibc's allocator, tuned for Servo on a small machine.
//!
//! Servo runs 40 or more threads, and on some pages over a hundred (each DNS
//! lookup gets a blocking thread of its own). glibc gives threads arenas of their
//! own, up to eight per core, and memory freed in one arena isn't reused by the
//! others, so pages left browser-host holding memory it no longer used. Two
//! arenas measured 5–10% less resident memory on the Pi with no slower paints or
//! loads. Freed memory is also handed back to the system when a page closes, and when
//! one takes over from another.

/// Call first thing in `main`, before any thread starts.
pub fn tune() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // Safety: mallopt only sets a parameter of the allocator.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// Give memory freed in every arena back to the system: after a page closes or goes.
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // Safety: malloc_trim only releases free memory.
    unsafe {
        libc::malloc_trim(0);
    }
}
