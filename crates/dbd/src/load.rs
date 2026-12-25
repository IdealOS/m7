//! How busy dbd is, counted as it works, for the `load` method.
//!
//! Counting costs two readings of the clock and an uncontended lock a job. A job still
//! running counts for as long as it has run, so one that takes a minute shows as busy
//! throughout and not all at once when it ends.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use protocol::db::LoadResult;

use crate::Job;
use crate::readers::{READERS, is_read, is_write};

/// What dbd has done since it started.
pub(crate) struct Load {
    started: Instant,
    reads: AtomicU64,
    writes: AtomicU64,
    pub(crate) store: Lane,
    pub(crate) readers: [Lane; READERS],
}

impl Default for Load {
    fn default() -> Load {
        Load {
            started: Instant::now(),
            reads: AtomicU64::new(0),
            writes: AtomicU64::new(0),
            store: Lane::default(),
            readers: Default::default(),
        }
    }
}

impl Load {
    /// Count `job`, about to be done, as a read or a write (upkeep is neither).
    pub(crate) fn count(&self, job: &Job) {
        let reads = match job {
            Job::Call { method, .. } => is_read(method),
            Job::GetBlob { .. } | Job::Watch { .. } => true,
            _ => false,
        };
        if reads {
            self.reads.fetch_add(1, Ordering::Relaxed);
        } else if is_write(job) {
            self.writes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Everything so far, with `waiting` requests in the queues.
    pub(crate) fn so_far(&self, waiting: usize) -> LoadResult {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let (disk_read, disk_written) = std::fs::read_to_string("/proc/self/io")
            .map_or((None, None), |t| (io_count(&t, "read_bytes"), io_count(&t, "write_bytes")));
        LoadResult {
            up_ms: ms(self.started.elapsed()),
            reads: self.reads.load(Ordering::Relaxed),
            writes: self.writes.load(Ordering::Relaxed),
            store_busy_ms: ms(self.store.busy()),
            readers_busy_ms: ms(self.readers.iter().map(Lane::busy).sum()),
            readers: READERS as u32,
            waiting: waiting as u32,
            disk_read,
            disk_written,
        }
    }
}

/// How long one thread has worked.
#[derive(Default)]
pub(crate) struct Lane(Mutex<Work>);

#[derive(Default)]
struct Work {
    done: Duration,
    /// When what it's doing now began.
    since: Option<Instant>,
}

impl Lane {
    /// The thread works until the result is dropped.
    pub(crate) fn work(&self) -> Working<'_> {
        self.lock().since = Some(Instant::now());
        Working(self)
    }

    fn busy(&self) -> Duration {
        let w = self.lock();
        w.done + w.since.map_or(Duration::ZERO, |s| s.elapsed())
    }

    fn lock(&self) -> MutexGuard<'_, Work> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Working<'a>(&'a Lane);

impl Drop for Working<'_> {
    fn drop(&mut self) {
        let mut w = self.0.lock();
        if let Some(since) = w.since.take() {
            w.done += since.elapsed();
        }
    }
}

/// The count called `name` in a `/proc/PID/io`.
fn io_count(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':')?.trim().parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_counts_while_it_goes_on_and_once_when_its_done() {
        let lane = Lane::default();
        assert_eq!(lane.busy(), Duration::ZERO);
        let working = lane.work();
        std::thread::sleep(Duration::from_millis(5));
        let during = lane.busy();
        assert!(during >= Duration::from_millis(5), "{during:?}");
        drop(working);
        let after = lane.busy();
        assert!(after >= during);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(lane.busy(), after, "idle");
    }

    #[test]
    fn io_counts_are_found_by_their_whole_name() {
        let text = "rchar: 9\nwchar: 8\nread_bytes: 4096\nwrite_bytes: 270336\ncancelled_write_bytes: 1\n";
        assert_eq!(io_count(text, "read_bytes"), Some(4096));
        assert_eq!(io_count(text, "write_bytes"), Some(270_336));
        assert_eq!(io_count(text, "bytes"), None);
    }
}
