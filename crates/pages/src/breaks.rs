//! Where a long page is split.
//!
//! A page ends as low as it can without cutting through a line of text or a picture,
//! nor, where that doesn't leave much of it empty, through a table's row, a small box
//! with a border or background (a button, a note), or between a heading and the first
//! line under it. Something taller than a page is cut, as there's no other way.

use simplehtml::layout::{Layout, Paint};
use simplehtml::style::Display;
use simplehtml::{Doc, NodeId, Role};

/// A stretch of the long page: its top and bottom.
pub type Span = (f32, f32);

/// What's on the long page, as far as splitting it goes.
#[derive(Debug, Default)]
pub struct Marks {
    /// Lines of text.
    pub lines: Vec<Span>,
    /// Pictures no taller than a page.
    pub pictures: Vec<Span>,
    /// What's kept whole if it can be.
    pub wholes: Vec<Span>,
    /// Everything drawn.
    pub ink: Vec<Span>,
}

impl Marks {
    /// Add a laid-out document's, for pages `page` of its pixels tall. `place` is where
    /// one of its heights is on the long page.
    pub fn add(&mut self, doc: &Doc, layout: &Layout, page: f32, place: impl Fn(f32) -> f32) {
        let mut lines: Vec<Span> = Vec::new();
        let mut wholes: Vec<Span> = Vec::new();
        for p in &layout.paints {
            match p {
                Paint::Text { y, font, text, .. } if !text.trim().is_empty() => {
                    // Its letters, not their line: in lines set close together, lines'
                    // boxes overlap, and there'd be nowhere to break.
                    lines.push((y - font.size * 0.78, y + font.size * 0.22));
                }
                Paint::Image { rect, .. } => {
                    let span = (rect.y, rect.y + rect.h);
                    self.ink.push((place(span.0), place(span.1)));
                    if rect.h > 0.0 && rect.h <= page {
                        self.pictures.push((place(span.0), place(span.1)));
                    }
                }
                Paint::Fill { rect, .. } | Paint::Border { rect, .. } | Paint::Line { rect, .. } => {
                    if rect.h > 0.0 {
                        self.ink.push((place(rect.y), place(rect.y + rect.h)));
                    }
                    if rect.h <= page / 4.0 {
                        wholes.push((rect.y, rect.y + rect.h));
                    }
                }
                _ => {}
            }
        }
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        let band = doc.band(layout.width);
        for (&id, rect) in &layout.boxes {
            let Some(node) = doc.nodes.get(id as usize) else { continue };
            let mut span = (rect.y, rect.y + rect.h);
            if let Role::Heading(_) = node.role {
                // With the first line under it.
                let next = lines.partition_point(|l| l.0 < span.1 - 1.0);
                if let Some(next) = lines.get(next) {
                    span.1 = span.1.max(next.1);
                }
            } else if doc.style(id, band).display != Display::TableRow {
                continue;
            }
            if span.1 - span.0 <= page / 3.0 {
                wholes.push(span);
            }
        }
        // Rows have no boxes of their own: their cells' together.
        for (id, node) in doc.nodes.iter().enumerate() {
            if doc.style(id as NodeId, band).display != Display::TableRow {
                continue;
            }
            let cells = node.children.iter().filter_map(|c| layout.boxes.get(c));
            let span = cells.fold((f32::MAX, f32::MIN), |s, c| (s.0.min(c.y), s.1.max(c.y + c.h)));
            if span.1 > span.0 && span.1 - span.0 <= page / 3.0 {
                wholes.push(span);
            }
        }
        let there = |s: &Span| (place(s.0), place(s.1));
        self.ink.extend(lines.iter().map(there));
        self.lines.extend(lines.iter().map(there));
        self.wholes.extend(wholes.iter().map(there));
    }
}

/// How much of a page must be used for what's only better whole to be kept whole.
const USED: f32 = 0.5;
/// Rounding.
const NEAR: f32 = 0.05;

