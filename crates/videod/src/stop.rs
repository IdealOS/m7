//! Stopping videod with its videos put away properly.
//!
//! Killed outright, the kernel takes a decoder back in the middle of its work, which its
//! H.265 driver doesn't do cleanly (`HevcDecoder` in the `v4l2` crate says how). So on
//! SIGTERM each thread using a decoder is told, and closes it, before videod exits.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static STOPPING: AtomicBool = AtomicBool::new(false);
static IN_USE: AtomicUsize = AtomicUsize::new(0);

/// Whether videod is stopping: a thread using a decoder must drop it.
pub fn stopping() -> bool {
    STOPPING.load(Ordering::SeqCst)
}

/// Held while a decoder is: made before it, so that it's dropped after.
pub struct InUse(());

impl InUse {
    pub fn new() -> InUse {
        IN_USE.fetch_add(1, Ordering::SeqCst);
        InUse(())
    }
}

impl Default for InUse {
    fn default() -> InUse {
        InUse::new()
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        IN_USE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Have every decoder closed, waiting up to `limit`. Returns whether they all were.
pub fn stop(limit: Duration) -> bool {
    STOPPING.store(true, Ordering::SeqCst);
    let end = Instant::now() + limit;
    while IN_USE.load(Ordering::SeqCst) > 0 {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}
