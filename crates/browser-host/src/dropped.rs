//! Hidden pages dropped when memory is short: what's kept of one (its address, how
//! far down it was, what was typed in it, and where Back and Forward go), and which
//! goes first. [`crate::host`] loads it again once it's to be seen.

use std::time::{Duration, Instant};

use url::Url;

/// How long a page has been hidden before it's dropped: not one whose window was
/// put away for a moment.
pub const HIDDEN_FOR: Duration = Duration::from_secs(10);

/// How long a page has to say what to keep of it. One that doesn't isn't dropped:
/// something typed in it might be lost.
pub const SAVE_WAIT: Duration = Duration::from_secs(3);

/// How long a page that said no, or nothing, is left alone.
pub const ASK_AGAIN: Duration = Duration::from_secs(60);

/// The most addresses kept each way.
const MOST: usize = 50;

/// Which of the hidden pages to drop: of those hidden for at least `least`, the one
/// hidden longest. Each is its id, since when it's hidden, and whether it may be
/// asked now.
pub fn pick<'a>(
    pages: impl Iterator<Item = (&'a str, Instant, bool)>,
    now: Instant,
    least: Duration,
) -> Option<&'a str> {
    pages
        .filter(|(_, since, ask)| *ask && now.saturating_duration_since(*since) >= least)
        .min_by_key(|(_, since, _)| *since)
        .map(|(id, _, _)| id)
}

/// Where Back and Forward go beyond what the page's view knows: a view made again
/// starts with only its own address.
#[derive(Default, Debug, PartialEq)]
pub struct Trail {
    before: Vec<Url>,
    after: Vec<Url>,
}

impl Trail {
    /// Take in the history of a view about to go: `entries`, showing number `current`.
    pub fn keep(&mut self, entries: &[Url], current: usize) {
        if entries.is_empty() {
            return;
        }
        let current = current.min(entries.len() - 1);
        self.before.extend_from_slice(&entries[..current]);
        self.before.drain(..self.before.len().saturating_sub(MOST));
        self.after.splice(..0, entries[current + 1..].iter().cloned());
        self.after.truncate(MOST);
    }

    /// The view went somewhere new (it has `entries` addresses now), so what was
    /// ahead of the page it started with is gone.
    pub fn moved(&mut self, entries: usize) {
        if entries > 1 {
            self.after.clear();
        }
    }

    /// Go back past the view's first address, from `here`.
    pub fn back(&mut self, here: Option<Url>) -> Option<Url> {
        let to = self.before.pop()?;
        self.after.splice(..0, here);
        Some(to)
    }

    /// Go forward past the view's last address, from `here`.
    pub fn forward(&mut self, here: Option<Url>) -> Option<Url> {
        if self.after.is_empty() {
            return None;
        }
        self.before.extend(here);
        Some(self.after.remove(0))
    }

    pub fn has_before(&self) -> bool {
        !self.before.is_empty()
    }

    pub fn has_after(&self) -> bool {
        !self.after.is_empty()
    }
}

/// What a page answers [`SAVE`] with.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// What to keep of it, for [`restore_script`].
    Saved(String),
    /// It's not to be dropped, and why.
    Keep(String),
}

impl Answer {
    pub fn from_text(text: String) -> Answer {
        match text.strip_prefix("keep: ") {
            Some(why) => Answer::Keep(why.to_owned()),
            None => Answer::Saved(text),
        }
    }
}

/// A script whose value is text for [`Answer::from_text`]. A page shouldn't be
/// dropped if it's playing sound, if it would ask before it's left (it's told
/// it's being left, to find out), or if it holds something that can't be put back
/// (a typed password, a chosen file, an editor of its own).
pub const SAVE: &str = r#"(() => {
const fields = Array.from(document.querySelectorAll("input, textarea, select"));
const secret = (e) => (e.type === "password" || e.type === "file") && e.value !== "";
if (fields.some(secret)) return "keep: a password or a file is in it";
const heard = (e) => !e.paused && !e.ended && !e.muted && e.volume > 0 && e.currentTime > 0;
if (Array.from(document.querySelectorAll("video, audio")).some(heard)) return "keep: it's playing sound";
const editor = (e) => e.isContentEditable !== false && e.getClientRects().length > 0;
if (document.designMode === "on" || Array.from(document.querySelectorAll("[contenteditable]:not([contenteditable=false])")).some(editor))
  return "keep: it has an editor";
const leave = document.createEvent("BeforeUnloadEvent");
leave.initEvent("beforeunload", false, true);
window.dispatchEvent(leave);
if (leave.defaultPrevented || leave.returnValue) return "keep: it asks before it's left";
const kept = [];
fields.forEach((e, i) => {
  if (e.type === "hidden") return;
  const who = [i, e.tagName, e.type, e.name];
  if (e.type === "checkbox" || e.type === "radio") {
    if (e.checked !== e.defaultChecked) kept.push([...who, e.checked]);
  } else if (e.tagName === "SELECT") {
    kept.push([...who, Array.from(e.options, (o) => o.selected)]);
  } else if (e.value !== e.defaultValue) {
    kept.push([...who, e.value]);
  }
});
return JSON.stringify({ x: window.scrollX, y: window.scrollY, fields: kept });
})()"#;