/// Split a long page into pages `height` tall: each one's top and bottom. There's
/// always one. More than `most` is an error.
pub fn pages(marks: &Marks, height: f32, most: usize) -> Result<Vec<Span>, String> {
    let mut ink = marks.ink.clone();
    ink.retain(|s| s.0.is_finite() && s.1.is_finite());
    ink.sort_by(|a, b| a.0.total_cmp(&b.0));
    let end = ink.iter().fold(0.0_f32, |e, s| e.max(s.1));
    let lists = [&marks.lines, &marks.pictures, &marks.wholes].map(|l| {
        let mut l: Vec<Span> = l.iter().copied().filter(|s| s.1 - s.0 <= height).collect();
        l.sort_by(|a, b| a.0.total_cmp(&b.0));
        l
    });
    // The lowest break at or above `at` that cuts none of the first `n` lists.
    let clear = |at: f32, n: usize| {
        let mut at = at;
        loop {
            let before = at;
            for list in &lists[..n] {
                let from = list.partition_point(|s| s.0 <= at - height);
                let to = list.partition_point(|s| s.0 < at - NEAR);
                // The topmost that's cut; what it uncovers is looked at next time round.
                if let Some(s) = list[from..to].iter().find(|s| s.1 > at + NEAR) {
                    at = s.0;
                }
            }
            if at == before {
                return at;
            }
        }
    };
    let mut out = Vec::new();
    let mut top = 0.0;
    // The furthest down anything that starts above the next ink reaches.
    let (mut next, mut reach) = (0, f32::MIN);
    loop {
        if out.len() >= most {
            return Err(format!("it's over {most} pages"));
        }
        if end - top <= height + NEAR {
            out.push((top, end.max(top)));
            return Ok(out);
        }
        let full = top + height;
        let bottom = [(3, USED), (2, 0.0), (1, 0.0)]
            .into_iter()
            .map(|(n, used)| (clear(full, n), used))
            .find(|&(at, used)| at > top + (height * used).max(1.0))
            .map_or(full, |(at, _)| at);
        out.push((top, bottom));
        // The space between what's above the break and what's below isn't kept.
        while next < ink.len() && ink[next].0 < bottom - NEAR {
            reach = reach.max(ink[next].1);
            next += 1;
        }
        top = match ink.get(next) {
            Some(s) if reach <= bottom + NEAR => s.0.max(bottom),
            _ => bottom,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simplehtml::layout::{FixedMeasure, layout};

    fn marks(html: &str) -> Marks {
        let doc = simplehtml::normalize(html);
        let l = layout(&doc, 600.0, &mut FixedMeasure, &|_| None);
        let mut m = Marks::default();
        m.add(&doc, &l, 400.0, |y| y);
        m
    }

    /// The pages of `html` at 600 × 400, checked: in order, none too tall, and nothing
    /// in `lines` cut.
    fn split(html: &str) -> (Marks, Vec<Span>) {
        let m = marks(html);
        let p = pages(&m, 400.0, 100).unwrap();
        for w in p.windows(2) {
            assert!(w[0].1 <= w[1].0 && w[0].0 < w[0].1, "{p:?}");
        }
        assert!(p.iter().all(|s| s.1 - s.0 <= 400.1), "{p:?}");
        for l in &m.lines {
            assert_eq!(
                p.iter().filter(|s| l.0 >= s.0 - 0.1 && l.1 <= s.1 + 0.1).count(),
                1,
                "{l:?} in {p:?}"
            );
        }
        (m, p)
    }

    #[test]
    fn lines_are_never_cut() {
        for size in [9, 14, 23, 31] {
            let words = "word ".repeat(2000);
            let (_, p) = split(&format!("<p style='font-size:{size}px'>{words}</p>"));
            assert!(p.len() > 2);
            assert!(p[..p.len() - 1].iter().all(|s| s.1 - s.0 > 340.0), "pages are full: {p:?}");
        }
    }

    #[test]
    fn a_picture_goes_whole_onto_the_next_page() {
        let (m, p) = split(&format!("{}<img src=x width=300 height=350>", "<p>Text.</p>".repeat(5)));
        assert_eq!((p.len(), m.pictures.len()), (2, 1));
        assert_eq!(p[1].0, m.pictures[0].0);
        // One taller than a page has to be cut.
        let (_, p) = split("<img src=x width=300 height=1000>");
        assert_eq!(p.len(), 3);
    }

    #[test]
    fn rows_stay_whole_unless_theyre_big() {
        let row = "<tr><td>One<br>two<br>three<td>Four";
        let (m, p) = split(&format!("<table>{}</table>", row.repeat(30)));
        assert!(p.len() > 2);
        assert!(m.wholes.len() >= 30);
        for s in &p[..p.len() - 1] {
            assert!(!m.wholes.iter().any(|w| w.0 < s.1 - 0.1 && w.1 > s.1 + 0.1), "{s:?} ends in no row");
        }
        // Laid out with a table, as emails are: its row is the whole page.
        split(&format!("<table><tr><td>{}</table>", "<p>Text.</p>".repeat(100)));
    }

    #[test]
    fn a_heading_stays_with_whats_under_it() {
        for before in 0..14 {
            let html =
                format!("{}<h2>Heading</h2>{}", "<p>Text.</p>".repeat(before), "<p>More.</p>".repeat(20));
            let (m, p) = split(&html);
            let heading = m.lines.iter().position(|l| l.1 - l.0 > 20.0).expect("the biggest text");
            let page = |l: Span| p.iter().position(|s| l.0 >= s.0 - 0.1 && l.1 <= s.1 + 0.1);
            assert_eq!(page(m.lines[heading]), page(m.lines[heading + 1]), "after {before}");
        }
    }

    #[test]
    fn empty_pages_arent_made() {
        assert_eq!(split("").1.len(), 1);
        assert_eq!(split("<p>Hello</p><div style='height:3000px'></div>").1.len(), 1);
        let (m, p) = split("<p>Hello</p><div style='height:3000px'></div><p>Bye</p>");
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].0, m.lines[1].0);
        assert!(pages(&marks("<img src=x height=5000>"), 400.0, 5).is_err());
    }
}
