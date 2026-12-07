//! The simple HTML tree: what normalizing writes and layout reads.
//!
//! Nodes sit in one `Vec`, the root first, and a node's children always come
//! after it, so the tree can't loop. Each node names a style set: one computed
//! style per width band, since `@media` rules make a message's styles depend on
//! the width it is shown at. Styles and sets are shared, so a newsletter's
//! thousand cells with the same look cost one style.
//!
//! Whoever receives a tree from another process checks it with
//! [`Doc::validate`] before laying it out.

use serde::{Deserialize, Serialize};

use crate::style::Style;

/// Bumped when the format changes, so stored trees are normalized again.
pub const VERSION: u32 = 1;

/// Bounds on one tree. Normalizing stays within them; [`Doc::validate`]
/// refuses a tree that doesn't.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub nodes: usize,
    pub depth: usize,
    pub cells: usize,
    pub span: u16,
    pub text_bytes: usize,
    pub links: usize,
    pub styles: usize,
    pub bands: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            nodes: 20_000,
            depth: 64,
            cells: 10_000,
            span: 100,
            text_bytes: 512 * 1024,
            links: 2_000,
            styles: 4_000,
            bands: 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub lang: Option<String>,
    /// Where each width band starts, in CSS pixels, ascending; the first is 0.
    /// Band `i` covers widths from `bands[i]` up to the next band's start.
    pub bands: Vec<u32>,
    pub styles: Vec<Style>,
    /// Style sets: for each band, an index into `styles`.
    pub sets: Vec<Vec<u16>>,
    pub nodes: Vec<Node>,
    pub links: Vec<String>,
    /// Something was left out to stay within the limits.
    pub truncated: bool,
}

pub type NodeId = u32;

impl Kind {
    fn is_element(&self) -> bool {
        *self == Kind::Element
    }
}

