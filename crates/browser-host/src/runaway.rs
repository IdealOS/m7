//! Notices when closed pages are still running.
//!
//! Closing a page asks its script thread to exit, but Servo, run in one process,
//! can't interrupt a script that's in the middle of something: one that never
//! finishes keeps its thread, and a core, for good (seen after closing a page full
//! of ads, whose frames were still loading). Nothing outside Servo can stop that
//! thread alone, so once no page is open and the process stays busy anyway,
//! browser-host exits and session starts a fresh one. That loses the cookies kept
//! in memory, so it's only done then, when it would otherwise spin until a reboot.

use std::time::{Duration, Instant};

/// How long closed pages get to wind down, and how long each look at the CPU
/// time lasts after that.
const WINDOW: Duration = Duration::from_secs(5);

/// Busy for this many windows in a row, after the one for winding down: running away.
const BUSY_WINDOWS: u32 = 3;

/// The share of one core that's busy. With no pages Servo uses under 1%, and a
/// script that won't end uses all of one.
const BUSY: f64 = 0.5;

#[derive(Default)]
pub struct Watch {
    /// When this window began, and the CPU time used by then. None while pages
    /// are open, and before any was.
    window: Option<(Instant, Duration)>,
    /// Whether the window for winding down is over.
    settled: bool,
    busy: u32,
}

impl Watch {
    /// Pages are open: whatever they use is theirs.
    pub fn pages_open(&mut self) {
        *self = Watch::default();
    }

    /// No pages are open, and the process has used `cpu` in all. Whether it's
    /// been busy for so long that closed pages must be running on.
    pub fn no_pages(&mut self, now: Instant, cpu: Duration) -> bool {
        let Some((began, before)) = self.window else {
            self.window = Some((now, cpu));
            return false;
        };
        let elapsed = now.saturating_duration_since(began);
        if elapsed < WINDOW {
            return false;
        }
        self.window = Some((now, cpu));
        if !self.settled {
            self.settled = true;
            return false;
        }
        let used = cpu.saturating_sub(before).as_secs_f64() / elapsed.as_secs_f64();
        self.busy = if used >= BUSY { self.busy + 1 } else { 0 };
        self.busy >= BUSY_WINDOWS
    }
}

/// The CPU time all this process's threads have used.
pub fn cpu_time() -> Duration {
    // Safety: getrusage only writes to the struct, for which zeroes are valid.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    let time = |t: libc::timeval| {
        Duration::from_secs(t.tv_sec.unsigned_abs())
            + Duration::from_micros(u64::from(t.tv_usec.unsigned_abs()))
    };
    time(usage.ru_utime) + time(usage.ru_stime)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run `seconds` with no pages, using `share` of a core; when it ran away.
    fn run(watch: &mut Watch, from: &mut (Instant, Duration), seconds: u32, share: f64) -> Option<u32> {
        for s in 1..=seconds * 4 {
            from.0 += Duration::from_millis(250);
            from.1 += Duration::from_millis(250).mul_f64(share);
            if watch.no_pages(from.0, from.1) {
                return Some(s / 4);
            }
        }
        None
    }

    #[test]
    fn a_closed_page_that_runs_on_is_noticed() {
        let mut w = Watch::default();
        let mut at = (Instant::now(), Duration::from_secs(90));
        assert_eq!(run(&mut w, &mut at, 60, 1.0), Some(20));
    }

    #[test]
    fn winding_down_and_idling_are_not_running_away() {
        let mut w = Watch::default();
        let mut at = (Instant::now(), Duration::ZERO);
        assert_eq!(run(&mut w, &mut at, 12, 2.0), None, "a heavy page taking a while to close");
        assert_eq!(run(&mut w, &mut at, 600, 0.01), None, "then idle");
        assert_eq!(run(&mut w, &mut at, 8, 1.0), None, "a short burst later");
        assert_eq!(run(&mut w, &mut at, 600, 0.01), None);
    }

    #[test]
    fn opening_a_page_starts_over() {
        let mut w = Watch::default();
        let mut at = (Instant::now(), Duration::ZERO);
        assert_eq!(run(&mut w, &mut at, 18, 1.0), None);
        w.pages_open();
        at.0 += Duration::from_secs(300);
        at.1 += Duration::from_secs(300);
        assert_eq!(run(&mut w, &mut at, 18, 1.0), None, "what the page used isn't counted");
        assert!(run(&mut w, &mut at, 5, 1.0).is_some());
    }

    #[test]
    fn cpu_time_counts_the_work_done() {
        let before = cpu_time();
        let began = Instant::now();
        while cpu_time() < before + Duration::from_millis(20) {
            assert!(began.elapsed() < Duration::from_secs(30), "no CPU time counted");
            std::hint::black_box((0..10_000u64).sum::<u64>());
        }
    }
}
