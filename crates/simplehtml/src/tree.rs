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

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::style::Style;

/// Bumped when the format changes, so stored trees are normalized again.
pub const VERSION: u32 = 1;

/// Bounds on one tree. Normalizing stays within them; [`Doc::validate`]
/// refuses a tree that doesn't.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The most nodes.
    pub nodes: usize,
    /// The deepest a node may be, the root at depth 0.
    pub depth: usize,
    /// The most table cells.
    pub cells: usize,
    /// The largest `colspan`, `rowspan` or column `span`.
    pub span: u16,
    /// The most bytes of text, in text nodes and placeholders together.
    pub text_bytes: usize,
    /// The most distinct links.
    pub links: usize,
    /// The most distinct styles.
    pub styles: usize,
    /// The most width bands.
    pub bands: usize,
    /// The schemes, besides the web's, a first-party page's own links may use
    /// (see [`crate::scheme_link`]), each with its colon and in lower case:
    /// an embedder's `app:` to open an app, say. None by default; untrusted
    /// content never gets them.
    pub link_schemes: &'static [&'static str],
    /// The same for a first-party page's own pictures (an embedder's
    /// `blob:<hash>`, say): such a source is kept as an
    /// [`ImageSrc::Relative`] one, for the embedder to find.
    pub image_schemes: &'static [&'static str],
}

/// Whose content a document is, which decides what normalizing keeps and the
/// limits it stays within. The embedder chooses it from where the HTML came
/// from, never from the HTML.
///
/// A first-party page comes with the code that shows it (an app's help, the
/// system's docs), so what it may do is bounded by what that code can do
/// anyway: features that reach outside the page (opening apps and settings,
/// sending commands to the app) are for the embedder to grant. Everything
/// else, mail and feed items above all, is untrusted: today's whitelist and
/// limits.
///
/// A first-party page can hold untrusted content (an app store listing's
/// description, say) in an element with the `data-untrusted` attribute: that
/// subtree is normalized as untrusted, its nodes are marked
/// ([`Node::untrusted`]), and `<style>` elements in it are ignored, so it
/// can't restyle the page around it. Untrusted content can't mark anything
/// first-party: in an untrusted document the attribute means nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Profile {
    /// Mail, feed items, and anything else not first-party.
    #[default]
    Untrusted,
    /// An app's or the system's own page, shown by the code that comes with it.
    FirstParty,
}

impl Profile {
    #[cfg(feature = "serde")]
    fn is_untrusted(&self) -> bool {
        *self == Profile::Untrusted
    }
}

impl Limits {
    /// The limits for a document of `profile`.
    pub fn of(profile: Profile) -> Limits {
        match profile {
            Profile::Untrusted => Limits::default(),
            // Bigger documents, as docs can be long references. Not deeper and
            // no more bands: those bound layout's recursion and its work per
            // resize whatever the content.
            Profile::FirstParty => Limits {
                nodes: 50_000,
                cells: 20_000,
                text_bytes: 2 * 1024 * 1024,
                links: 5_000,
                styles: 8_000,
                ..Limits::default()
            },
        }
    }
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
            link_schemes: &[],
            image_schemes: &[],
        }
    }
}

/// A normalized document: its nodes, the styles they use, and their links.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Doc {
    /// The format's version: [`VERSION`] when it was made.
    pub version: u32,
    /// Whose content this is: see [`Profile`]. Only a first-party tree says
    /// so, so untrusted trees are as they were before profiles. A receiver
    /// takes a first-party tree as one only from an embedder that asked for
    /// it ([`Doc::demote`]).
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Profile::is_untrusted"))]
    pub profile: Profile,
    /// The page's `<title>`, if it has a non-empty one.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub title: Option<String>,
    /// The `lang` of the `<html>` element, if it has one.
    pub lang: Option<String>,
    /// Where each width band starts, in CSS pixels, ascending; the first is 0.
    /// Band `i` covers widths from `bands[i]` up to the next band's start.
    pub bands: Vec<u32>,
    /// The distinct computed styles, which style sets point into.
    pub styles: Vec<Style>,
    /// Style sets: for each band, an index into `styles`.
    pub sets: Vec<Vec<u16>>,
    /// The nodes, the root first; a node's children come after it.
    pub nodes: Vec<Node>,
    /// The distinct link targets, which [`Node::link`] points into.
    pub links: Vec<String>,
    /// First-party pages' buttons' custom commands (`command="--copy"`), by
    /// button, in node order: choosing one sends its command to the app.
    /// Ignored outside first-party content. Kept apart from the nodes, so
    /// pages without any (every untrusted one) pay nothing for them.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub commands: Vec<(NodeId, Command)>,
    /// Something was left out to stay within the limits.
    pub truncated: bool,
}