impl Role {
    fn is_generic(&self) -> bool {
        *self == Role::Generic
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    #[serde(default, skip_serializing_if = "Kind::is_element")]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Role::is_generic")]
    pub role: Role,
    /// Index into [`Doc::sets`].
    pub style: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<NodeId>,
    /// Index into [`Doc::links`], on the element that is the link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<u32>,
    /// The `id` (or old `<a name>`) that `#fragment` links go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// The accessible name, when the markup gives one (`aria-label`,
    /// `aria-labelledby`); otherwise it comes from the content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `title`: shown as a tooltip, and the accessible description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Kept out of the accessibility tree (`aria-hidden`, decorative images).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub a11y_hidden: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Element,
    /// Text with its whitespace already collapsed as its style says.
    Text(String),
    Break,
    Image(Image),
    Cell {
        colspan: u16,
        rowspan: u16,
    },
    Column {
        span: u16,
    },
    Details {
        open: bool,
    },
    /// Content that isn't shown (a video, a frame): a box with this label.
    Placeholder(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Image {
    pub src: ImageSrc,
    pub alt: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ImageSrc {
    /// An attachment of the message, by Content-ID.
    Cid(String),
    /// Fetched only when the user allows it.
    Remote(String),
    /// Decoded bytes' MIME type and the base64 that follows it in the URL.
    Data {
        mime: String,
        base64: String,
    },
    /// A path relative to the document (help pages).
    Relative(String),
    None,
}

/// What a node is, for the accessibility tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    #[default]
    Generic,
    Document,
    Paragraph,
    Heading(u8),
    Link,
    List,
    ListItem,
    Term,
    Definition,
    /// A table of data, with headers.
    Table,
    /// A table used only to place things: read as its contents.
    LayoutTable,
    Row,
    Cell,
    ColumnHeader,
    RowHeader,
    Caption,
    Image,
    Blockquote,
    Code,
    Separator,
    Navigation,
    Main,
    Article,
    Banner,
    ContentInfo,
    Complementary,
    Region,
    Figure,
    Group,
    Button,
    Emphasis,
    Strong,
    Deletion,
    Insertion,
    Subscript,
    Superscript,
    Mark,
    /// Only layout: not in the accessibility tree, its children are.
    Presentation,
    Text,
}

impl Doc {
    /// The style `node` has at `band`.
    pub fn style(&self, node: NodeId, band: usize) -> &Style {
        let set = &self.sets[self.nodes[node as usize].style as usize];
        &self.styles[set[band.min(set.len() - 1)] as usize]
    }

    /// The band a view `width` CSS pixels wide uses.
    pub fn band(&self, width: f32) -> usize {
        self.bands.iter().rposition(|&start| width >= start as f32).unwrap_or(0)
    }

    /// Checks everything layout relies on, for a tree from another process.
    pub fn validate(&self, limits: &Limits) -> Result<(), String> {
        if self.version != VERSION {
            return Err(format!("version {} isn't {VERSION}", self.version));
        }
        if self.nodes.is_empty() || self.nodes.len() > limits.nodes {
            return Err(format!("{} nodes", self.nodes.len()));
        }
        if self.bands.is_empty() || self.bands.len() > limits.bands || self.bands[0] != 0 {
            return Err("bad bands".into());
        }
        if !self.bands.windows(2).all(|w| w[0] < w[1]) {
            return Err("bands out of order".into());
        }
        if self.styles.is_empty() || self.styles.len() > limits.styles {
            return Err(format!("{} styles", self.styles.len()));
        }
        if self.links.len() > limits.links {
            return Err(format!("{} links", self.links.len()));
        }
        for s in &self.styles {
            let finite = [s.font_size, s.letter_spacing, s.border_radius, s.opacity, s.border_spacing]
                .iter()
                .all(|v| v.is_finite());
            if !finite || !(crate::style::MIN_FONT_SIZE..=crate::style::MAX_FONT_SIZE).contains(&s.font_size)
            {
                return Err("style out of range".into());
            }
        }
        for set in &self.sets {
            if set.len() != self.bands.len() || set.iter().any(|&s| s as usize >= self.styles.len()) {
                return Err("bad style set".into());
            }
        }
        let mut parent = vec![u32::MAX; self.nodes.len()];
        let mut depth = vec![0usize; self.nodes.len()];
        let (mut text, mut cells) = (0usize, 0usize);
        for (i, n) in self.nodes.iter().enumerate() {
            if i > 0 && parent[i] == u32::MAX {
                return Err(format!("node {i} has no parent"));
            }
            if n.style as usize >= self.sets.len() {
                return Err(format!("node {i}'s style"));
            }
            if n.link.is_some_and(|l| l as usize >= self.links.len()) {
                return Err(format!("node {i}'s link"));
            }
            match &n.kind {
                Kind::Text(t) | Kind::Placeholder(t) => text += t.len(),
                Kind::Cell { colspan, rowspan } => {
                    cells += 1;
                    if *colspan == 0 || *rowspan == 0 || *colspan > limits.span || *rowspan > limits.span {
                        return Err(format!("node {i}'s span"));
                    }
                }
                Kind::Column { span } if *span == 0 || *span > limits.span => {
                    return Err(format!("node {i}'s span"));
                }
                _ => {}
            }
            if depth[i] > limits.depth {
                return Err("too deep".into());
            }
            for &c in &n.children {
                let c = c as usize;
                if c <= i || c >= self.nodes.len() || parent[c] != u32::MAX {
                    return Err(format!("node {i}'s child {c}"));
                }
                parent[c] = i as u32;
                depth[c] = depth[i] + 1;
            }
        }
        if text > limits.text_bytes || cells > limits.cells {
            return Err("too much content".into());
        }
        Ok(())
    }

    /// The tree as indented text, one node a line, for tests and debugging:
    /// role, kind, and the style properties that differ from the parent's.
    pub fn dump(&self, band: usize) -> String {
        let mut out = String::new();
        self.dump_node(0, band, &Style::default(), 0, &mut out);
        out
    }

    fn dump_node(&self, id: NodeId, band: usize, parent: &Style, depth: usize, out: &mut String) {
        let n = &self.nodes[id as usize];
        let s = self.style(id, band);
        out.push_str(&"  ".repeat(depth));
        match &n.kind {
            Kind::Text(t) => out.push_str(&format!("{t:?}")),
            Kind::Break => out.push_str("br"),
            Kind::Image(img) => {
                out.push_str(&format!("img {:?} alt={:?} {:?}x{:?}", img.src, img.alt, img.width, img.height))
            }
            Kind::Cell { colspan, rowspan } => {
                out.push_str(&format!("{:?} cell {colspan}x{rowspan} {:?}", n.role, s.display))
            }
            Kind::Column { span } => out.push_str(&format!("col {span}")),
            Kind::Details { open } => out.push_str(&format!("details open={open}")),
            Kind::Placeholder(label) => out.push_str(&format!("placeholder {label:?}")),
            Kind::Element => out.push_str(&format!("{:?} {:?}", n.role, s.display)),
        }
        if !matches!(n.kind, Kind::Text(_)) {
            out.push_str(&style_diff(s, parent));
        }
        if let Some(l) = n.link {
            out.push_str(&format!(" -> {}", self.links[l as usize]));
        }
        if let Some(a) = &n.anchor {
            out.push_str(&format!(" #{a}"));
        }
        if let Some(l) = &n.label {
            out.push_str(&format!(" label={l:?}"));
        }
        if n.a11y_hidden {
            out.push_str(" hidden");
        }
        out.push('\n');
        for &c in &n.children {
            self.dump_node(c, band, s, depth + 1, out);
        }
    }
}

/// The properties worth seeing in a dump, where they differ from the parent's.
fn style_diff(s: &Style, p: &Style) -> String {
    let mut parts = Vec::new();
    let hex = |c: crate::Rgba| {
        format!(
            "#{:02x}{:02x}{:02x}{}",
            c.0[0],
            c.0[1],
            c.0[2],
            if c.0[3] == 255 { String::new() } else { format!("/{}", c.0[3]) }
        )
    };
    if s.color != p.color {
        parts.push(format!("color {}", hex(s.color)));
    }
    if !s.background.is_transparent() {
        parts.push(format!("bg {}", hex(s.background)));
    }
    if s.font_size != p.font_size {
        parts.push(format!("size {}", s.font_size));
    }
    if s.font_weight != p.font_weight {
        parts.push(format!("weight {}", s.font_weight));
    }
    if s.italic != p.italic {
        parts.push(format!("italic {}", s.italic));
    }
    if s.family != p.family {
        parts.push(format!("{:?}", s.family));
    }
    if s.text_align != p.text_align {
        parts.push(format!("align {:?}", s.text_align));
    }
    if s.white_space != p.white_space {
        parts.push(format!("{:?}", s.white_space));
    }
    if s.width != crate::style::Length::Auto {
        parts.push(format!("width {:?}", s.width));
    }
    if s.margin != [crate::style::Length::Px(0.0); 4] {
        parts.push(format!("margin {:?}", s.margin));
    }
    if s.padding != [crate::style::Length::Px(0.0); 4] {
        parts.push(format!("padding {:?}", s.padding));
    }
    if s.border.iter().any(|b| b.used_width() > 0.0) {
        parts.push(format!("border {:?}", s.border.map(|b| b.used_width())));
    }
    if s.vertical_align != crate::style::VerticalAlign::Baseline {
        parts.push(format!("valign {:?}", s.vertical_align));
    }
    if s.underline != p.underline {
        parts.push(format!("underline {}", s.underline));
    }
    if parts.is_empty() { String::new() } else { format!(" {{{}}}", parts.join(", ")) }
}
