//! How much memory browser-host may hold: a budget it keeps to by refusing new
//! pages once over it, and logs when pages push it over. The Pi 4 has 1.8 GB and
//! no swap, and one heavy page can take 250 MB.
//!
//! `BROWSER_HOST_MEMORY_MB` sets the budget (1024 by default).

use std::time::{Duration, Instant};

/// The budget unless `BROWSER_HOST_MEMORY_MB` says otherwise.
const DEFAULT_MB: u64 = 1024;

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

    /// Whether a new page may open now: not while over the budget.
    pub fn room(&self) -> Result<(), String> {
        match resident() {
            Some(r) if r > self.limit => Err(format!("{} MB in use, over {} MB", r >> 20, self.limit >> 20)),
            _ => Ok(()),
        }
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

    #[test]
    fn a_page_may_open_under_the_budget_and_not_over_it() {
        let Some(r) = resident() else { return }; // Not Linux.
        let roomy = Budget { limit: r * 4, checked: None, over: false };
        assert!(roomy.room().is_ok());
        let tight = Budget { limit: 1, checked: None, over: false };
        assert!(tight.room().unwrap_err().contains("over 0 MB"));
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
