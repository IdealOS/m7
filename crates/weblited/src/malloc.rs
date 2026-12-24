//! glibc's allocator, tuned for a service that works in short-lived threads.
//!
//! Each page and picture is fetched on a blocking thread, which holds its
//! bytes (megabytes, for a picture) until they're stored. glibc gives threads
//! arenas of their own, up to eight per core, and what's freed in one stays
//! with it after its thread has ended: on the Pi, weblited held 140 MB after
//! showing one Wikipedia article four times, 113 MB of it in such arenas and
//! none of it in use. Two arenas, and freed memory handed back to the system
//! whenever weblited goes idle.

/// Call first thing in `main`, before any thread starts.
pub fn tune() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // Safety: mallopt only sets a parameter of the allocator.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// Give memory freed in every arena back to the system.
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // Safety: malloc_trim only releases free memory.
    unsafe {
        libc::malloc_trim(0);
    }
}