/// A node's index in [`Doc::nodes`].
pub type NodeId = u32;

impl Kind {
    #[cfg(feature = "serde")]
    fn is_element(&self) -> bool {
        *self == Kind::Element
    }
}

impl Role {
    #[cfg(feature = "serde")]
    fn is_generic(&self) -> bool {
        *self == Role::Generic
    }
}

/// One node of the tree.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Node {
    /// What sort of node it is.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Kind::is_element"))]
    pub kind: Kind,
    /// What it is to the accessibility tree.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Role::is_generic"))]
    pub role: Role,
    /// Index into [`Doc::sets`].
    pub style: u16,
    /// Its children, in order: each comes after it in [`Doc::nodes`].
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub children: Vec<NodeId>,
    /// Index into [`Doc::links`], on the element that is the link.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub link: Option<u32>,
    /// The `id` (or old `<a name>`) that `#fragment` links go to.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub anchor: Option<String>,
    /// The accessible name, when the markup gives one (`aria-label`,
    /// `aria-labelledby`); otherwise it comes from the content.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub label: Option<String>,
    /// `title`: shown as a tooltip, and the accessible description.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub title: Option<String>,
    /// Kept out of the accessibility tree (`aria-hidden`, decorative images).
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "std::ops::Not::not"))]
    pub a11y_hidden: bool,
    /// In a first-party document, part of untrusted content in it
    /// (`data-untrusted`): it gets only what an untrusted document would.
    /// Every node of such a subtree is marked, so whoever handles a node
    /// needn't look at its ancestors. Never set in an untrusted document,
    /// where everything is untrusted.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "std::ops::Not::not"))]
    pub untrusted: bool,
}

/// A button's invoker command, as `<button command="--name" commandfor="id">`
/// gives it: only custom ones (starting `--`), which are the app's to carry
/// out, such as Help's `--copy`.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Command {
    /// The command, with its `--`.
    pub name: String,
    /// The `id` of the element it's for (`commandfor`), if any.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub target: Option<String>,
}

impl Command {
    /// The longest name a command may have, its `--` included.
    pub const MAX: usize = 64;

    /// A command named `name` for the element with id `target`: `None` unless
    /// `name` is `--` then letters, digits and hyphens.
    pub fn new(name: &str, target: Option<&str>) -> Option<Command> {
        let name = name.trim();
        let rest = name.strip_prefix("--")?;
        let good = !rest.is_empty()
            && name.len() <= Command::MAX
            && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let target = target.map(str::trim).filter(|t| !t.is_empty() && t.len() <= Command::MAX);
        good.then(|| Command { name: name.to_string(), target: target.map(str::to_string) })
    }
}

/// What sort of node a [`Node`] is.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Kind {
    /// An element that holds its children.
    #[default]
    Element,
    /// Text with its whitespace already collapsed as its style says.
    Text(String),
    /// A line break (`<br>`).
    Break,
    /// A picture (`<img>`, or a parent's background picture).
    Image(Image),
    /// A table cell (`<td>` or `<th>`).
    Cell {
        /// How many columns it spans, at least 1.
        colspan: u16,
        /// How many rows it spans, at least 1.
        rowspan: u16,
    },
    /// A table column (`<col>` or `<colgroup>`).
    Column {
        /// How many columns it stands for, at least 1.
        span: u16,
    },
    /// A `<details>` element.
    Details {
        /// Whether it is open (the `open` attribute).
        open: bool,
    },
    /// Content that isn't shown (a video, a frame): a box with this label.
    Placeholder(String),
}

