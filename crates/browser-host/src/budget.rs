//! How much memory browser-host may hold: a budget it keeps to by refusing new
//! pages once over it, and logs when pages push it over. It also refuses new
//! pages while the whole system is short of memory, whoever holds it. The Pi 4 has
//! 1.8 GB and no swap, about 1 GB of it free with the desktop up; one heavy page
//! can take 250 MB, and pages already open keep growing (four took 737 MB, which
//! left the Pi about 100 MB; #519).
//!
//! While there's no room for a new page, hidden ones are dropped, the one hidden
//! longest first ([`crate::dropped`]).
//!
//! Going to another page in the same view isn't refused, so the page before it, which
//! Servo keeps for Back, is kept only while less than half the budget is in use:
//! room for one heavy page more. Otherwise Back loads it again.
//!
//! `BROWSER_HOST_MEMORY_MB` sets the budget (500 by default).
//!
//! The budget can't stop a page that's open from growing, and one did: to 900 MB,
//! which froze a 2 GB Pi for five minutes before the kernel stopped browser-host
//! (#1473). So there's a limit above the budget too (half as much again, or
//! `BROWSER_HOST_MEMORY_LIMIT_MB`): over it, the page that grew most is stopped
//! ([`crate::stop`]), and its app told. If that isn't enough, or memory is about to run
//! out before it could be ([`Budget::desperate`]), browser-host exits, and session
//! starts a fresh one. That loses the pages that are open, as the kernel stopping it
//! would, but minutes sooner, before anything else is short of memory.
//!
//! What pages hold on the GPU has a budget and a limit of its own, which work the
//! same way, but no page is stopped for it, as nothing says whose it is:
//! `BROWSER_HOST_GPU_MB` (300 by default) and `BROWSER_HOST_GPU_LIMIT_MB`
//! (half as much again). On a Pi it's the system's own memory, but it isn't
//! resident, so the other budget doesn't see it.

use std::time::{Duration, Instant};

/// The budget unless `BROWSER_HOST_MEMORY_MB` says otherwise.
const DEFAULT_MB: u64 = 500;

/// The GPU's budget unless `BROWSER_HOST_GPU_MB` says otherwise: one page takes 40
/// to 183 MB (docs/pi4-web-memory.md), so there's room for two or three.
const DEFAULT_GPU_MB: u64 = 300;

/// A new page needs at least this much memory available in the whole system: room
/// for one heavy page, and some left for everything else.
const SYSTEM_MIN: u64 = 300 << 20;

/// With less than this available in the whole system, over the limit, there's no time
/// to stop a page.
const SYSTEM_LEAST: u64 = 120 << 20;

/// How often resident memory is read while pages are open.
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// How often the memory held is read for the limit: a page can take 100 MB in a second.
const CHECK_LIMIT_EVERY: Duration = Duration::from_millis(250);

/// Two amounts of one kind of memory, in bytes.
pub struct Part {
    /// The budget: no new pages over it.
    pub limit: u64,
    /// What browser-host exits over: see the module's notes.
    pub hard: u64,
    /// Over the budget at the last check, which was logged.
    over: bool,
}

impl Part {
    /// A budget of `limit`, and a limit of `hard`: half as much again as the
    /// budget unless given, and never under it.
    fn new(limit: u64, hard: Option<u64>) -> Part {
        Part { limit, hard: hard.unwrap_or(limit + limit / 2).max(limit), over: false }
    }

    /// Whether it was over the budget at the last check.
    pub fn is_over(&self) -> bool {
        self.over
    }

    /// Whether `held` is the first found over the budget since it was under.
    fn went_over(&mut self, held: u64) -> bool {
        let was = std::mem::replace(&mut self.over, held > self.limit);
        self.over && !was
    }
}

/// More memory held than allowed. As text it's "783 MB in use, over the 750 MB",
/// for "budget" or "limit" to follow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Over {
    /// It's the GPU's memory.
    pub gpu: bool,
    pub held: u64,
    pub allowed: u64,
}

impl std::fmt::Display for Over {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let on = if self.gpu { " on the GPU" } else { "" };
        write!(f, "{} MB in use{on}, over the {} MB", self.held >> 20, self.allowed >> 20)
    }
}

