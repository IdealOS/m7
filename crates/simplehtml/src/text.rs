//! A page's text, without its layout: for copying, finding and reading it
//! aloud, and for a plain page to show when laying a tree out fails.
//!
//! Read without trusting the tree: nodes are looked up, not indexed, and each
//! is visited once, so a broken tree gives broken text, not a panic.

use crate::{Doc, NodeId};

/// `doc`'s text, its blocks on lines of their own.
pub fn plain_text(doc: &Doc) -> String {
    // Lines trimmed, and no more than one blank line in a row.
    tidy(&text_under(doc, 0), str::trim)
}

/// The text of element `id` (one with that `id`) in `doc`, as a button's
/// command for it is given it (#710): its blocks on lines of their own, and
/// its lines as they are but for spaces at their ends, so code copied keeps
/// its indents. Buttons with commands in it are left out (a code sample's
/// Copy button isn't part of it). `None` if there's no such element.
pub fn text_of(doc: &Doc, id: &str) -> Option<String> {
    let node = doc.nodes.iter().position(|n| n.anchor.as_deref() == Some(id))?;
    Some(tidy(&text_under(doc, node as NodeId), str::trim_end))
}

/// The text under node `root`, untidied (see [`plain_text`]).
fn text_under(doc: &Doc, root: NodeId) -> String {
    use crate::Kind;
    use crate::style::Display;
    let mut out = String::new();
    let mut seen = vec![false; doc.nodes.len()];
    // (node, leaving): each block opens and closes a line.
    let mut stack = vec![(root, false)];
    while let Some((id, leaving)) = stack.pop() {
        let Some(n) = doc.nodes.get(id as usize) else { continue };
        let block = || {
            doc.sets
                .get(n.style as usize)
                .and_then(|set| set.first())
                .and_then(|&s| doc.styles.get(s as usize))
                .map(|s| {
                    matches!(n.kind, Kind::Element | Kind::Details { .. })
                        && !matches!(
                            s.display,
                            Display::Inline | Display::InlineBlock | Display::None | Display::TableCell
                        )
                })
        };
        if leaving {
            out.push('\n');
            continue;
        }
        if std::mem::replace(&mut seen[id as usize], true) {
            continue;
        }
        let hidden = doc
            .sets
            .get(n.style as usize)
            .and_then(|set| set.first())
            .and_then(|&s| doc.styles.get(s as usize))
            .is_some_and(|s| s.display == Display::None);
        if hidden || doc.command(id).is_some() {
            continue;
        }
        match &n.kind {
            Kind::Text(t) | Kind::Placeholder(t) => out.push_str(t),
            Kind::Break => out.push('\n'),
            Kind::Cell { .. } => out.push(' '),
            _ => {}
        }
        if block() == Some(true) {
            out.push('\n');
            stack.push((id, true));
        }
        stack.extend(n.children.iter().rev().map(|&c| (c, false)));
    }
    out
}

/// `text`'s lines, each `trim`med, with no more than one blank line in a row
/// and none at the ends.
fn tidy(text: &str, trim: fn(&str) -> &str) -> String {
    let mut tidy = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines().map(trim) {
        if line.is_empty() {
            blank += 1;
            if blank > 1 || tidy.is_empty() {
                continue;
            }
        } else {
            blank = 0;
        }
        tidy.push_str(line);
        tidy.push('\n');
    }
    tidy.trim_end().to_string()
}

/// Where a page's text nodes sit, for joining runs of copied text: the block
/// each is in, its place in the document, and where the line breaks are.
pub struct TextFlow {
    /// By node: the nearest block (an element not shown inline, as in
    /// [`plain_text`]) it's in, or itself.
    block: Vec<NodeId>,
    /// By node: its place in the document, in order.
    order: Vec<u32>,
    /// The places of the page's `<br>`s, ascending.
    breaks: Vec<u32>,
}

/// What goes between two runs of copied text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// Nothing: the next run carries on the same line.
    Nothing,
    /// A space: a line wrapped, or a gap on the same line.
    Space,
    /// A new line: another block, or a `<br>`.
    Line,
}

impl TextFlow {
    /// The flow of `doc`'s text with the styles of width band `band`.
    pub fn of(doc: &Doc, band: usize) -> TextFlow {
        use crate::Kind;
        use crate::style::Display;
        let n = doc.nodes.len();
        let mut flow = TextFlow { block: (0..n as u32).collect(), order: vec![0; n], breaks: Vec::new() };
        let mut seen = vec![false; n];
        let mut next = 0;
        // (node, the block it's in), each node once, as the tree may not be one.
        let mut stack = vec![(0 as NodeId, 0 as NodeId)];
        while let Some((id, within)) = stack.pop() {
            let Some(node) = doc.nodes.get(id as usize) else { continue };
            if std::mem::replace(&mut seen[id as usize], true) {
                continue;
            }
            flow.order[id as usize] = next;
            next += 1;
            let is_block = matches!(node.kind, Kind::Element | Kind::Details { .. })
                && doc.sets.get(node.style as usize).is_some_and(|set| !set.is_empty())
                && !matches!(
                    doc.style(id, band).display,
                    Display::Inline | Display::InlineBlock | Display::None | Display::TableCell
                );
            let block = if is_block { id } else { within };
            flow.block[id as usize] = block;
            if node.kind == Kind::Break {
                flow.breaks.push(flow.order[id as usize]);
            }
            stack.extend(node.children.iter().rev().map(|&c| (c, block)));
        }
        flow.breaks.sort_unstable();
        flow
    }

    /// What goes between text node `a`'s run and the next run, text node
    /// `b`'s: `same_line` when that's on the same line, to its right.
    pub fn join(&self, a: NodeId, b: NodeId, same_line: bool) -> Join {
        let (Some(&ba), Some(&bb)) = (self.block.get(a as usize), self.block.get(b as usize)) else {
            return if same_line { Join::Nothing } else { Join::Line };
        };
        if ba != bb {
            return Join::Line;
        }
        let (oa, ob) = (self.order[a as usize], self.order[b as usize]);
        let (lo, hi) = (oa.min(ob), oa.max(ob));
        let first_after = self.breaks.partition_point(|&o| o <= lo);
        if self.breaks.get(first_after).is_some_and(|&o| o < hi) {
            return Join::Line;
        }
        if same_line { Join::Nothing } else { Join::Space }
    }
}
