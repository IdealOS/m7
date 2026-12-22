//! Where a page's links are, so they can be clicked in the PDF.
//!
//! The addresses are whatever an email said: only web and mail ones are kept, with no
//! more and no longer than [`MAX_LINKS`] and [`MAX_ADDRESS`]. A link is put over what's
//! drawn of it, so one that's hidden or cut off can't be clicked by mistake.

use rustc_hash::FxHashMap;
use simplehtml::layout::{Layout, Rect};
use simplehtml::{Doc, NodeId};

/// The most links written in one PDF, each line of one counted.
pub const MAX_LINKS: usize = 5_000;
/// The longest address written, in bytes. A longer one is left out: cut short, it
/// would go somewhere else.
pub const MAX_ADDRESS: usize = 4_096;

/// How far apart two pieces of a line may be and still be one, in pixels.
const NEAR: f32 = 1.0;

/// A link, and its boxes: one for each line of its words, or for its picture.
#[derive(Debug)]
pub struct Link {
    pub address: String,
    pub boxes: Vec<Rect>,
}

/// A laid-out document's links.
#[derive(Debug, Default)]
pub struct Links {
    all: Vec<Link>,
    /// Which of `all` each node is in.
    of: FxHashMap<NodeId, usize>,
}

impl Links {
    pub fn new(doc: &Doc, layout: &Layout) -> Links {
        let mut links = Links::default();
        for area in &layout.links {
            // A summary or a button has no address.
            let Some(address) = doc.href(area.link).and_then(address) else { continue };
            links.of.insert(area.node, links.all.len());
            links.all.push(Link { address, boxes: lines(&area.rects) });
        }
        if links.all.is_empty() {
            return links;
        }
        // Each node comes after its parent.
        for (id, node) in doc.nodes.iter().enumerate() {
            let Some(&link) = links.of.get(&(id as NodeId)) else { continue };
            for &child in &node.children {
                if doc.nodes.get(child as usize).is_some_and(|n| n.link.is_none()) {
                    links.of.insert(child, link);
                }
            }
        }
        links
    }

    /// The link `node` is in: its number, and itself.
    pub fn of(&self, node: NodeId) -> Option<(usize, &Link)> {
        let &i = self.of.get(&node)?;
        Some((i, &self.all[i]))
    }
}

impl Link {
    /// Which of its boxes has (`x`, `y`) in it.
    pub fn box_at(&self, x: f32, y: f32) -> Option<usize> {
        self.boxes.iter().position(|r| r.contains(x, y))
    }
}

/// `href` as a PDF may say it, if it's a web or mail address.
fn address(href: &str) -> Option<String> {
    let after = |scheme: &str| {
        let start = href.get(..scheme.len())?;
        start.eq_ignore_ascii_case(scheme).then(|| &href[scheme.len()..])
    };
    let web = after("http://").or_else(|| after("https://"));
    let rest = web.or_else(|| after("mailto:"))?;
    if rest.is_empty() || (web.is_some() && rest.starts_with(['/', '?', '#'])) {
        return None;
    }
    if href.len() > MAX_ADDRESS || href.chars().any(char::is_control) {
        return None;
    }
    // It's written in ASCII.
    let mut out = String::with_capacity(href.len());
    for b in href.bytes() {
        if b.is_ascii_graphic() {
            out.push(b.into());
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    (out.len() <= MAX_ADDRESS).then_some(out)
}

/// `rects`, which layout gives for each word and space, as one for each line.
fn lines(rects: &[Rect]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for &r in rects {
        if let Some(last) = out.last_mut() {
            let shared = (last.y + last.h).min(r.y + r.h) - last.y.max(r.y);
            let beside = (r.x - (last.x + last.w)).abs() < NEAR || (last.x - (r.x + r.w)).abs() < NEAR;
            if beside && shared > last.h.min(r.h) / 2.0 {
                *last = round(*last, r);
                continue;
            }
        }
        out.push(r);
    }
    out
}

/// The box round both.
fn round(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
}

/// What's in both, if anything is.
pub fn shared(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (w, h) = ((a.x + a.w).min(b.x + b.w) - x, (a.y + a.h).min(b.y + b.h) - y);
    (w > 0.0 && h > 0.0).then_some(Rect { x, y, w, h })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_and_mail_addresses_are_kept() {
        for good in ["https://example.com/a?b=c#d", "HTTP://example.com", "mailto:ann@example.com"] {
            assert_eq!(address(good).as_deref(), Some(good));
        }
        for bad in [
            "",
            "#top",
            "page.html",
            "//example.com",
            "http:",
            "https://",
            "https:///etc/passwd",
            "mailto:",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "tel:+15551234",
            "data:text/html,x",
            "app:mail",
            "httpsx://example.com",
            "https://example.com/\n%PDF",
        ] {
            assert_eq!(address(bad), None, "{bad:?}");
        }
        assert_eq!(address("https://example.com/é x").as_deref(), Some("https://example.com/%C3%A9%20x"));
        let long = |n: usize| format!("https://example.com/{}", "a".repeat(n - 20));
        assert!(address(&long(MAX_ADDRESS)).is_some());
        assert_eq!(address(&long(MAX_ADDRESS + 1)), None);
        assert_eq!(address(&format!("https://example.com/{}", "é".repeat(1_000))), None, "once it's written");
    }

    #[test]
    fn words_side_by_side_are_one_box_a_line() {
        let r = |x: f32, y: f32, w: f32| Rect { x, y, w, h: 20.0 };
        let words = [r(50.0, 0.0, 30.0), r(80.0, 0.0, 5.0), r(85.0, 2.0, 15.0), r(0.0, 20.0, 40.0)];
        assert_eq!(lines(&words), [Rect { x: 50.0, y: 0.0, w: 50.0, h: 22.0 }, r(0.0, 20.0, 40.0)]);
        // Right to left, each word is before the last.
        assert_eq!(lines(&[r(50.0, 0.0, 30.0), r(20.0, 0.0, 30.0)]), [r(20.0, 0.0, 60.0)]);
        assert_eq!(lines(&[r(0.0, 0.0, 30.0), r(90.0, 0.0, 30.0)]).len(), 2);
    }
}