pub struct Budget {
    /// Resident memory (and swapped out, for the limit).
    pub memory: Part,
    /// The GPU's ([`crate::gpu`]).
    pub gpu: Part,
    checked: Option<Instant>,
    checked_hard: Option<Instant>,
    /// When to have the GPU's driver give back what closed pages held. Until then
    /// that memory still counts as held, so nothing goes by it.
    trim_gpu_at: Option<Instant>,
}

impl Budget {
    pub fn from_env() -> Budget {
        let mb = |name| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok()).map(|mb| mb << 20);
        Budget::new(
            Part::new(
                mb("BROWSER_HOST_MEMORY_MB").unwrap_or(DEFAULT_MB << 20),
                mb("BROWSER_HOST_MEMORY_LIMIT_MB"),
            ),
            Part::new(
                mb("BROWSER_HOST_GPU_MB").unwrap_or(DEFAULT_GPU_MB << 20),
                mb("BROWSER_HOST_GPU_LIMIT_MB"),
            ),
        )
    }

    fn new(memory: Part, gpu: Part) -> Budget {
        Budget { memory, gpu, checked: None, checked_hard: None, trim_gpu_at: None }
    }

    /// A page closed: its GPU memory can be given back in a while.
    pub fn page_closed(&mut self) {
        self.trim_gpu_at = Some(Instant::now() + crate::gpu::TRIM_AFTER);
    }

    /// Have closed pages' GPU memory given back, if it's time.
    pub fn trim_gpu(&mut self) {
        if self.trim_gpu_at.is_some_and(|t| Instant::now() >= t) {
            self.trim_gpu_at = None;
            crate::gpu::trim();
        }
    }

    /// The GPU memory held by pages, in bytes: not known just after one closed.
    fn on_gpu(&self) -> Option<u64> {
        self.trim_gpu_at.is_none().then(crate::gpu::held)?
    }

    /// Read the memory held every [`CHECK_LIMIT_EVERY`]: how much when it's over the
    /// limit, even after handing back what's free. Memory that was swapped out
    /// counts: under pressure that's where a growing page's memory goes, and
    /// resident memory alone would say all is well just as the system thrashes.
    pub fn over_limit(&mut self) -> Option<Over> {
        if self.checked_hard.is_some_and(|t| t.elapsed() < CHECK_LIMIT_EVERY) {
            return None;
        }
        self.checked_hard = Some(Instant::now());
        if let Some(held) = self.on_gpu().filter(|h| *h > self.gpu.hard) {
            return Some(Over { gpu: true, held, allowed: self.gpu.hard });
        }
        if held()? <= self.memory.hard {
            return None;
        }
        self.over_now()
    }

    /// How much is held, if it's over the limit now, after handing back what's free.
    pub fn over_now(&self) -> Option<Over> {
        crate::malloc::trim();
        let held = held().filter(|h| *h > self.memory.hard)?;
        Some(Over { gpu: false, held, allowed: self.memory.hard })
    }

    /// Over the limit, and too far to wait for a page to stop: by a fifth, or with the
    /// system almost out of memory.
    pub fn desperate(&self) -> Option<Over> {
        let held = held()?;
        let short = available().is_some_and(|a| a < SYSTEM_LEAST);
        is_desperate(held, short, self.memory.hard).then_some(Over {
            gpu: false,
            held,
            allowed: self.memory.hard,
        })
    }

    /// Whether a new page may open now, from what's in use at this moment: not
    /// while over the budget, nor while the system is short of memory. Before
    /// saying no, memory freed by pages just closed is handed back. An error says
    /// which limit it was.
    pub fn room(&self) -> Result<(), String> {
        let now = || fits(resident(), self.on_gpu(), available(), self.memory.limit, self.gpu.limit);
        now().or_else(|_| {
            crate::malloc::trim();
            now()
        })
    }

    /// Whether there's room to keep the page a view leaves, for Back: half the budget
    /// is free. The next page isn't refused however heavy it is, and one alone can
    /// take all of the budget.
    pub fn room_for_past(&self) -> bool {
        let (memory, gpu) = (self.memory.limit / 2, self.gpu.limit / 2);
        fits(resident(), self.on_gpu(), available(), memory, gpu).is_ok()
    }

    /// Read the memory held every [`CHECK_EVERY`]: when resident memory first goes
    /// over the budget, freed memory is handed back, and if that isn't enough, or
    /// it's the GPU's that went over, how much is held is returned for the caller
    /// to log. Quiet until it's back under.
    pub fn check(&mut self) -> Option<Over> {
        if self.checked.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
            return None;
        }
        self.checked = Some(Instant::now());
        if let Some(held) = self.on_gpu()
            && self.gpu.went_over(held)
        {
            return Some(Over { gpu: true, held, allowed: self.gpu.limit });
        }
        let mut held = resident()?;
        if held > self.memory.limit && !self.memory.over {
            crate::malloc::trim();
            held = resident()?;
        }
        self.memory.went_over(held).then_some(Over { gpu: false, held, allowed: self.memory.limit })
    }
}

