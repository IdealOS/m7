//! How much memory browser-host may hold: a budget it keeps to by refusing new
//! pages once over it, and logs when pages push it over. It also refuses new
//! pages while the whole system is short of memory, whoever holds it. The Pi 4 has
//! 1.8 GB and no swap, about 1 GB of it free with the desktop up; one heavy page
//! can take 250 MB, and pages already open keep growing (four took 737 MB, which
//! left the Pi about 100 MB; #519).
//!
//! `BROWSER_HOST_MEMORY_MB` sets the budget (500 by default).

use std::time::{Duration, Instant};

/// The budget unless `BROWSER_HOST_MEMORY_MB` says otherwise.
const DEFAULT_MB: u64 = 500;

/// A new page needs at least this much memory available in the whole system: room
/// for one heavy page, and some left for everything else.
const SYSTEM_MIN: u64 = 300 << 20;

/// How often resident memory is read while pages are open.
const CHECK_EVERY: Duration = Duration::from_secs(2);

pub struct Budget {
    pub limit: u64,
    checked: Option<Instant>,
    /// Over the budget at the last check, which was logged.
    over: bool,
}

impl Budget {
    pub fn from_env() -> Budget {
        let mb =
            std::env::var("BROWSER_HOST_MEMORY_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_MB);
        Budget { limit: mb * 1024 * 1024, checked: None, over: false }
    }

    /// Whether a new page may open now, from what's in use at this moment: not
    /// while over the budget, nor while the system is short of memory. Before
    /// saying no, memory freed by pages just closed is handed back. An error says
    /// which limit it was.
    pub fn room(&self) -> Result<(), String> {
        let now = || fits(resident(), available(), self.limit);
        now().or_else(|_| {
            crate::malloc::trim();
            now()
        })
    }

    /// Read resident memory every [`CHECK_EVERY`]: when it first goes over the
    /// budget, freed memory is handed back, and if that isn't enough, the bytes
    /// held are returned for the caller to log. Quiet until it's back under.
    pub fn check(&mut self) -> Option<u64> {
        if self.checked.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
            return None;
        }
        self.checked = Some(Instant::now());
        let mut r = resident()?;
        if r > self.limit && !self.over {
            crate::malloc::trim();
            r = resident()?;
        }
        let was = self.over;
        self.over = r > self.limit;
        (self.over && !was).then_some(r)
    }
}

/// Whether a page fits with `resident` bytes held here, of a budget of `limit`,
/// and `available` in the system. What isn't known (not on Linux) isn't checked.
fn fits(resident: Option<u64>, available: Option<u64>, limit: u64) -> Result<(), String> {
    if let Some(r) = resident.filter(|r| *r > limit) {
        return Err(format!("{} MB in use, over the {} MB budget", r >> 20, limit >> 20));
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

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    #[test]
    fn a_page_fits_under_the_budget_with_the_system_not_short() {
        assert_eq!(fits(Some(500 * MB), Some(300 * MB), 500 * MB), Ok(()), "at both limits");
        assert_eq!(fits(None, None, 500 * MB), Ok(()), "nothing known: not Linux");
    }

    #[test]
    fn a_refusal_says_which_limit_it_was() {
        assert_eq!(
            fits(Some(501 * MB), Some(1000 * MB), 500 * MB).unwrap_err(),
            "501 MB in use, over the 500 MB budget"
        );
        assert_eq!(
            fits(Some(100 * MB), Some(299 * MB), 500 * MB).unwrap_err(),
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
        let mut b = Budget { limit: 1, checked: None, over: false };
        assert!(b.room().unwrap_err().contains("over the 0 MB budget"));
        // Whatever the last check found, room again is room.
        b.over = true;
        b.limit = u64::MAX;
        assert_eq!(b.room(), fits(None, available(), b.limit));
    }

    #[test]
    fn going_over_the_budget_is_reported_once() {
        let Some(_) = resident() else { return };
        let mut b = Budget { limit: 1, checked: None, over: false };
        assert!(b.check().is_some(), "over: said");
        b.checked = None;
        assert!(b.check().is_none(), "still over: said already");
    }
}
