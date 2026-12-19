//! The accessibility tree of a laid-out page: what a screen reader, or
//! keyboard navigation that goes by headings and landmarks, reads.
//!
//! The tree is built from the [`Doc`]'s roles and labels (from the markup and
//! ARIA, resolved by [`crate::normalize`]) and the [`Layout`]'s boxes. Nodes
//! that only place things (generic boxes, layout tables, `role=presentation`)
//! are left out and their children read in their place; hidden ones
//! (`aria-hidden`, `display: none`, `visibility: hidden`) are left out with
//! what they hold. Its shape follows AccessKit's: a role, a name, a
//! description, and bounds, so the compositor can hand it on as is.

#[cfg(feature = "serde")]
use serde::Serialize;

use crate::layout::{Layout, Rect};
use crate::style::Display;
use crate::tree::{Doc, Kind, NodeId, Role};

/// The longest name worked out from a node's content.
const MAX_NAME: usize = 1000;

/// One node of the accessibility tree.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct A11yNode {
    /// The document node it stands for.
    pub node: NodeId,
    /// What it is.
    pub role: Role,
    /// What it's called: its label, an image's alt text, or for links,
    /// buttons, headings and cells, the text inside.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub name: Option<String>,
    /// More about it: its `title`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub description: Option<String>,
    /// Where a link goes.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub href: Option<String>,
    /// Whether a `<details>` is open.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub expanded: Option<bool>,
    /// Its border box, in the layout's coordinates, when it has one.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub bounds: Option<Rect>,
    /// Indexes of its children in the tree.
    pub children: Vec<usize>,
}

/// The tree of `doc` as laid out in `layout`: the root (the document) first.
pub fn tree(doc: &Doc, layout: &Layout) -> Vec<A11yNode> {
    let band = doc.band(layout.width);
    let b = Builder { doc, layout, band };
    let mut out = vec![b.node(0, Role::Document)];
    let mut stack: Vec<(NodeId, usize)> = Vec::new();
    for &c in doc.nodes[0].children.iter().rev() {
        stack.push((c, 0));
    }
    while let Some((id, parent)) = stack.pop() {
        if b.hidden(id) {
            continue;
        }
        let n = &doc.nodes[id as usize];
        let role = match &n.kind {
            Kind::Text(t) | Kind::Placeholder(t) if t.trim().is_empty() => continue,
            Kind::Text(_) | Kind::Placeholder(_) => Some(Role::Text),
            Kind::Break | Kind::Column { .. } => continue,
            Kind::Image(_) => Some(Role::Image),
            Kind::Details { .. } => Some(Role::Group),
            _ => match n.role {
                Role::Generic | Role::Presentation | Role::LayoutTable => None,
                r => Some(r),
            },
        };
        let at = match role {
            Some(role) => {
                out.push(b.node(id, role));
                let i = out.len() - 1;
                out[parent].children.push(i);
                i
            }
            // Read as its children, in its place.
            None => parent,
        };
        // A closed `<details>` shows only its summary, as layout does.
        let shown: Vec<NodeId> = match n.kind {
            Kind::Details { open: false } => n
                .children
                .iter()
                .copied()
                .filter(|&c| doc.nodes[c as usize].role == Role::Button)
                .take(1)
                .collect(),
            _ => n.children.clone(),
        };
        for &c in shown.iter().rev() {
            stack.push((c, at));
        }
    }
    out
}

/// The tree as indented lines, for tests and tools.
pub fn dump(tree: &[A11yNode]) -> String {
    let mut out = String::new();
    let mut stack = vec![(0usize, 0usize)];
    while let Some((i, depth)) = stack.pop() {
        let n = &tree[i];
        out.push_str(&"  ".repeat(depth));
        out.push_str(&format!("{:?}", n.role));
        if let Some(name) = &n.name {
            out.push_str(&format!(" {name:?}"));
        }
        if let Some(href) = &n.href {
            out.push_str(&format!(" -> {href}"));
        }
        if let Some(d) = &n.description {
            out.push_str(&format!(" ({d})"));
        }
        if let Some(e) = n.expanded {
            out.push_str(if e { " expanded" } else { " collapsed" });
        }
        out.push('\n');
        for &c in n.children.iter().rev() {
            stack.push((c, depth + 1));
        }
    }
    out
}

struct Builder<'a> {
    doc: &'a Doc,
    layout: &'a Layout,
    band: usize,
}

impl Builder<'_> {
    fn hidden(&self, id: NodeId) -> bool {
        let n = &self.doc.nodes[id as usize];
        if n.a11y_hidden {
            return true;
        }
        let s = self.doc.style(id, self.band);
        s.display == Display::None || (!s.visible && !matches!(n.kind, Kind::Element))
    }

    fn node(&self, id: NodeId, role: Role) -> A11yNode {
        let n = &self.doc.nodes[id as usize];
        let from_content = matches!(
            role,
            Role::Link
                | Role::Button
                | Role::Heading(_)
                | Role::Cell
                | Role::ColumnHeader
                | Role::RowHeader
                | Role::Caption
                | Role::Term
                | Role::ListItem
        );
        let name = match (&n.label, &n.kind) {
            (Some(l), _) => Some(l.clone()),
            (None, Kind::Text(t) | Kind::Placeholder(t)) => Some(squeeze(t)),
            (None, Kind::Image(img)) => Some(img.alt.clone()).filter(|a| !a.is_empty()),
            (None, _) if from_content => Some(self.text_of(id)).filter(|t| !t.is_empty()),
            _ => None,
        };
        A11yNode {
            node: id,
            role,
            name,
            description: n.title.clone(),
            href: n.link.and_then(|l| self.doc.links.get(l as usize)).cloned(),
            expanded: match n.kind {
                Kind::Details { open } => Some(open),
                _ => None,
            },
            bounds: self.layout.boxes.get(&id).copied(),
            children: Vec::new(),
        }
    }

    /// The text a node reads as: its visible text and its images' alt text.
    fn text_of(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if out.len() > MAX_NAME || (n != id && self.hidden(n)) {
                continue;
            }
            let node = &self.doc.nodes[n as usize];
            match &node.kind {
                Kind::Text(t) | Kind::Placeholder(t) => out.push_str(t),
                Kind::Image(img) => {
                    out.push(' ');
                    out.push_str(&img.alt);
                    out.push(' ');
                }
                Kind::Break => out.push(' '),
                _ => {}
            }
            stack.extend(node.children.iter().rev());
        }
        let mut name = squeeze(&out);
        if name.len() > MAX_NAME {
            let mut end = MAX_NAME;
            while !name.is_char_boundary(end) {
                end -= 1;
            }
            name.truncate(end);
        }
        name
    }
}

fn squeeze(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}