fn is_desperate(held: u64, short: bool, limit: u64) -> bool {
    held > limit + limit / 5 || (held > limit && short)
}

/// Whether a page fits with `resident` bytes held here, of a budget of `limit`,
/// `gpu` on the GPU, of `gpu_limit`, and `available` in the system. What isn't
/// known (not on Linux) isn't checked.
fn fits(
    resident: Option<u64>,
    gpu: Option<u64>,
    available: Option<u64>,
    limit: u64,
    gpu_limit: u64,
) -> Result<(), String> {
    for (gpu, held, allowed) in [(false, resident, limit), (true, gpu, gpu_limit)] {
        if let Some(held) = held.filter(|h| *h > allowed) {
            return Err(format!("{} budget", Over { gpu, held, allowed }));
        }
    }
    if let Some(a) = available.filter(|a| *a < SYSTEM_MIN) {
        return Err(format!("the system has {} MB available, under {} MB", a >> 20, SYSTEM_MIN >> 20));
    }
    Ok(())
}

/// Memory the whole system could still give out, in bytes, from /proc/meminfo.
fn available() -> Option<u64> {
    mem_available(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// `MemAvailable` in the text of /proc/meminfo, in bytes.
fn mem_available(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kb: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kb * 1024)
}

/// This process's resident memory in bytes, from /proc/self/statm.
pub fn resident() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    // Safety: sysconf only reads a constant.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Some(pages * u64::try_from(page).ok()?)
}

/// The memory this process holds, in bytes: resident, and what was swapped out.
fn held() -> Option<u64> {
    Some(resident()? + swapped(&std::fs::read_to_string("/proc/self/status").ok()?).unwrap_or(0))
}