/// A picture: where it comes from and its size as the markup gives it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Image {
    /// Where the picture comes from.
    pub src: ImageSrc,
    /// Its `alt` text, or empty.
    pub alt: String,
    /// Its `width` attribute, in CSS pixels, if it has one.
    pub width: Option<u32>,
    /// Its `height` attribute, in CSS pixels, if it has one.
    pub height: Option<u32>,
    /// Its parent's `background-image`: not laid out itself, but drawn
    /// behind its parent's content. Fetched as any picture is.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "std::ops::Not::not"))]
    pub background: bool,
}

/// Where a picture comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum ImageSrc {
    /// An attachment of the message, by Content-ID.
    Cid(String),
    /// Fetched only when the user allows it.
    Remote(String),
    /// Decoded bytes' MIME type and the base64 that follows it in the URL.
    Data {
        /// The MIME type: `image/png`, `image/jpeg`, `image/jpg` or `image/gif`.
        mime: String,
        /// The picture's bytes, base64-encoded.
        base64: String,
    },
    /// A path relative to the document (help pages).
    Relative(String),
    /// No source, or one that isn't kept: nothing to fetch.
    None,
}

/// What a node is, for the accessibility tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Role {
    /// No role of its own: read as its contents.
    #[default]
    Generic,
    /// The whole document (the root).
    Document,
    /// A paragraph (`<p>`).
    Paragraph,
    /// A heading, with its level, 1 to 6.
    Heading(u8),
    /// A link.
    Link,
    /// A list (`<ul>`, `<ol>`, `<dl>`).
    List,
    /// A list item.
    ListItem,
    /// A term in a description list (`<dt>`).
    Term,
    /// A term's description (`<dd>`).
    Definition,
    /// A table of data, with headers.
    Table,
    /// A table used only to place things: read as its contents.
    LayoutTable,
    /// A table row.
    Row,
    /// A table cell.
    Cell,
    /// A column's header cell (`<th>`).
    ColumnHeader,
    /// A row's header cell (`<th scope=row>`).
    RowHeader,
    /// A table's caption.
    Caption,
    /// A picture.
    Image,
    /// A quotation (`<blockquote>`).
    Blockquote,
    /// Code (`<pre>`, `<code>`, `<kbd>`, `<samp>`).
    Code,
    /// A rule between parts (`<hr>`).
    Separator,
    /// Links for getting around (`<nav>`).
    Navigation,
    /// The main content (`<main>`).
    Main,
    /// An article (`<article>`).
    Article,
    /// A page header (`<header>`).
    Banner,
    /// A page footer (`<footer>`).
    ContentInfo,
    /// Content beside the main content (`<aside>`).
    Complementary,
    /// A labelled section.
    Region,
    /// A figure (`<figure>`).
    Figure,
    /// A group of things (`<details>`).
    Group,
    /// A button (`<summary>`, a first-party `<button>`).
    Button,
    /// Emphasis (`<em>`).
    Emphasis,
    /// Strong importance (`<strong>`).
    Strong,
    /// Deleted text (`<del>`, `<s>`).
    Deletion,
    /// Inserted text (`<ins>`).
    Insertion,
    /// A subscript (`<sub>`).
    Subscript,
    /// A superscript (`<sup>`).
    Superscript,
    /// Highlighted text (`<mark>`).
    Mark,
    /// Only layout: not in the accessibility tree, its children are.
    Presentation,
    /// A run of text.
    Text,
}

impl Doc {
    /// The address of link `link` (a [`crate::layout::LinkArea`]'s), or
    /// `None` for a summary's or a command button's, which have none.
    pub fn href(&self, link: u32) -> Option<&str> {
        self.links.get(link as usize).map(String::as_str)
    }

    /// This document with its text `scale` times its size, and its boxes
    /// and pictures as they are: unlike a zoom, it suits an email of a fixed
    /// width, which is already shown as big as fits.
    pub fn with_text_scale(&self, scale: f32) -> Doc {
        let mut doc = self.clone();
        for s in &mut doc.styles {
            s.font_size *= scale;
            if let crate::style::LineHeight::Px(h) = &mut s.line_height {
                *h *= scale;
            }
        }
        doc
    }

    /// The style `node` has at `band`.
    pub fn style(&self, node: NodeId, band: usize) -> &Style {
        let set = &self.sets[self.nodes[node as usize].style as usize];
        &self.styles[set[band.min(set.len() - 1)] as usize]
    }

