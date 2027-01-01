//! Find in page: an html node's app sets its `find` (`{text, at}`), and the
//! page highlights every match of the text, ignoring case, the current one
//! (`at`) more strongly, scrolled into view. The node shows them as `_found`
//! rectangles, `[x, y, w, h, current]` from its top left, measured against
//! `_found_for` as a selection is (see `readtext`), so a page laid out again
//! finds them again rather than highlighting the wrong words. The app hears
//! how many there are, and which is current, as a `found` event.

use super::*;
use crate::html::{Item, Join, TextFlow};
use readtext::{Spot, join};

/// The most matches a page highlights.
const MAX_MATCHES: usize = 1000;

/// What a page was asked to find, and what was found for it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Finding {
    text: String,
    at: usize,
    /// What the matches were measured against (`readtext`'s shape), or none
    /// before the page was laid out.
    shape: Option<[f64; 2]>,
    /// What the app was last told: how many, and the current one.
    told: Option<(usize, usize)>,
}

impl Desktop {
    /// Find `text` in html page `node` (stop finding, if it's empty), with
    /// match `at` the current one, scrolled into view.
    pub(super) fn find_in_page(&mut self, node: NodeId, text: String, at: usize) {
        if self.kind(node) != Some(NodeKind::Html) {
            return;
        }
        if text.trim().is_empty() {
            let told = self.finds.remove(&node).and_then(|f| f.told);
            self.set(node, json!({"_found": Value::Null, "_found_for": Value::Null}));
            if told.is_some_and(|t| t != (0, 0)) {
                self.event(node, "found", json!({"count": 0, "at": 0}));
            }
            return;
        }
        let told = self.finds.get(&node).and_then(|f| f.told);
        self.finds.insert(node, Finding { text, at, shape: None, told });
        self.show_found(node, true);
    }

    /// Find again in each page laid out again since its matches were found
    /// (a new width, a new doc, its pictures in). Each frame.
    pub(super) fn refind(&mut self) {
        if self.finds.is_empty() {
            return;
        }
        let stale: Vec<NodeId> = self
            .finds
            .iter()
            .filter(|(node, f)| self.scene.node(**node).is_none() || self.read_shape(**node) != f.shape)
            .map(|(node, _)| *node)
            .collect();
        for node in stale {
            if self.scene.node(node).is_none() {
                self.finds.remove(&node);
            } else {
                self.show_found(node, false);
            }
        }
    }

    /// Measure and show `node`'s matches; with `reveal`, scroll the current
    /// one into view.
    fn show_found(&mut self, node: NodeId, reveal: bool) {
        let Some(mut finding) = self.finds.get(&node).cloned() else { return };
        let Some(shape) = self.read_shape(node) else {
            // Not laid out yet: found once it is (`refind`).
            return;
        };
        finding.shape = Some(shape);
        let matches = self.page_matches(node, &finding.text);
        let count = matches.len();
        let at = if count == 0 { 0 } else { finding.at.min(count - 1) };
        let mut rects = Vec::new();
        let mut current: Option<(f32, f32)> = None;
        for (i, (a, b)) in matches.into_iter().enumerate() {
            for r in self.read_rects(node, shape[0] as f32, a, b) {
                if i == at {
                    current = Some(current.map_or((r.y, r.y + r.h), |(t, b)| (t.min(r.y), b.max(r.y + r.h))));
                }
                rects.push(json!([r.x, r.y, r.w, r.h, (i == at) as u8]));
            }
        }
        self.set(node, json!({"_found": rects, "_found_for": shape}));
        if reveal && let Some((top, bottom)) = current {
            self.reveal_in_scroll(node, top, bottom, false);
        }
        if finding.told != Some((count, at)) {
            finding.told = Some((count, at));
            self.event(node, "found", json!({"count": count, "at": at}));
        }
        self.finds.insert(node, finding);
    }

    /// Where `text` is in html page `node`, ignoring case, as a page's text is
    /// copied (runs joined by spaces and new lines, which a space in `text`
    /// matches): from and to, in document order.
    fn page_matches(&self, node: NodeId, text: &str) -> Vec<(Spot, Spot)> {
        let Some(laid) = self.scene.html_laid(node) else { return Vec::new() };
        let needle: Vec<char> = fold(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        if needle.is_empty() {
            return Vec::new();
        }
        // The page's text, a character at a time, each with where it is. What
        // joins runs (a space, a new line) is where the run before it ends.
        let flow = TextFlow::of(&laid.doc, laid.doc.band(laid.width));
        let mut hay: Vec<char> = Vec::new();
        let mut spots: Vec<Spot> = Vec::new();
        let mut last: Option<(usize, usize)> = None;
        for (i, item) in laid.items.iter().enumerate() {
            let Item::Text { text, .. } = item else { continue };
            let generated = laid.source(i).and_then(|s| laid.doc.nodes.get(s as usize)).is_none_or(|n| {
                !matches!(n.kind, simplehtml::Kind::Text(_) | simplehtml::Kind::Placeholder(_))
            });
            if generated {
                continue;
            }
            if let Some((prev, len)) = last
                && join(&flow, laid, prev, i) != Join::Nothing
                && hay.last().is_some_and(|c| *c != ' ')
            {
                hay.push(' ');
                spots.push(Spot { item: prev, at: len });
            }
            let chars = fold(text);
            for (k, c) in chars.iter().enumerate() {
                // Runs of spaces are one, as the needle's are.
                if c.is_whitespace() && hay.last() == Some(&' ') {
                    continue;
                }
                hay.push(if c.is_whitespace() { ' ' } else { *c });
                spots.push(Spot { item: i, at: k });
            }
            last = Some((i, chars.len()));
        }
        let mut out = Vec::new();
        let mut from = 0;
        while from + needle.len() <= hay.len() && out.len() < MAX_MATCHES {
            if hay[from..from + needle.len()] == needle[..] {
                let end = spots[from + needle.len() - 1];
                out.push((spots[from], Spot { item: end.item, at: end.at + 1 }));
                from += needle.len();
            } else {
                from += 1;
            }
        }
        out
    }
}

/// `text`'s characters in lower case, one for one, so places in it are places
/// in the text.
fn fold(text: &str) -> Vec<char> {
    text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}