/// A script that puts back `saved`, what [`SAVE`] gave. Values go in as
/// [`crate::fill`] puts them. A page that's still growing is scrolled again for a
/// few seconds, unless the person has scrolled it meanwhile.
pub fn restore_script(saved: &str) -> String {
    // A JSON string is a JavaScript string literal, quotes and all.
    let saved = serde_json::to_string(saved).expect("a string serializes");
    format!(
        r#"((text) => {{
const saved = JSON.parse(text);
const fields = Array.from(document.querySelectorAll("input, textarea, select"));
for (const [i, tag, type, name, value] of saved.fields) {{
  const e = fields[i];
  if (!e || e.tagName !== tag || e.type !== type || e.name !== name) continue;
  if (type === "checkbox" || type === "radio") {{
    if (e.checked !== value) e.click();
    continue;
  }}
  if (tag === "SELECT") {{
    if (e.options.length !== value.length || value.every((on, n) => e.options[n].selected === on)) continue;
    value.forEach((on, n) => {{ e.options[n].selected = on; }});
  }} else {{
    const of = tag === "TEXTAREA" ? HTMLTextAreaElement : HTMLInputElement;
    Object.getOwnPropertyDescriptor(of.prototype, "value").set.call(e, value);
  }}
  e.dispatchEvent(new Event("input", {{ bubbles: true }}));
  e.dispatchEvent(new Event("change", {{ bubbles: true }}));
}}
let at = window.scrollY, tries = 0;
const scroll = () => {{
  if (window.scrollY !== at) return;
  window.scrollTo(saved.x, saved.y);
  at = window.scrollY;
  if (at < Math.floor(saved.y) && ++tries < 10) setTimeout(scroll, 500);
}};
scroll();
}})({saved})"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(names: &str) -> Vec<Url> {
        names.chars().map(|c| Url::parse(&format!("https://{c}.test/")).unwrap()).collect()
    }
    fn url(name: &str) -> Url {
        urls(name).remove(0)
    }

    #[test]
    fn the_page_hidden_longest_goes_first() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let pages = [("1", at(5), true), ("2", at(2), true), ("3", at(0), false), ("4", at(19), true)];
        let pick = |now, least| pick(pages.iter().copied(), at(now), least);
        assert_eq!(pick(20, HIDDEN_FOR), Some("2"), "3 said no a moment ago");
        assert_eq!(pick(11, HIDDEN_FOR), None, "none for long enough");
        assert_eq!(pick(11, Duration::ZERO), Some("2"));
    }

    #[test]
    fn back_and_forward_outlast_the_view() {
        let mut t = Trail::default();
        assert_eq!(t.back(Some(url("a"))), None);
        t.keep(&urls("abcd"), 2);
        assert!(t.has_before() && t.has_after());
        assert_eq!(t.back(Some(url("c"))), Some(url("b")));
        assert_eq!(t.forward(Some(url("b"))), Some(url("c")));
        assert_eq!(t.forward(Some(url("c"))), Some(url("d")));
        assert_eq!(t.forward(Some(url("d"))), None);
        assert_eq!(t.before, urls("abc"), "a refused move changes nothing");
    }

    #[test]
    fn a_second_view_adds_to_the_first() {
        let mut t = Trail::default();
        t.keep(&urls("abc"), 1);
        t.moved(1);
        assert!(t.has_after(), "it only loaded its first page");
        t.moved(2);
        assert!(!t.has_after(), "it went somewhere new");
        t.keep(&urls("bxy"), 1);
        assert_eq!((t.before, t.after), (urls("ab"), urls("y")));
        let mut long = Trail::default();
        for _ in 0..40 {
            long.keep(&urls("abc"), 2);
        }
        assert_eq!(long.before.len(), MOST);
        long.keep(&[], 0);
        assert_eq!(long.before.len(), MOST);
    }

    #[test]
    fn a_page_says_what_to_keep_or_why_not() {
        assert_eq!(Answer::from_text("keep: it's playing".into()), Answer::Keep("it's playing".into()));
        assert_eq!(Answer::from_text("{\"x\":0}".into()), Answer::Saved("{\"x\":0}".into()));
    }

    #[test]
    fn what_was_kept_goes_in_as_a_string_literal() {
        let s = restore_script(r#"{"x":0,"y":3,"fields":[[0,"INPUT","text","q","a\"); alert(1); (\""]]}"#);
        assert!(s.ends_with(r#"alert(1); (\\\"\"]]}")"#), "{s}");
    }
}