    /// The band a view `width` CSS pixels wide uses.
    pub fn band(&self, width: f32) -> usize {
        self.bands.iter().rposition(|&start| width >= start as f32).unwrap_or(0)
    }

    /// Takes the tree as untrusted, as a receiver does with a first-party
    /// tree from an embedder that didn't ask for one: what made it can't
    /// choose its own profile.
    pub fn demote(&mut self) {
        self.profile = Profile::Untrusted;
        for n in &mut self.nodes {
            n.untrusted = false;
        }
        // And what only first-party pages get: flexbox lays out as blocks.
        for s in &mut self.styles {
            s.untrusted();
        }
    }

    /// Button `id`'s command, if it has one.
    pub fn command(&self, id: NodeId) -> Option<&Command> {
        let i = self.commands.binary_search_by_key(&id, |c| c.0).ok()?;
        Some(&self.commands[i].1)
    }

    /// Whether node `id` gets first-party features: it's in a first-party
    /// document and not in untrusted content there.
    pub fn first_party(&self, id: NodeId) -> bool {
        self.profile == Profile::FirstParty && self.nodes.get(id as usize).is_some_and(|n| !n.untrusted)
    }

    /// Checks everything layout relies on, for a tree from another process:
    /// that it keeps within `limits`, every index points at something, and
    /// every child comes after its parent and has only that one.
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
        if !self.commands.windows(2).all(|w| w[0].0 < w[1].0) {
            return Err("commands out of order".into());
        }
        for (id, c) in &self.commands {
            if *id as usize >= self.nodes.len()
                || Command::new(&c.name, c.target.as_deref()).as_ref() != Some(c)
            {
                return Err(format!("command {:?}", c.name));
            }
        }
        if self.links.len() > limits.links {
            return Err(format!("{} links", self.links.len()));
        }
        for (i, s) in self.styles.iter().enumerate() {
            s.check().map_err(|e| format!("style {i}: {e}"))?;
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
            // Only first-party content is laid out with first-party styles.
            if (self.profile == Profile::Untrusted || n.untrusted)
                && self.sets.get(n.style as usize).is_some_and(|set| {
                    set.iter().any(|&s| self.styles.get(s as usize).is_some_and(|s| s.first_party_only()))
                })
            {
                return Err(format!("node {i}'s first-party style in untrusted content"));
            }
            // Untrusted content is a whole subtree: nothing in it is first-party.
            if n.untrusted
                && n.children.iter().any(|&c| self.nodes.get(c as usize).is_some_and(|c| !c.untrusted))
            {
                return Err(format!("node {i}'s untrusted content"));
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
        self.dump_node(0, band, &Style::default(), false, 0, &mut out);
        out
    }

    fn dump_node(
        &self,
        id: NodeId,
        band: usize,
        parent: &Style,
        parent_untrusted: bool,
        depth: usize,
        out: &mut String,
    ) {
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
        if let Some(c) = self.command(id) {
            out.push_str(&format!(" command {}", c.name));
            if let Some(t) = &c.target {
                out.push_str(&format!(" for {t}"));
            }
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
        if n.untrusted && !parent_untrusted {
            out.push_str(" untrusted");
        }
        out.push('\n');
        for &c in &n.children {
            self.dump_node(c, band, s, n.untrusted, depth + 1, out);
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
    if s.overflow_wrap != p.overflow_wrap {
        parts.push(format!("wrap {:?}", s.overflow_wrap));
    }
    if s.break_all != p.break_all {
        parts.push(format!("break-all {}", s.break_all));
    }
    if s.float != crate::style::Side::None {
        parts.push(format!("float {:?}", s.float));
    }
    if s.clear != crate::style::Side::None {
        parts.push(format!("clear {:?}", s.clear));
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
    if s.decoration_color != p.decoration_color {
        parts.push(format!("decoration color {:?}", s.decoration_color.map(|c| c.0)));
    }
    if s.decoration_style != p.decoration_style {
        parts.push(format!("decoration {:?}", s.decoration_style));
    }
    if parts.is_empty() { String::new() } else { format!(" {{{}}}", parts.join(", ")) }
}