/// `VmSwap` in the text of /proc/PID/status, in bytes.
fn swapped(status: &str) -> Option<u64> {
    let line = status.lines().find_map(|l| l.strip_prefix("VmSwap:"))?;
    let kb: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    /// `limit` bytes of memory, and as much on the GPU as anyone likes.
    fn budget(limit: u64) -> Budget {
        Budget::new(Part::new(limit, None), Part::new(u64::MAX / 2, None))
    }

    #[test]
    fn the_limit_is_half_as_much_again_as_the_budget_unless_given() {
        assert_eq!(Part::new(500 * MB, None).hard, 750 * MB);
        assert_eq!(Part::new(500 * MB, Some(600 * MB)).hard, 600 * MB);
        assert_eq!(Part::new(500 * MB, Some(100 * MB)).hard, 500 * MB, "never under the budget");
    }

    #[test]
    fn swapped_out_memory_is_read_from_status() {
        let text = "VmRSS:\t  906752 kB\nVmSwap:\t  123456 kB\nThreads:\t40\n";
        assert_eq!(swapped(text), Some(123_456 * 1024));
        assert_eq!(swapped("VmRSS:\t  906752 kB\n"), None);
        assert_eq!(held().is_some(), cfg!(target_os = "linux"));
    }

    #[test]
    fn over_the_limit_is_said_each_time_its_checked() {
        let Some(_) = resident() else { return }; // Not Linux.
        let mut b = budget(1);
        assert!(b.over_limit().is_some_and(|over| over.held > 1 && !over.gpu));
        assert!(b.over_limit().is_none(), "not read again so soon");
        b.checked_hard = None;
        assert!(b.over_limit().is_some(), "still over: said again");
        let mut roomy = budget(u64::MAX / 2);
        assert!(roomy.over_limit().is_none());
    }

    #[test]
    fn it_cant_wait_far_over_the_limit_or_with_the_system_short() {
        assert!(!is_desperate(800 * MB, false, 750 * MB), "time to stop a page");
        assert!(is_desperate(901 * MB, false, 750 * MB));
        assert!(is_desperate(751 * MB, true, 750 * MB));
        assert!(!is_desperate(700 * MB, true, 750 * MB), "something else has the memory");
    }

    #[test]
    fn a_page_fits_under_the_budget_with_the_system_not_short() {
        assert_eq!(
            fits(Some(500 * MB), Some(300 * MB), Some(300 * MB), 500 * MB, 300 * MB),
            Ok(()),
            "at both limits"
        );
        assert_eq!(fits(None, None, None, 500 * MB, 300 * MB), Ok(()), "nothing known: not Linux");
    }

    #[test]
    fn a_refusal_says_which_limit_it_was() {
        assert_eq!(
            fits(Some(501 * MB), None, Some(1000 * MB), 500 * MB, 300 * MB).unwrap_err(),
            "501 MB in use, over the 500 MB budget"
        );
        assert_eq!(
            fits(Some(100 * MB), Some(301 * MB), Some(1000 * MB), 500 * MB, 300 * MB).unwrap_err(),
            "301 MB in use on the GPU, over the 300 MB budget"
        );
        assert_eq!(
            fits(Some(100 * MB), None, Some(299 * MB), 500 * MB, 300 * MB).unwrap_err(),
            "the system has 299 MB available, under 300 MB"
        );
    }

    #[test]
    fn available_memory_is_read_from_meminfo() {
        let text = "MemTotal:        1885444 kB\nMemFree:          691200 kB\nMemAvailable:    1065984 kB\n";
        assert_eq!(mem_available(text), Some(1_065_984 * 1024));
        assert_eq!(mem_available("MemTotal: 1885444 kB\n"), None);
        assert_eq!(available().is_some(), cfg!(target_os = "linux"));
    }

    #[test]
    fn room_is_asked_of_the_memory_in_use_now() {
        let Some(_) = resident() else { return }; // Not Linux.
        let mut b = budget(1);
        assert!(b.room().unwrap_err().contains("over the 0 MB budget"));
        // Whatever the last check found, room again is room.
        b.memory.over = true;
        b.memory.limit = u64::MAX;
        assert_eq!(b.room(), fits(None, None, available(), 0, 0));
    }

    #[test]
    fn a_past_page_is_kept_while_half_the_budget_is_free() {
        let Some(now) = resident() else { return }; // Not Linux.
        if available().is_some_and(|a| a < 2 * SYSTEM_MIN) {
            return;
        }
        assert!(budget(now * 4).room_for_past());
        let b = budget(now * 3 / 2);
        assert!(b.room().is_ok() && !b.room_for_past(), "room for a page, but not for a past one too");
    }

    #[test]
    fn what_a_closed_page_held_on_the_gpu_doesnt_count() {
        let mut b = budget(u64::MAX / 2);
        b.page_closed();
        assert_eq!(b.on_gpu(), None);
        b.trim_gpu();
        assert!(b.trim_gpu_at.is_some(), "not yet");
        b.trim_gpu_at = Some(Instant::now());
        b.trim_gpu();
        assert!(b.trim_gpu_at.is_none());
        assert_eq!(b.on_gpu(), crate::gpu::held());
    }

    #[test]
    fn going_over_the_budget_is_reported_once() {
        let Some(_) = resident() else { return };
        let mut b = budget(1);
        assert!(b.check().is_some(), "over: said");
        b.checked = None;
        assert!(b.check().is_none(), "still over: said already");
    }
}
