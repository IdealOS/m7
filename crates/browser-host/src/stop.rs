//! Which page to stop when browser-host is over its memory limit ([`crate::budget`]).
//!
//! Servo runs every page in this one process, but its memory report names the page
//! most of its parts belong to: scripts, layout, the image cache. So a report is made
//! as pages go over the budget, and another over the limit, and the page that grew
//! most in between is stopped: not the largest, which may only be a heavy one that
//! sits still.
//!
//! Not everything is in the report: large buffers a script holds aren't, and pictures
//! handed to the renderer belong to no page there. And each page's script thread
//! answers for itself, between scripts, so there's no report at all while one is in a
//! script that never ends. When the report doesn't account for what memory grew by,
//! the page stopped is the last that loaded, as all was well before it. That may be
//! the wrong one: if memory doesn't come back, the next is stopped.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use servo::Servo;
use servo::profile_traits::mem::MemoryReportResult;
use servo_base::generic_channel::GenericCallback;

use crate::Waker;

/// What each page holds, by its id: its address, and bytes.
pub type Held = HashMap<String, (String, u64)>;

/// What was held at a time: by each page, and in all.
#[derive(Default)]
pub struct Before {
    pub pages: Held,
    pub all: u64,
}

/// Parts of a report: whose they are, and bytes.
type Parts = Vec<(String, u64)>;

/// A report asked of Servo.
pub struct Report(Arc<Mutex<Option<Parts>>>);

impl Report {
    /// Ask for one; `waker` is woken when it's here.
    pub fn ask(servo: &Servo, waker: Waker) -> Option<Report> {
        let parts = Arc::new(Mutex::new(None));
        let to = parts.clone();
        let done = GenericCallback::new(move |result| {
            if let Ok(result) = result {
                *to.lock().expect("not poisoned") = Some(read(result));
                waker.wake();
            }
        });
        servo.create_memory_report(done.ok()?);
        Some(Report(parts))
    }

    /// What it says `pages` (their ids and addresses) hold, once it's here.
    pub fn held(&self, pages: impl Iterator<Item = (String, String)>) -> Option<Held> {
        let parts = self.0.lock().expect("not poisoned");
        let parts = parts.as_ref()?;
        Some(pages.map(|(id, url)| (id, (url.clone(), held_by(parts, &url)))).collect())
    }
}

fn read(result: MemoryReportResult) -> Parts {
    let reports = result.results.into_iter().flat_map(|process| process.reports);
    reports.filter_map(|r| Some((r.path.into_iter().next()?, r.size as u64))).collect()
}

/// What the page at `url` holds, of `parts`. Theirs are named "url(ADDRESS)", or
/// "url(ADDRESS, ADDRESS)" where a script thread has several documents.
fn held_by(parts: &Parts, url: &str) -> u64 {
    let its = |name: &str| {
        let of = name.strip_prefix("url(").and_then(|n| n.strip_suffix(')'));
        of.is_some_and(|of| of.split(", ").any(|u| u == url))
    };
    parts.iter().filter(|(name, _)| its(name)).map(|(_, size)| size).sum()
}

/// The page that grew most from `before` to `now`, with `all` held in all, if it
/// accounts for a third of what that grew by: a page's own parts are about half of what
/// it takes. One that wasn't there before, or was elsewhere, grew from nothing.
pub fn grew_most(before: &Before, now: &Held, all: u64) -> Option<String> {
    let least = (all.saturating_sub(before.all) / 3).max(1);
    let before = &before.pages;
    let grown = now.iter().map(|(id, (url, held))| {
        let was = before.get(id).filter(|(at, _)| at == url).map_or(0, |(_, held)| *held);
        (held.saturating_sub(was), id)
    });
    grown.filter(|(by, _)| *by >= least).max().map(|(_, id)| id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(pages: &[(&str, &str, u64)]) -> Held {
        pages.iter().map(|(id, url, n)| (id.to_string(), (url.to_string(), *n))).collect()
    }

    #[test]
    fn a_page_holds_the_parts_that_name_it() {
        let parts: Parts = [
            ("url(https://a.example/)", 5),
            ("url(https://ads.example/, https://a.example/)", 7),
            ("url(https://a.example/more)", 100),
            ("webrender", 1000),
        ]
        .map(|(name, size)| (name.to_owned(), size))
        .to_vec();
        assert_eq!(held_by(&parts, "https://a.example/"), 12);
        assert_eq!(held_by(&parts, "https://b.example/"), 0);
    }

    fn before(pages: &[(&str, &str, u64)], all: u64) -> Before {
        Before { pages: held(pages), all }
    }

    #[test]
    fn the_page_that_grew_is_picked_not_the_largest() {
        let was = before(&[("1", "news", 200), ("2", "leak", 5)], 500);
        let now = held(&[("1", "news", 210), ("2", "leak", 150)]);
        assert_eq!(grew_most(&was, &now, 750).as_deref(), Some("2"));
    }

    #[test]
    fn none_is_picked_when_the_report_doesnt_account_for_it() {
        let was = before(&[("1", "news", 200), ("2", "leak", 45)], 500);
        let now = held(&[("1", "news", 210), ("2", "leak", 45)]);
        assert_eq!(grew_most(&was, &now, 750), None);
        assert_eq!(grew_most(&Before::default(), &now, 750), None, "nothing to go by");
        assert_eq!(grew_most(&was, &was.pages, 500), None, "none grew");
    }

    #[test]
    fn a_page_that_went_elsewhere_grew_from_nothing() {
        let was = before(&[("1", "news", 200), ("2", "other", 90)], 500);
        let now = held(&[("1", "leak", 160), ("2", "other", 100)]);
        assert_eq!(grew_most(&was, &now, 750).as_deref(), Some("1"));
    }
}
