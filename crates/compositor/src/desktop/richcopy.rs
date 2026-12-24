//! Styled text copied from a page (an `html` node): the selection as a small,
//! clean HTML fragment for the clipboard's `html`, beside its plain text. Only
//! what a target can show is kept: paragraphs, headings, list items, line
//! breaks, bold, italic, code and web links. Everything is written out afresh
//! from the laid-out page, so nothing of the page's own markup (scripts,
//! styles, attributes) can come along.

use simplehtml::{Doc, Role};

use super::readtext::{Spot, join};
use crate::html::{Item, Join, Laid, TextFlow};

/// A block the fragment is made of: its tag, and its inner HTML.
struct Block {
    tag: &'static str,
    /// The page's node it stands for, so runs in the same one stay in it.
    node: Option<u32>,
    inner: String,
}

/// The selection from `a` to `b` of page `laid` as an HTML fragment, or None if
/// it has no text.
pub(super) fn selection_html(laid: &Laid, a: Spot, b: Spot) -> Option<String> {
    if a >= b {
        return None;
    }
    let doc = &laid.doc;
    let parents = parents(doc);
    let mut flow = None;
    let mut blocks: Vec<Block> = Vec::new();
    let mut last: Option<usize> = None;
    for (i, item) in laid.items.iter().enumerate().take(b.item + 1).skip(a.item) {
        let Item::Text { text, font, .. } = item else { continue };
        let Some(source) = laid.source(i) else { continue };
        // What layout adds (a list's bullets and numbers) isn't copied.
        let generated = doc
            .nodes
            .get(source as usize)
            .is_none_or(|n| !matches!(n.kind, simplehtml::Kind::Text(_) | simplehtml::Kind::Placeholder(_)));
        let len = text.chars().count();
        let from = if i == a.item { a.at } else { 0 };
        let to = if i == b.item { b.at.min(len) } else { len };
        if from >= to || generated {
            continue;
        }
        let (tag, block) = block_of(doc, &parents, source);
        let joined = match last {
            None => Join::Line,
            Some(prev) => {
                let flow = flow.get_or_insert_with(|| TextFlow::of(doc, doc.band(laid.width)));
                join(flow, laid, prev, i)
            }
        };
        let piece: String = text.chars().skip(from).take(to - from).collect();
        let same_block = blocks.last().is_some_and(|l| l.node == block && block.is_some());
        match joined {
            Join::Line if same_block => blocks.last_mut().expect("a block").inner.push_str("<br>"),
            Join::Line => blocks.push(Block { tag, node: block, inner: String::new() }),
            Join::Space => {
                let inner = &blocks.last().expect("a block").inner;
                if !inner.ends_with(' ') && !piece.starts_with(char::is_whitespace) {
                    blocks.last_mut().expect("a block").inner.push(' ');
                }
            }
            Join::Nothing => {}
        }
        let inner = &mut blocks.last_mut().expect("a block").inner;
        let piece = if inner.is_empty() || inner.ends_with("<br>") { piece.trim_start() } else { &piece };
        inner.push_str(&styled(doc, &parents, source, font, piece));
        last = Some(i);
    }
    let blocks: Vec<Block> = blocks.into_iter().filter(|b| !b.inner.trim().is_empty()).collect();
    if blocks.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut in_list = false;
    for b in &blocks {
        if (b.tag == "li") != in_list {
            out.push_str(if in_list { "</ul>" } else { "<ul>" });
            in_list = !in_list;
        }
        out.push_str(&format!("<{0}>{1}</{0}>", b.tag, b.inner.trim_end()));
    }
    if in_list {
        out.push_str("</ul>");
    }
    Some(out)
}

/// Each node's parent (the root's is itself).
fn parents(doc: &Doc) -> Vec<u32> {
    let mut p: Vec<u32> = (0..doc.nodes.len() as u32).collect();
    for (i, n) in doc.nodes.iter().enumerate() {
        for &c in &n.children {
            if let Some(slot) = p.get_mut(c as usize) {
                *slot = i as u32;
            }
        }
    }
    p
}

/// Node `id` and its ancestors, nearest first.
fn up(parents: &[u32], id: u32) -> impl Iterator<Item = u32> + '_ {
    std::iter::successors(Some(id), move |&n| parents.get(n as usize).copied().filter(|&p| p != n))
}

/// The block text node `id` is in: its tag, and the node (None: no block of
/// its own, a plain paragraph).
fn block_of(doc: &Doc, parents: &[u32], id: u32) -> (&'static str, Option<u32>) {
    for n in up(parents, id) {
        let tag = match doc.nodes.get(n as usize).map(|n| n.role) {
            Some(Role::Heading(l)) => ["h1", "h2", "h3", "h4", "h5", "h6"][usize::from(l.clamp(1, 6)) - 1],
            Some(Role::Paragraph) => "p",
            Some(Role::ListItem) => "li",
            _ => continue,
        };
        return (tag, Some(n));
    }
    ("p", None)
}

/// `text` of node `id`, drawn in `font`, as HTML: escaped, in `<b>`, `<i>`,
/// `<code>` and a link as it was shown.
fn styled(doc: &Doc, parents: &[u32], id: u32, font: &crate::style::Font, text: &str) -> String {
    let mut s = escape(text);
    if font.families.last().is_some_and(|f| f == "monospace") {
        s = format!("<code>{s}</code>");
    }
    let heading = up(parents, id)
        .any(|n| doc.nodes.get(n as usize).is_some_and(|n| matches!(n.role, Role::Heading(_))));
    if font.weight >= 600 && !heading {
        s = format!("<b>{s}</b>");
    }
    if font.italic {
        s = format!("<i>{s}</i>");
    }
    let href = up(parents, id)
        .find_map(|n| doc.nodes.get(n as usize).and_then(|n| n.link))
        .and_then(|l| doc.links.get(l as usize))
        .filter(|h| ["https://", "http://", "mailto:"].iter().any(|p| h.to_ascii_lowercase().starts_with(p)));
    match href {
        Some(h) => format!("<a href=\"{}\">{s}</a>", escape(h)),
        None => s,
    }
}

/// `text` with `&`, `<`, `>` and `"` as entities.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}
