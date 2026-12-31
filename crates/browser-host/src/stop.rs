//! Which page to stop when browser-host is over its memory limit ([`crate::budget`]).
//!
//! Servo runs every page in this one process, but its memory report names the page
//! most of its parts belong to: scripts, layout, the image cache. Not all of them:
//! what a script holds in large buffers, or pictures handed to the renderer, belongs
//! to no page there. A page that grows does show some of it, so the page blamed is
//! the one that grew most since a report made as pages went over the budget, and not
//! the largest, which may only be a heavy one that sits still.
//!
//! Each page's script thread answers for itself, between scripts. One in the middle
//! of a script that never ends doesn't, so there's no report, and no page to stop.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use servo::Servo;
use servo::profile_traits::mem::MemoryReportResult;
use servo_base::generic_channel::GenericCallback;

use crate::Waker;

/// What each page holds, by its id: its address, and bytes.
pub type Held = HashMap<String, (String, u64)>;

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

/// The page that grew most from `before` to `now`. One that wasn't there before, or
/// was elsewhere, grew from nothing. None if none grew.
pub fn grew_most(before: &Held, now: &Held) -> Option<String> {
    let grown = now.iter().map(|(id, (url, held))| {
        let was = before.get(id).filter(|(at, _)| at == url).map_or(0, |(_, held)| *held);
        (held.saturating_sub(was), id)
    });
    grown.filter(|(by, _)| *by > 0).max().map(|(_, id)| id.clone())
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

    #[test]
    fn the_page_that_grew_is_picked_not_the_largest() {
        let before = held(&[("1", "news", 200), ("2", "leak", 5)]);
        let now = held(&[("1", "news", 210), ("2", "leak", 50)]);
        assert_eq!(grew_most(&before, &now).as_deref(), Some("2"));
        assert_eq!(grew_most(&Held::new(), &now).as_deref(), Some("1"), "nothing to go by: the largest");
    }

    #[test]
    fn a_page_that_went_elsewhere_grew_from_nothing() {
        let before = held(&[("1", "news", 200), ("2", "other", 90)]);
        let now = held(&[("1", "leak", 60), ("2", "other", 100)]);
        assert_eq!(grew_most(&before, &now).as_deref(), Some("1"));
        assert_eq!(grew_most(&now, &now), None, "none grew");
    }
}
