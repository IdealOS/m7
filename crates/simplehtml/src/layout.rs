//! Layout: a simple HTML tree at a width, as boxes, text and images to draw.
//!
//! Block flow (with vertical margins collapsing between siblings and through
//! a parent's top and bottom), inline text broken into lines, inline-blocks
//! and images, list markers, and HTML tables with automatic column widths,
//! `colspan` and `rowspan`. Text is measured by the caller ([`Measure`]), so
//! the compositor measures with the fonts it draws with and tests measure
//! with a fixed-width stand-in.
//!
//! Floats, right-to-left text, and flexbox in first-party pages. Not
//! supported, by design: positioning and grid (laid out as blocks).

mod flex;

use std::borrow::Cow;
use std::cell::Cell;
use std::sync::Arc;

use rustc_hash::FxHashMap;

#[cfg(feature = "serde")]
use serde::Serialize;

use crate::color::Rgba;
use crate::style::{
    BackgroundSize, BorderStyle, DecorationStyle, Display, Family, Length, LineHeight, ListStyle, MAX_LENGTH,
    OverflowWrap, Side, Style, TextAlign, TextOverflow, TextTransform, VerticalAlign, WhiteSpace,
};
use crate::tree::{Doc, Image, Kind, NodeId, Role};

/// A rectangle in CSS pixels, from the document's top-left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct Rect {
    /// The left edge.
    pub x: f32,
    /// The top edge.
    pub y: f32,
    /// The width.
    pub w: f32,
    /// The height.
    pub h: f32,
}

impl Rect {
    /// Whether the point (`x`, `y`) is inside: the left and top edges are, the right and bottom ones aren't.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn offset(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
    }
}

/// A font as layout asks for it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct Font {
    /// The typeface.
    pub family: Family,
    /// The size, in CSS pixels.
    pub size: f32,
    /// The weight: 400 normal, 700 bold.
    pub weight: u16,
    /// Italic or not.
    pub italic: bool,
}

impl Font {
    fn of(s: &Style) -> Font {
        Font { family: s.family, size: s.font_size, weight: s.font_weight, italic: s.italic }
    }
}

/// Text measurement, from whoever draws the text.
pub trait Measure {
    /// The advance of `text` set in one line in `font`.
    fn width(&mut self, text: &str, font: &Font) -> f32;
    /// How far the font reaches above its baseline.
    fn ascent(&mut self, font: &Font) -> f32 {
        font.size * 0.8
    }
    /// How far below.
    fn descent(&mut self, font: &Font) -> f32 {
        font.size * 0.2
    }
    /// The height of its lower-case letters, which `vertical-align: middle`
    /// centres on.
    fn x_height(&mut self, font: &Font) -> f32 {
        font.size * 0.5
    }
}

/// A stand-in for fonts, for tests and tools: every character is half the
/// font size wide. Layouts measured with it are the same on every machine.
pub struct FixedMeasure;

impl Measure for FixedMeasure {
    fn width(&mut self, text: &str, font: &Font) -> f32 {
        // A soft hyphen is drawn only where a line breaks at it.
        text.chars().filter(|&c| c != SOFT_HYPHEN).count() as f32 * font.size * 0.5
    }
}

/// The Ahem test font's metrics (every glyph, the space included, a square
/// 1em wide, 0.8em above the baseline and 0.2em below), for comparing layouts
/// with a browser's drawing of the same page in Ahem (`tests/ahem.rs`).
pub struct AhemMeasure;

impl Measure for AhemMeasure {
    fn width(&mut self, text: &str, font: &Font) -> f32 {
        text.chars().filter(|&c| c != SOFT_HYPHEN).count() as f32 * font.size
    }
    fn x_height(&mut self, font: &Font) -> f32 {
        font.size * 0.8
    }
}

/// What to draw, in order.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub enum Paint {
    /// A rectangle filled with one colour: a box's background, or a solid line.
    Fill {
        /// Where.
        rect: Rect,
        /// The colour, the box's opacity applied.
        color: Rgba,
        /// The corners' radius, in CSS pixels.
        radius: f32,
    },
    /// A dotted or dashed text decoration: `rect` filled in dashes `dash`
    /// long, with gaps as long, from its left edge.
    Line {
        /// The whole line, dashes and gaps.
        rect: Rect,
        /// The colour, the box's opacity applied.
        color: Rgba,
        /// How long each dash, and each gap, is, in CSS pixels.
        dash: f32,
    },
    /// A box's border, drawn inside `rect`.
    Border {
        /// The border box.
        rect: Rect,
        /// Each side's width, in CSS pixels: top, right, bottom, left.
        widths: [f32; 4],
        /// Each side's colour, the box's opacity applied, in the same order.
        colors: [Rgba; 4],
        /// Each side's style, in the same order.
        styles: [BorderStyle; 4],
        /// The corners' radius, in CSS pixels.
        radius: f32,
    },
    /// One run of text in one font, on a baseline at `y`, `w` wide as layout
    /// measured it (its words and the spaces between them), so whoever draws
    /// it needn't measure the run again.
    Text {
        /// The run's left edge.
        x: f32,
        /// The baseline.
        y: f32,
        /// The run's width.
        w: f32,
        /// The text, transformed as `text-transform` says.
        text: String,
        /// The font to draw it in.
        font: Font,
        /// The colour, the opacity applied.
        color: Rgba,
        /// `letter-spacing`, in CSS pixels, added between its letters.
        letter_spacing: f32,
        /// The node it's from: a text node, a placeholder, or a list item for its marker.
        node: NodeId,
    },
    /// An image node's picture (or its alt text when it has none) in `rect`.
    Image {
        /// Where the picture goes.
        rect: Rect,
        /// The image node.
        node: NodeId,
        /// How opaque to draw it, from 0 to 1.
        opacity: f32,
    },
    /// A box's background picture (`node`, a picture node): its first copy
    /// in `rect`, repeated from there across and down as `repeat` says,
    /// and all of it cut to `clip`.
    Background {
        /// The box the picture is cut to.
        clip: Rect,
        /// Where its first copy goes.
        rect: Rect,
        /// Whether it repeats across, and down.
        repeat: [bool; 2],
        /// The picture node.
        node: NodeId,
        /// How opaque to draw it, from 0 to 1.
        opacity: f32,
    },
    /// What follows, up to the matching `EndClip`, is cut to `rect`.
    Clip {
        /// The area to cut to.
        rect: Rect,
    },
    /// Ends the latest `Clip`.
    EndClip,
}

/// A [`LinkArea`]'s `link` for a `<details>`'s summary, which isn't a link
/// but is chosen like one (clicked, or Tab and Enter): choosing it opens or
/// closes its `<details>`, the summary's parent.
pub const TOGGLE: u32 = u32::MAX;

/// A [`LinkArea`]'s `link` for a button with a command (its node's
/// `command`), chosen like a link: choosing it sends the command to the app.
pub const COMMAND: u32 = u32::MAX - 1;

/// Which of `links` is under (`x`, `y`), by its index: the innermost, which
/// comes last, as a link inside a `<summary>` lies over the summary's row.
/// For an embedder that keeps a layout's links apart from the rest of it.
pub fn link_index_at(links: &[LinkArea], x: f32, y: f32) -> Option<usize> {
    links.iter().rposition(|l| l.rects.iter().any(|r| r.contains(x, y)))
}

/// Where the `#fragment` target `name` starts in `anchors` (a layout's
/// [`Layout::anchors`]), from the top, in CSS pixels.
pub fn anchor_in(anchors: &[(String, f32)], name: &str) -> Option<f32> {
    anchors.iter().find(|(n, _)| n == name).map(|(_, y)| *y)
}

/// A link's boxes, for clicks, focus and the accessibility tree. Also a
/// `<details>`'s summary's, with `link` [`TOGGLE`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct LinkArea {
    /// The link's element (or the summary, or the button).
    pub node: NodeId,
    /// An index into [`Doc::links`], or [`TOGGLE`] or [`COMMAND`].
    pub link: u32,
    /// Its boxes: one for each piece of it laid out, a line's part, say.
    pub rects: Vec<Rect>,
}

impl LinkArea {
    /// The box round all of its rectangles (a link wrapped over lines has
    /// one a line), for scrolling it into view; `None` if it has none.
    pub fn bounds(&self) -> Option<Rect> {
        let mut rects = self.rects.iter();
        let first = *rects.next()?;
        Some(rects.fold(first, |a, r| {
            let (x, y) = (a.x.min(r.x), a.y.min(r.y));
            let (right, bottom) = ((a.x + a.w).max(r.x + r.w), (a.y + a.h).max(r.y + r.h));
            Rect { x, y, w: right - x, h: bottom - y }
        }))
    }
}

/// A laid-out page: what to draw, and where its links, anchors and boxes are.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct Layout {
    /// The width it was laid out at, in CSS pixels.
    pub width: f32,
    /// The page's height, in CSS pixels.
    pub height: f32,
    /// The page's background, to fill the whole view with.
    pub background: Rgba,
    /// What to draw, in order, back to front.
    pub paints: Vec<Paint>,
    /// Links in document order, which is also their Tab order.
    pub links: Vec<LinkArea>,
    /// Where each `#fragment` target starts, by its name.
    pub anchors: Vec<(String, f32)>,
    /// Each laid-out node's border box (the first one, for an inline split over lines).
    pub boxes: FxHashMap<NodeId, Rect>,
    /// How many times layout stopped going deeper at [`MAX_DEPTH`], leaving
    /// out what was below. Zero for any tree [`Doc::validate`] passes that
    /// lays out as it should; more means a bug made layout recurse.
    pub cut_offs: u32,
    /// Layout ran out of fuel ([`fuel_budget`]) and stopped: what's here is
    /// the page down to where it got, and the rest is left out.
    pub truncated: bool,
    /// The fuel it used, out of its [`fuel_budget`].
    pub fuel_used: u64,
    /// The work it did, counted.
    pub stats: LayoutStats,
    /// Laid out only down to a line ([`layout_until`]): content below it is
    /// left out, and `height` is the page's height when last laid out whole
    /// (or as far as it got, if that's more).
    pub partial: bool,
}

/// What a layout did, counted: the same for the same page, width and
/// measure on any machine, so tests and CI can compare them where timings
/// would be noise. `html-bench` prints them for each page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct LayoutStats {
    /// Block boxes, table cells and inline boxes (images, inline-blocks) laid out.
    pub boxes: u64,
    /// Runs of text (text nodes) broken into words.
    pub text_runs: u64,
    /// Widths asked of the [`Measure`]: words, spaces, markers, parts of words.
    pub words: u64,
    /// Nodes' intrinsic widths found already worked out ([`Intrinsics`]), or not.
    pub intrinsic_hits: u64,
    /// Intrinsic widths that had to be worked out.
    pub intrinsic_misses: u64,
    /// Inline-blocks found already laid out at their width, or not.
    pub aside_hits: u64,
    /// Inline-blocks that had to be laid out again.
    pub aside_misses: u64,
    /// Table cells found laid out at their width last time, and copied.
    pub cells_reused: u64,
    /// Tables laid out and tables' columns measured.
    pub table_passes: u64,
    /// The most of those passes over any one table.
    pub most_table_passes: u64,
    /// Lines placed.
    pub lines: u64,
    /// Paints in the layout.
    pub paints: u64,
}

/// How deep layout's recursion may go (content in content, inline in inline,
/// intrinsic widths in intrinsic widths) before it stops and leaves out what's
/// below: three times [`crate::Limits`]'s default depth. An inline-block
/// takes two levels (its box's content, then its line's pieces), so a tree
/// within the limits needs a little over twice its depth and is never cut;
/// but a bug that makes layout recurse without going down the tree (as
/// anonymous tables did, PR 437) ends in a bad layout, not a stack overflow,
/// which can't be caught.
pub const MAX_DEPTH: u32 = 192;

/// Fuel a layout gets for each node of its tree.
pub const FUEL_PER_NODE: u64 = 200;

/// The work a layout of `doc` may do before it stops and returns the page as
/// far as it got, with [`Layout::truncated`] set: [`FUEL_PER_NODE`] for each
/// node, and one more for each byte of text, as each line holds at least one.
/// Laying out a box, an inline, a node's intrinsic widths, a line or a table
/// pass costs one. A page normally uses a small part of it; running out means
/// a bug made layout loop, and stopping turns a hung compositor into a page
/// cut short.
pub fn fuel_budget(doc: &Doc) -> u64 {
    FUEL_PER_NODE * doc.nodes.len() as u64 + text_bytes(doc) as u64
}

/// The bytes of text in `doc`'s text nodes and placeholders.
fn text_bytes(doc: &Doc) -> usize {
    doc.nodes
        .iter()
        .map(|n| match &n.kind {
            Kind::Text(t) | Kind::Placeholder(t) => t.len(),
            _ => 0,
        })
        .sum()
}

impl Layout {
    /// Checks what must hold for any page laid out within the limits, as tests
    /// and fuzzing do (it isn't run in normal use): every coordinate finite,
    /// every size non-negative, the width at most [`MAX_LENGTH`], the height
    /// at most [`MAX_LENGTH`] eight times for each of `doc`'s nodes (a box's
    /// height, and margins, borders and paddings above and below it, can each
    /// be that long) and once for each byte of text (a line each), and what's
    /// painted no further outside the page than that either (margins, borders,
    /// paddings and table spacing push content out past a narrow page).
    ///
    /// [`MAX_LENGTH`]: crate::style::MAX_LENGTH
    pub fn check(&self, doc: &Doc) -> Result<(), String> {
        let max = crate::style::MAX_LENGTH;
        let reach = max * (8 * doc.nodes.len() + text_bytes(doc)) as f32;
        if !(self.width.is_finite() && (0.0..=max).contains(&self.width)) {
            return Err(format!("width {}", self.width));
        }
        if !(self.height.is_finite() && (0.0..=reach).contains(&self.height)) {
            return Err(format!("height {}", self.height));
        }
        let point = |what: &str, x: f32, y: f32| {
            let fits = x.is_finite()
                && y.is_finite()
                && (-reach..=self.width + reach).contains(&x)
                && (-reach..=self.height + reach).contains(&y);
            if fits { Ok(()) } else { Err(format!("{what} at {x},{y}")) }
        };
        let rect = |what: &str, r: &Rect| {
            point(what, r.x, r.y)?;
            if r.w.is_finite() && r.h.is_finite() && r.w >= 0.0 && r.h >= 0.0 && r.w <= reach && r.h <= reach
            {
                Ok(())
            } else {
                Err(format!("{what} {}x{} at {},{}", r.w, r.h, r.x, r.y))
            }
        };
        let length = |what: &str, v: f32| {
            if v.is_finite() && v >= 0.0 { Ok(()) } else { Err(format!("{what} {v}")) }
        };
        for p in &self.paints {
            match p {
                Paint::Fill { rect: r, radius, .. } => {
                    rect("fill", r)?;
                    length("fill radius", *radius)?;
                }
                Paint::Line { rect: r, dash, .. } => {
                    rect("line", r)?;
                    if !(dash.is_finite() && *dash > 0.0) {
                        return Err(format!("line dash {dash}"));
                    }
                }
                Paint::Border { rect: r, widths, radius, .. } => {
                    rect("border", r)?;
                    length("border radius", *radius)?;
                    for w in widths {
                        length("border width", *w)?;
                    }
                }
                Paint::Text { x, y, font, letter_spacing, node, .. } => {
                    point("text", *x, *y)?;
                    length("font size", font.size)?;
                    if !letter_spacing.is_finite() {
                        return Err(format!("letter spacing {letter_spacing}"));
                    }
                    if *node as usize >= doc.nodes.len() {
                        return Err(format!("text of node {node}"));
                    }
                }
                Paint::Image { rect: r, node, opacity } => {
                    rect("image", r)?;
                    if !(0.0..=1.0).contains(opacity) || *node as usize >= doc.nodes.len() {
                        return Err(format!("image of node {node}, opacity {opacity}"));
                    }
                }
                Paint::Background { clip, rect: r, node, opacity, .. } => {
                    rect("background", clip)?;
                    rect("background picture", r)?;
                    if !(0.0..=1.0).contains(opacity) || *node as usize >= doc.nodes.len() {
                        return Err(format!("background of node {node}, opacity {opacity}"));
                    }
                }
                Paint::Clip { rect: r } => rect("clip", r)?,
                Paint::EndClip => {}
            }
        }
        let mut open = 0u32;
        for p in &self.paints {
            match p {
                Paint::Clip { .. } => open += 1,
                Paint::EndClip => open = open.checked_sub(1).ok_or("a clip ended that didn't start")?,
                _ => {}
            }
        }
        if open != 0 {
            return Err(format!("{open} clips left open"));
        }
        for l in &self.links {
            if l.link != TOGGLE && l.link != COMMAND && l.link as usize >= doc.links.len() {
                return Err(format!("link {}", l.link));
            }
            for r in &l.rects {
                rect("link", r)?;
            }
        }
        for (name, y) in &self.anchors {
            point(name, 0.0, *y)?;
        }
        for (node, r) in &self.boxes {
            if *node as usize >= doc.nodes.len() {
                return Err(format!("box of node {node}"));
            }
            rect("box", r)?;
        }
        Ok(())
    }

    /// The link under a point, if any: the innermost (see [`link_index_at`]).
    pub fn link_at(&self, x: f32, y: f32) -> Option<&LinkArea> {
        link_index_at(&self.links, x, y).map(|i| &self.links[i])
    }

    /// Where the `#fragment` target `name` starts, from the top, in CSS pixels.
    pub fn anchor(&self, name: &str) -> Option<f32> {
        anchor_in(&self.anchors, name)
    }

    /// The paints as text, rounded to whole pixels, for tests.
    pub fn dump(&self) -> String {
        let r = |r: &Rect| format!("{:.0},{:.0} {:.0}x{:.0}", r.x, r.y, r.w, r.h);
        let mut out = format!("size {:.0}x{:.0}\n", self.width, self.height);
        for p in &self.paints {
            let line = match p {
                Paint::Fill { rect, color, .. } => format!("fill {} {:?}", r(rect), color.0),
                Paint::Line { rect, color, dash } => format!("line {} {:?} dash {dash}", r(rect), color.0),
                Paint::Border { rect, widths, .. } => format!("border {} {:?}", r(rect), widths),
                Paint::Text { x, y, text, font, .. } => {
                    format!("text {x:.0},{y:.0} {:.0}px {text:?}", font.size)
                }
                Paint::Image { rect, node, .. } => format!("image {} node {node}", r(rect)),
                Paint::Background { clip, rect, repeat, node, .. } => {
                    format!("background {} in {} {repeat:?} node {node}", r(rect), r(clip))
                }
                Paint::Clip { rect } => format!("clip {}", r(rect)),
                Paint::EndClip => "end clip".into(),
            };
            out.push_str(&line);
            out.push('\n');
        }
        for l in &self.links {
            let what = match l.link {
                TOGGLE => "toggle".to_string(),
                COMMAND => "command".to_string(),
                l => l.to_string(),
            };
            out.push_str(&format!("link {what} {}\n", l.rects.iter().map(r).collect::<Vec<_>>().join(" ")));
        }
        for (name, y) in &self.anchors {
            out.push_str(&format!("anchor {name} {y:.0}\n"));
        }
        out
    }
}

/// Lays `doc` out at each of `widths` as a window being resized does, and
/// checks what must hold for any tree, as fuzzing (`fuzz/`) and the
/// regression tests (`tests/regressions/`) do: the tree passes
/// [`Doc::validate`]; at each width, laid out at that width and at its
/// [`fitting_width`], it passes [`Layout::check`] without running out of fuel
/// or cutting recursion off; and with intrinsic widths kept from one width to
/// the next it lays out just as it does fresh. Says what broke first. Text is
/// measured with [`FixedMeasure`].
pub fn check_widths(
    doc: &Doc,
    widths: &[f32],
    image_size: &dyn Fn(NodeId) -> Option<(f32, f32)>,
) -> Result<(), String> {
    // What's expected to differ between a fresh layout and one with kept
    // caches: the work counted, and the fuel that work used.
    let result = |mut l: Layout| {
        l.stats = LayoutStats::default();
        l.fuel_used = 0;
        l
    };
    doc.validate(&crate::Limits::default()).map_err(|e| format!("tree fails validation: {e}"))?;
    let mut kept = Intrinsics::default();
    let measure = &mut FixedMeasure;
    for &width in widths {
        let at = fitting_width(doc, width, measure, image_size, &mut kept);
        let fresh_at = fitting_width(doc, width, measure, image_size, &mut Intrinsics::default());
        if at != fresh_at {
            return Err(format!("at {width}px: kept caches changed the fitting width, {fresh_at} to {at}"));
        }
        for (w, view) in [(width, width), (at, width)] {
            let at = |what: String| format!("at {w}px in {view}px: {what}");
            let l = layout_in_view(doc, w, view, measure, image_size, &mut Intrinsics::default());
            l.check(doc).map_err(at)?;
            if l.truncated {
                return Err(at(format!("ran out of fuel ({} used)", l.fuel_used)));
            }
            if l.cut_offs > 0 {
                return Err(at(format!("recursion cut off {} times", l.cut_offs)));
            }
            let kept_layout = layout_in_view(doc, w, view, measure, image_size, &mut kept);
            if result(kept_layout) != result(l) {
                return Err(at("kept caches changed the layout".into()));
            }
        }
    }
    Ok(())
}

/// Lays `doc` out `width` CSS pixels wide. `image_size` gives a decoded
/// image's natural size, when it has one.
pub fn layout(
    doc: &Doc,
    width: f32,
    measure: &mut dyn Measure,
    image_size: &dyn Fn(NodeId) -> Option<(f32, f32)>,
) -> Layout {
    layout_keeping(doc, width, measure, image_size, &mut Intrinsics::default())
}

/// Nodes' intrinsic (min-content, max-content) widths, kept from one layout of
/// a page to the next. They don't depend on the width a page is laid out at,
/// only on its styles (which can change with the width, by media query band:
/// then they're worked out again) and its pictures' sizes, so a page laid out
/// at width after width (a window being resized) measures each table's
/// columns once. Keep one per page, and a new one when its pictures' sizes
/// change.
///
/// It keeps text's widths too, which hold in every band: each text node's
/// words measured once (in a list by node, so a layout finds them
/// with no hashing or string work), and anything else measured (spaces,
/// list markers, alt text) by font and text. A resize then asks the
/// [`Measure`] for nothing it measured before. Keep one per page and
/// measure: a page's text nodes are looked up by their place in its tree.
#[derive(Debug, Default, Clone)]
pub struct Intrinsics {
    band: Option<usize>,
    widths: FxHashMap<NodeId, (f32, f32)>,
    /// Tables' grids and columns, and the column widths each was last laid
    /// out with (both, like `widths`, for this band).
    tables: Tables,
    /// Table cells and inline-blocks as last laid out, each at (0, 0) at
    /// one width (for this band): laid out again at that width, they're
    /// copied instead. A cell is kept once it's laid out at the same width
    /// twice running, so a page's first layout copies nothing out.
    cells: Vec<Option<KeptCell>>,
    asides: FxHashMap<NodeId, Arc<Fragment>>,
    runs: Runs,
    measured: Measured,
    /// A space's width in each font measured, found by looking through:
    /// pages use a few fonts.
    spaces: Vec<(FontKey, f32)>,
    /// A list for where a line may break inside a word, kept so breaking
    /// lines inside words allocates nothing.
    breaks: Vec<usize>,
    /// Each node's parent, and the bytes of text in the page: they depend on
    /// the page alone, so they're worked out in its first layout.
    parents: Vec<NodeId>,
    text_bytes: usize,
    /// Which of the page's text nodes have right-to-left text (see
    /// [`has_rtl`]), and whether any do.
    rtl_nodes: Vec<bool>,
    rtl_text: bool,
    /// Whether any of the page's styles is right-to-left.
    rtl_styles: bool,
    /// Blocks' pieces' bidi levels (see [`Engine::block_levels`]), for this
    /// band.
    bidi_levels: FxHashMap<NodeId, ((usize, usize), Vec<u8>)>,
    /// Each node's style in this band, as its index in [`Doc::styles`].
    styles: Vec<u16>,
    /// The page's height when last laid out whole, for a layout of only
    /// what's on screen to give as its own ([`layout_until`]).
    height: f32,
    /// How many paints the last whole layout made: the next one reserves
    /// room for as many, so its list needn't grow by doubling.
    paints: usize,
    /// Which inlines hold blocks (laid out as blocks among the text), as
    /// found so far in this band: 0 not known yet, 1 no, 2 yes.
    holds: Vec<Cell<u8>>,
}

/// A table cell (or a flex row's item) as last laid out: only the width and
/// opacity, or all of it.
#[derive(Debug, Clone)]
enum KeptCell {
    Seen { w: u32, opacity: u32 },
    Laid(Arc<Fragment>),
}

/// A box laid out at (0, 0): what it put in the sink, at what width and
/// opacity, and what laying it out took (fuel, and how much deeper it went),
/// so copying it is done only where laying it out again would have had both.
#[derive(Debug)]
struct Fragment {
    w: u32,
    opacity: u32,
    laid: Laid,
    sink: Sink,
    fuel: u64,
    depth: u32,
}

/// A table by its node and its first part (an anonymous table's node is its
/// container, which can hold more than one).
type TableKey = (NodeId, NodeId);

#[derive(Debug, Default, Clone)]
struct Tables {
    shapes: FxHashMap<TableKey, Arc<TableShape>>,
    /// The width last shared among a table's columns (as bits), and how.
    widths: FxHashMap<TableKey, (u32, Vec<f32>)>,
}

/// A table's cells on their grid, and its columns' widths as content and
/// markup ask: worked out once a band, whatever width it's laid out at.
#[derive(Debug)]
struct TableShape {
    grid: Grid,
    columns: Columns,
}

/// Widths measured, by font and then text: looked up by `&str`, so finding
/// one allocates nothing.
type Measured = FxHashMap<FontKey, FxHashMap<String, f32>>;

/// A font as a key: its fields, the size as bits.
type FontKey = (u8, u32, u16, bool);

fn font_key(f: &Font) -> FontKey {
    (f.family as u8, f.size.to_bits(), f.weight, f.italic)
}

/// Text nodes' words, spaces and breaks, each measured in one of the page's
/// styles: what line breaking needs of them at any width. One list holds
/// every node's pieces, so keeping them costs a few allocations, not one a node.
#[derive(Debug, Clone, Default)]
struct Runs {
    /// By node.
    at: Vec<Option<Run>>,
    pieces: Vec<RunPiece>,
    /// Pieces of runs measured again in another style, no longer used.
    stale: usize,
}

/// Where a text node's pieces are in [`Runs::pieces`].
#[derive(Debug, Clone)]
struct Run {
    /// The style (its index in [`Doc::styles`]) it was measured in, and the
    /// length of the text it was measured from: measured again if either changes.
    style: u32,
    len: u32,
    from: u32,
    to: u32,
    /// The text as its `text-transform` made it, when that changed it.
    transformed: Option<Box<str>>,
}

#[derive(Debug, Clone, Copy)]
enum RunPiece {
    /// A word: its bytes in the (transformed) text, and its width.
    Word {
        start: u32,
        end: u32,
        width: f32,
    },
    /// A space or tab: its width, and a plain space's in its font.
    Space {
        width: f32,
        natural: f32,
    },
    Break,
}

/// [`layout`], with intrinsic widths kept in `kept` from earlier layouts of
/// the same page with the same pictures' sizes.
pub fn layout_keeping(
    doc: &Doc,
    width: f32,
    measure: &mut dyn Measure,
    image_size: &dyn Fn(NodeId) -> Option<(f32, f32)>,
    kept: &mut Intrinsics,
) -> Layout {
    layout_in_view(doc, width, width, measure, image_size, kept)
}

/// The width a page is best laid out at in a view `view` wide: the view's
/// width, or the page's min-content width where that's wider (a 600px table
/// in a narrower view). Laid out narrower than that, it would overflow its
/// width anyway, and only what flows beside the overflowing part would wrap
/// to the view; laid out at it, the page keeps one shape at every narrower
/// width of the view (in one media query band), to be shown smaller to fit.
/// Intrinsic widths are kept in `kept` as for [`layout_keeping`].
pub fn fitting_width(
    doc: &Doc,
    view: f32,
    measure: &mut dyn Measure,
    image_size: &dyn Fn(NodeId) -> Option<(f32, f32)>,
    kept: &mut Intrinsics,
) -> f32 {
    let _span = tracing::info_span!("layout.fitting_width").entered();
    let view = view.clamp(1.0, crate::style::MAX_LENGTH);
    let mut e = Engine::new(doc, view, measure, image_size, kept);
    let (min, _) = e.contribution(0);
    e.keep(kept);
    view.max(min.ceil()).min(crate::style::MAX_LENGTH)
}

/// [`layout_keeping`] at `width`, with its media queries matched as for a
/// view `view` wide: for a page laid out at its [`fitting_width`].
pub fn layout_in_view(
    doc: &Doc,
    width: f32,
    view: f32,
    measure: &mut dyn Measure,
    image_size: &dyn Fn(NodeId) -> Option<(f32, f32)>,
    kept: &mut Intrinsics,
) -> Layout {
    layout_until(doc, width, view, f32::INFINITY, measure, image_size, kept)
}

/// [`layout_in_view`], but only down to `until` px from the top: what
/// starts below that (a block, a line, a table row) is left out, so the
/// cost doesn't grow with the page's length. For a window being resized:
/// lay out what's on screen and a screenful more, and lay it all out once
/// the size settles. If anything was left out the layout is
/// [`Layout::partial`], and its height is the page's when last laid out
/// whole. What it lays out is as a whole layout has it, and nothing left
/// unfinished is kept in `kept`, so the next whole layout is as a fresh one.
pub fn layout_until(
    doc: &Doc,
    width: f32,
    view: f32,
    until: f32,
    measure: &mut dyn Measure,
    image_size: &dyn Fn(NodeId) -> Option<(f32, f32)>,
    kept: &mut Intrinsics,
) -> Layout {
    let _span = tracing::info_span!("layout").entered();
    let width = width.clamp(1.0, crate::style::MAX_LENGTH);
    let mut e = Engine::new(doc, view.clamp(1.0, crate::style::MAX_LENGTH), measure, image_size, kept);
    e.until = until;
    // A box for each node laid out, at most: room for them all up front, so
    // the list never grows. Growing it means copying it whenever the
    // allocator can't extend it in place, which depends on what else is on
    // the heap (one page's resize counted 4% more for that alone).
    e.sink.boxes.reserve(doc.nodes.len());
    // Paints, as many as last time: a page's resizes paint much the same,
    // and growing the list costs a copy at every doubling.
    e.sink.paints.reserve(kept.paints);
    let root = e.style(0).clone();
    // The root's side margins (the body's `margin`, 8px by default, as in a
    // browser) inset everything, and `margin: 0 auto` with a width centres it.
    let (w, left) = e.block_width(0, width, TextAlign::Start);
    // The root's top margin, collapsed with its first child's: laid out
    // below it, rather than moved down after, which would cost a pass over
    // every paint.
    let top = e.collapsed_top(0, width);
    let laid = e.block_box(0, left, top, w, 1.0);
    let margins = top + e.collapsed_bottom(0, width);
    let sink = std::mem::take(&mut e.sink);
    e.keep(kept);
    // Negative margins can pull the content up past the top, but a page is
    // never less than empty.
    let mut height = (laid.height + margins).max(0.0);
    let partial = e.cuts > 0;
    if partial {
        height = height.max(kept.height);
    } else {
        kept.height = height;
        kept.paints = sink.paints.len();
    }
    let mut out = Layout {
        width,
        height,
        background: root.background,
        paints: sink.paints,
        links: Vec::new(),
        anchors: sink.anchors,
        boxes: FxHashMap::default(),
        cut_offs: e.cut_offs,
        truncated: e.out_of_fuel,
        fuel_used: e.budget - e.fuel,
        stats: e.stats,
        partial,
    };
    out.links = group_links(sink.links);
    out.boxes = box_map(sink.boxes);
    out.stats.paints = out.paints.len() as u64;
    out
}

fn group_links(areas: Vec<(NodeId, u32, Rect)>) -> Vec<LinkArea> {
    // Made the size they can come to at once, not grown (and rehashed) as
    // areas are added.
    let mut out: Vec<LinkArea> = Vec::with_capacity(areas.len());
    let mut at: FxHashMap<NodeId, usize> =
        FxHashMap::with_capacity_and_hasher(areas.len(), Default::default());
    for (node, link, rect) in areas {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            continue;
        }
        match at.get(&node) {
            Some(&i) => out[i].rects.push(rect),
            None => {
                at.insert(node, out.len());
                out.push(LinkArea { node, link, rects: vec![rect] });
            }
        }
    }
    out.sort_by_key(|l| l.node);
    out
}

/// What laying out puts somewhere, so a part laid out before its place is
/// known can be moved there.
#[derive(Clone, Debug, Default)]
struct Sink {
    paints: Vec<Paint>,
    links: Vec<(NodeId, u32, Rect)>,
    anchors: Vec<(String, f32)>,
    /// Each node's border box, in the order found: a later one replaces an
    /// earlier one for the same node if its flag says so.
    boxes: Vec<(NodeId, Rect, bool)>,
}

/// A table cell laid out aside in the sink: the places held for its box's
/// paints, and what it put between two marks.
struct Held {
    under_at: usize,
    under_n: usize,
    from: Mark,
    to: Mark,
}

/// Where a [`Sink`]'s lists had got to.
#[derive(Clone, Copy, Default)]
struct Mark {
    paints: usize,
    links: usize,
    anchors: usize,
    boxes: usize,
}

impl Paint {
    fn offset(&mut self, dx: f32, dy: f32) {
        match self {
            Paint::Fill { rect, .. }
            | Paint::Line { rect, .. }
            | Paint::Border { rect, .. }
            | Paint::Image { rect, .. }
            | Paint::Clip { rect } => rect.offset(dx, dy),
            Paint::Background { clip, rect, .. } => {
                clip.offset(dx, dy);
                rect.offset(dx, dy);
            }
            Paint::Text { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Paint::EndClip => {}
        }
    }
}

/// The boxes as a map, each node's first unless a later one replaces it.
fn box_map(boxes: Vec<(NodeId, Rect, bool)>) -> FxHashMap<NodeId, Rect> {
    let mut out = FxHashMap::with_capacity_and_hasher(boxes.len(), Default::default());
    for (n, r, replace) in boxes {
        if replace {
            out.insert(n, r);
        } else {
            out.entry(n).or_insert(r);
        }
    }
    out
}

impl Sink {
    fn offset(&mut self, dx: f32, dy: f32) {
        for p in &mut self.paints {
            p.offset(dx, dy);
        }
        for (_, _, r) in &mut self.links {
            r.offset(dx, dy);
        }
        for (_, y) in &mut self.anchors {
            *y += dy;
        }
        for (_, r, _) in &mut self.boxes {
            r.offset(dx, dy);
        }
    }

    /// How much of each list is filled so far.
    fn mark(&self) -> Mark {
        Mark {
            paints: self.paints.len(),
            links: self.links.len(),
            anchors: self.anchors.len(),
            boxes: self.boxes.len(),
        }
    }

    /// Moves what was put between two marks.
    fn offset_between(&mut self, from: Mark, to: Mark, dx: f32, dy: f32) {
        for p in &mut self.paints[from.paints..to.paints] {
            p.offset(dx, dy);
        }
        for (_, _, r) in &mut self.links[from.links..to.links] {
            r.offset(dx, dy);
        }
        for (_, y) in &mut self.anchors[from.anchors..to.anchors] {
            *y += dy;
        }
        for (_, r, _) in &mut self.boxes[from.boxes..to.boxes] {
            r.offset(dx, dy);
        }
    }
}

/// What a block's layout tells its parent.
#[derive(Clone, Copy, Debug, Default)]
struct Laid {
    /// The border box's height.
    height: f32,
    first_baseline: Option<f32>,
    last_baseline: Option<f32>,
}

/// The most floats beside one another: more are laid out as blocks, so
/// placing each stays cheap.
const MAX_FLOATS: usize = 64;

/// A float's margin box, placed in the block formatting context being laid
/// out: lines beside it are shortened, and boxes that can't go under it
/// (tables, pictures) are narrowed.
#[derive(Clone, Copy, Debug)]
struct Float {
    left: bool,
    x0: f32,
    x1: f32,
    top: f32,
    bottom: f32,
}

/// A child of a block in flow order, with the link it's inside (if the link
/// is an inline that holds blocks, as `<a><div>…</div></a>` does).
#[derive(Clone, Copy)]
enum Flow {
    Inline(NodeId, Option<(NodeId, u32)>),
    Block(NodeId, Option<(NodeId, u32)>),
}

struct Engine<'a> {
    doc: &'a Doc,
    m: &'a mut dyn Measure,
    image_size: &'a dyn Fn(NodeId) -> Option<(f32, f32)>,
    sink: Sink,
    /// Each node's (min-content, max-content) widths, once worked out.
    intrinsic: FxHashMap<NodeId, (f32, f32)>,
    tables: Tables,
    /// Passes made over each table in this layout, for [`LayoutStats::most_table_passes`].
    passes: FxHashMap<TableKey, u64>,
    /// Text nodes' words measured, by node, and other widths measured (kept
    /// in [`Intrinsics`]).
    runs: Runs,
    measured: Measured,
    spaces: Vec<(FontKey, f32)>,
    /// See [`Intrinsics`]'s list of the same name.
    breaks: Vec<usize>,
    parents: Vec<NodeId>,
    /// Each node's style in this band, as its index in [`Doc::styles`].
    styles: Vec<u16>,
    /// Table cells and inline-blocks as laid out before (see [`Intrinsics`]).
    /// An inline-block is laid out aside to learn its size and then placed,
    /// so placing one reuses that work (nested ones would otherwise cost
    /// twice as much at each level).
    cells: Vec<Option<KeptCell>>,
    asides: FxHashMap<NodeId, Arc<Fragment>>,
    /// Inline-blocks this layout has laid out or copied already: copying one
    /// again is free, as using its layout again within a layout always was.
    asides_used: Vec<NodeId>,
    /// The deepest the recursion went, counted as in [`MAX_DEPTH`].
    deepest: u32,
    /// How deep the recursion is, counted as in [`MAX_DEPTH`].
    depth: u32,
    /// Times it stopped there.
    cut_offs: u32,
    /// The fuel it started with, and what's left.
    budget: u64,
    /// The bytes of text in the page, for sizing [`Runs::pieces`].
    text_bytes: usize,
    /// Whether the page has right-to-left text or blocks, whose lines may
    /// need putting in the order they're seen, and which text nodes have
    /// right-to-left text.
    bidi: bool,
    rtl_nodes: Vec<bool>,
    bidi_levels: FxHashMap<NodeId, ((usize, usize), Vec<u8>)>,
    fuel: u64,
    /// It ran out.
    out_of_fuel: bool,
    /// Where to stop: content that would start below this (in the
    /// coordinates of what's being laid out now) is left out, for a layout
    /// of only what's on screen ([`layout_until`]). Infinite otherwise.
    until: f32,
    /// Times it stopped there.
    cuts: u32,
    /// The top of the run of inline content being broken into lines, in the
    /// same coordinates as `until`: no line of it starts higher.
    run_top: f32,
    stats: LayoutStats,
    /// Inside intrinsic widths or a table already, for tracing spans only
    /// around the outermost (they recurse).
    in_intrinsic: bool,
    in_table: bool,
    /// Which inlines hold blocks, for this band: 0 not known yet, 1 no, 2 yes.
    holds: Vec<Cell<u8>>,
    /// Lists lent to each inline run in turn (see [`Scratch`]).
    scratch: Scratch<'a>,
    /// Making pieces only for their widths (intrinsic widths): inline-blocks
    /// aren't laid out to learn their heights.
    widths_only: bool,
    /// The height the next [`Engine::block_box`] is at least: a stretched
    /// flex item's.
    forced_height: Option<f32>,
    /// The floats placed so far in the block formatting context being laid
    /// out, in the coordinates of what's being laid out now.
    floats: Vec<Float>,
}

/// `l` in pixels, a percentage of `of`: within [`MAX_LENGTH`] either way, as
/// normalizing keeps lengths, since a percentage of a percentage (a 900%
/// table in a 900% table, and so on down) would otherwise grow without end.
///
/// [`MAX_LENGTH`]: crate::style::MAX_LENGTH
fn px(l: Length, of: f32) -> f32 {
    let max = crate::style::MAX_LENGTH;
    match l {
        Length::Px(p) => p,
        Length::Percent(p) => (p / 100.0 * of).clamp(-max, max),
        Length::Auto => 0.0,
    }
}

/// Two margins that touch, as one: the largest positive and the most negative.
fn collapse(a: f32, b: f32) -> f32 {
    a.max(0.0).max(b.max(0.0)) + a.min(0.0).min(b.min(0.0))
}

/// Whether text in `s` may wrap at its spaces.
fn wraps_in(s: &Style) -> bool {
    matches!(s.white_space, WhiteSpace::Normal | WhiteSpace::PreWrap | WhiteSpace::PreLine)
}

/// The soft hyphen (`&shy;`): a place a word may break, showing a hyphen
/// only if it does.
const SOFT_HYPHEN: char = '\u{ad}';

/// Whether a word might have places inside it a line may break, by a quick
/// look: letters, digits and the punctuation that never breaks between them
/// (UAX 14's AL, NU, IS and QU) don't. Most words are these.
fn may_break_inside(word: &str) -> bool {
    !word.bytes().all(|b| b.is_ascii_alphanumeric() || b".,;:'\"".contains(&b))
}

/// Where a line may break inside `word` (UAX 14), as byte offsets into
/// `out`: each the end of a part that may end a line. Not its ends.
fn breaks_inside(word: &str, out: &mut Vec<usize>) {
    out.clear();
    out.extend(unicode_linebreak::linebreaks(word).map(|(at, _)| at).filter(|&at| at > 0 && at < word.len()));
}

/// What to do with a word that doesn't fit the room left on its line,
/// breaking it inside where UAX 14 allows ([`Engine::break_inside`]).
enum Found<'a> {
    /// Its first part, up to a byte offset, ends the line: drawn so, so wide.
    Fits((usize, Cow<'a, str>, f32)),
    /// End the line before the word, and try it again on the next.
    EndLine,
    /// It has nowhere to break inside: placed as any word is.
    NoBreak,
    /// No part fits even a line of its own: broken between letters instead.
    Letters,
}

/// `word` up to byte `end` as a line ends with it: drawn as it is, or at a
/// soft hyphen, with a hyphen in its place. And its width, by `measure`.
fn part_of<'a>(word: &Cow<'a, str>, end: usize, measure: impl FnOnce(&str) -> f32) -> (Cow<'a, str>, f32) {
    let part = slice(word, 0..end);
    let part = match part.strip_suffix(SOFT_HYPHEN) {
        Some(before) => Cow::Owned(format!("{before}-")),
        None => part,
    };
    let w = measure(&part);
    (part, w)
}

/// Bytes `range` of `text`, still borrowed from the page if `text` is.
fn slice<'a>(text: &Cow<'a, str>, range: std::ops::Range<usize>) -> Cow<'a, str> {
    match text {
        Cow::Borrowed(t) => Cow::Borrowed(&t[range]),
        Cow::Owned(t) => Cow::Owned(t[range].to_owned()),
    }
}

fn line_height(s: &Style) -> f32 {
    match s.line_height {
        LineHeight::Normal => s.font_size * 1.2,
        LineHeight::Px(p) => p,
        LineHeight::Factor(f) => f * s.font_size,
    }
}

fn faded(c: Rgba, opacity: f32) -> Rgba {
    Rgba([c.0[0], c.0[1], c.0[2], (c.0[3] as f32 * opacity).round() as u8])
}

/// One thing on a line: a word, a space, an inline box's edge, or a box.
#[derive(Clone)]
enum Piece<'a> {
    /// A word: borrowed from the page's text unless a transform changed it.
    Word {
        node: NodeId,
        text: Cow<'a, str>,
        width: f32,
        link: Option<(NodeId, u32)>,
    },
    Space {
        node: NodeId,
        width: f32,
        /// A plain space's width in its font (with its letter-spacing): a
        /// space this wide joins the words either side into one run of text.
        natural: f32,
        link: Option<(NodeId, u32)>,
        keep: bool,
    },
    Open {
        node: NodeId,
        width: f32,
    },
    Close {
        node: NodeId,
        width: f32,
    },
    Atomic {
        node: NodeId,
        width: f32,
        height: f32,
        baseline: f32,
        link: Option<(NodeId, u32)>,
    },
    Break,
}

/// Lists an inline run needs while it's laid out, kept between runs so a
/// page's paragraphs and lines reuse them rather than each growing its own.
#[derive(Default)]
struct Scratch<'a> {
    /// The run's pieces, in order.
    pieces: Vec<Piece<'a>>,
    /// The same pieces once broken into lines, spaces at line ends dropped.
    placed: Vec<Piece<'a>>,
    /// Each line's range of `placed`.
    lines: Vec<Line>,
    /// Paints for one line's text, after its boxes'.
    text_paints: Vec<Paint>,
    /// A right-to-left line's pieces in the order they're seen, as indexes
    /// (see [`Engine::visual_order`]), each piece's embedding level, and
    /// where each was placed (x, width), by index.
    order: Vec<usize>,
    levels: Vec<u8>,
    /// The embedding level of each of a block's placed pieces, if it has
    /// right-to-left text, and the index of the piece each was placed from.
    block_levels: Vec<u8>,
    sources: Vec<u32>,
    placed_at: Vec<(f32, f32)>,
    /// A line's text, and where each piece's starts in it.
    line_text: String,
    starts: Vec<usize>,
}

/// Whether `text` has a character from a right-to-left script (Hebrew,
/// Arabic and their neighbours, their presentation forms, the RTL blocks of
/// the supplementary planes) or a right-to-left mark. A line with none, in a
/// left-to-right block, is already in the order it's seen.
fn has_rtl(text: &str) -> bool {
    // Every page's text is looked at once, so by bytes: those that start
    // right-to-left characters in UTF-8 (U+0590 is D6 90), checked only
    // where a byte that high is found.
    let b = text.as_bytes();
    // Most text nodes are a few ASCII bytes: this answers those in a few
    // instructions, where the loop below takes dozens to get going.
    if b.is_ascii() {
        return false;
    }
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    // Each 32 bytes' largest, which compiles to vector instructions, and
    // only where that's high, each byte: text with a curly quote or two
    // (E2) is checked there, not all through.
    b.chunks(32).enumerate().any(|(n, c)| {
        c.iter().fold(0, |m, &x| m.max(x)) >= 0xD6
            && (n * 32..n * 32 + c.len())
                .filter(|&i| b[i] >= 0xD6)
                .any(|i| rtl_start(b[i], at(i + 1), at(i + 2)))
    })
}

/// Whether the character whose UTF-8 starts with `lead`, `b1`, `b2` is
/// right-to-left (see [`has_rtl`]).
fn rtl_start(lead: u8, b1: u8, b2: u8) -> bool {
    match lead {
        // U+0590–U+07FF.
        0xD6 => b1 >= 0x90,
        0xD7..=0xDF => true,
        // U+0800–U+08FF.
        0xE0 => matches!(b1, 0xA0..=0xA3),
        // RLM, RLE, RLO, RLI.
        0xE2 => matches!((b1, b2), (0x80, 0x8F | 0xAB | 0xAE) | (0x81, 0xA7)),
        // U+FB1D–U+FDFF, U+FE70–U+FEFF.
        0xEF => matches!((b1, b2), (0xAC, 0x9D..) | (0xAD..=0xB7, _) | (0xB9, 0xB0..) | (0xBA..=0xBB, _)),
        // U+10800–U+10FFF, U+1E800–U+1EFFF.
        0xF0 => matches!((b1, b2), (0x90 | 0x9E, 0xA0..)),
        _ => false,
    }
}

/// A piece's level before it's known (see [`Quick`]), and an inline box
/// edge's, which has no text (see [`Engine::levels_of`]).
const PENDING: u8 = u8::MAX - 1;
const EDGE: u8 = u8::MAX;

/// A character's bidi class, looked up in the table only outside ASCII
/// letters, digits and space and the Hebrew and Arabic letters.
fn class_of(c: char) -> unicode_bidi::BidiClass {
    use unicode_bidi::BidiClass::*;
    match c {
        'a'..='z' | 'A'..='Z' => L,
        '0'..='9' => EN,
        ' ' => WS,
        '\u{5D0}'..='\u{5EA}' => R,
        '\u{620}'..='\u{64A}' => AL,
        _ => unicode_bidi::bidi_class(c),
    }
}

/// UAX 9's embedding levels where it comes down to a few of its rules, fed
/// one character at a time with the unit (a piece, a byte) it's part of, as
/// one paragraph: for text of letters (L, R, AL), digits (EN, AN) with no
/// separator or terminator touching them, spaces, punctuation other than
/// brackets, and marks, with no explicit embeddings. Then digits after
/// Arabic letters are Arabic numbers (W2) and after Latin ones are Latin
/// (W7); a run of neutrals between text of one direction takes it, numbers
/// counting as right-to-left, and otherwise the paragraph's (N1, N2);
/// numbers sit two levels in (I1, I2). A unit gets its first character's
/// level. In one pass, allocating nothing, where the whole algorithm copies
/// the text and makes a dozen lists.
struct Quick {
    rtl: bool,
    /// The direction neutrals see before them (true: right to left): the
    /// paragraph's at its start (sos).
    dir_before: bool,
    /// The last letter's class, for digits.
    letter: unicode_bidi::BidiClass,
    /// The first unit of the run of neutrals being read.
    neutrals: Option<usize>,
    /// The class of the character before, for a mark (W1) and to keep
    /// separators away from digits.
    before: Option<unicode_bidi::BidiClass>,
    /// The unit the character before was part of.
    unit: Option<usize>,
}

impl Quick {
    fn new(rtl: bool) -> Quick {
        let letter = if rtl { unicode_bidi::BidiClass::R } else { unicode_bidi::BidiClass::L };
        Quick { rtl, dir_before: rtl, letter, neutrals: None, before: None, unit: None }
    }

    /// Levels: left-to-right letters', right-to-left ones', numbers', and
    /// the paragraph's own.
    fn levels(&self) -> (u8, u8, u8, u8) {
        if self.rtl { (2, 1, 2, 1) } else { (0, 1, 2, 0) }
    }

    /// Reads `c`, part of `unit`, setting units' levels in `out` (each
    /// [`EDGE`] to begin with) as they're known. False for text this
    /// doesn't cover, with `out` unfinished.
    fn push(&mut self, unit: usize, c: char, out: &mut [u8]) -> bool {
        use unicode_bidi::BidiClass::*;
        let (l, r, number, base) = self.levels();
        let mut class = class_of(c);
        if class == NSM {
            class = match self.before {
                Some(b) => b,
                None => return false,
            };
        }
        let strong = match class {
            L => {
                self.letter = L;
                Some((l, false))
            }
            R | AL => {
                self.letter = class;
                Some((r, true))
            }
            EN | AN if matches!(self.before, Some(ES | ET | CS)) => return false,
            EN if self.letter == L => Some((l, false)),
            EN | AN => Some((number, true)),
            ES | ET | CS if matches!(self.before, Some(EN | AN)) => return false,
            ON if matches!(c, '(' | ')' | '[' | ']' | '{' | '}') => return false,
            ON if !c.is_ascii() && c != '\u{FFFC}' => return false,
            WS | ON | CS | ES | ET | S => None,
            _ => return false,
        };
        let first = self.unit != Some(unit);
        match strong {
            Some((level, dir)) => {
                if let Some(from) = self.neutrals.take() {
                    let to = if dir == self.dir_before { if dir { r } else { l } } else { base };
                    out[from..unit + 1].iter_mut().filter(|v| **v == PENDING).for_each(|v| *v = to);
                }
                self.dir_before = dir;
                if first {
                    out[unit] = level;
                }
            }
            None => {
                self.neutrals.get_or_insert(unit);
                if first {
                    out[unit] = PENDING;
                }
            }
        }
        self.before = Some(class);
        self.unit = Some(unit);
        true
    }

    /// Neutrals at the end meet the paragraph's direction (eos), and take it.
    fn finish(&mut self, out: &mut [u8]) {
        let base = self.levels().3;
        if let Some(from) = self.neutrals.take() {
            out[from..].iter_mut().filter(|v| **v == PENDING).for_each(|v| *v = base);
        }
    }
}

/// One line of a run: its pieces, `start..end` in the run's list of placed
/// pieces, and their width.
#[derive(Clone, Copy)]
struct Line {
    start: usize,
    end: usize,
    width: f32,
}

impl<'a> Engine<'a> {
    /// An engine for `doc` in a view `view` wide (which picks its media query
    /// band), with the intrinsic widths kept in `kept` for that band.
    fn new(
        doc: &'a Doc,
        view: f32,
        m: &'a mut dyn Measure,
        image_size: &'a dyn Fn(NodeId) -> Option<(f32, f32)>,
        kept: &mut Intrinsics,
    ) -> Engine<'a> {
        let band = doc.band(view);
        let new_band = kept.band != Some(band);
        if new_band {
            // Intrinsic widths depend on the band's styles; text's widths
            // don't (a run measured in another style is measured again).
            kept.band = Some(band);
            kept.widths.clear();
            kept.tables = Tables::default();
            kept.cells.iter_mut().for_each(|c| *c = None);
            kept.asides.clear();
            kept.bidi_levels.clear();
        }
        let mut runs = std::mem::take(&mut kept.runs);
        runs.at.resize(doc.nodes.len(), None);
        let mut parents = std::mem::take(&mut kept.parents);
        if parents.len() != doc.nodes.len() {
            parents.clear();
            parents.resize(doc.nodes.len(), 0);
            kept.text_bytes = 0;
            kept.rtl_nodes.clear();
            for (i, n) in doc.nodes.iter().enumerate() {
                for &c in &n.children {
                    parents[c as usize] = i as NodeId;
                }
                if let Kind::Text(t) | Kind::Placeholder(t) = &n.kind {
                    kept.text_bytes += t.len();
                    // Listed only on pages with some: most have none.
                    if has_rtl(t) {
                        kept.rtl_nodes.resize(doc.nodes.len(), false);
                        kept.rtl_nodes[i] = true;
                    }
                }
            }
            kept.rtl_text = !kept.rtl_nodes.is_empty();
            kept.rtl_styles = doc.styles.iter().any(|s| s.rtl);
        }
        let bytes = kept.text_bytes;
        // Pages with nothing right-to-left, nearly all, skip bidi (#805).
        let bidi = kept.rtl_text || kept.rtl_styles;
        let rtl_nodes = std::mem::take(&mut kept.rtl_nodes);
        let bidi_levels = std::mem::take(&mut kept.bidi_levels);
        let mut styles = std::mem::take(&mut kept.styles);
        if new_band || styles.len() != doc.nodes.len() {
            styles.clear();
            styles.extend(doc.nodes.iter().map(|n| {
                let set = &doc.sets[n.style as usize];
                set[band.min(set.len() - 1)]
            }));
        }
        let mut holds = std::mem::take(&mut kept.holds);
        if new_band || holds.len() != doc.nodes.len() {
            holds.clear();
            holds.resize(doc.nodes.len(), Cell::new(0));
        }
        let budget = FUEL_PER_NODE * doc.nodes.len() as u64 + bytes as u64;
        Engine {
            doc,
            m,
            image_size,
            sink: Sink::default(),
            intrinsic: std::mem::take(&mut kept.widths),
            tables: std::mem::take(&mut kept.tables),
            passes: FxHashMap::default(),
            runs,
            measured: std::mem::take(&mut kept.measured),
            spaces: std::mem::take(&mut kept.spaces),
            breaks: std::mem::take(&mut kept.breaks),
            parents,
            styles,
            cells: std::mem::take(&mut kept.cells),
            asides: std::mem::take(&mut kept.asides),
            asides_used: Vec::new(),
            deepest: 0,
            depth: 0,
            cut_offs: 0,
            budget,
            fuel: budget,
            text_bytes: bytes,
            bidi,
            rtl_nodes,
            bidi_levels,
            out_of_fuel: false,
            until: f32::INFINITY,
            cuts: 0,
            run_top: 0.0,
            stats: LayoutStats::default(),
            in_intrinsic: false,
            in_table: false,
            holds,
            scratch: Scratch::default(),
            widths_only: false,
            forced_height: None,
            floats: Vec::new(),
        }
    }

    /// `text`'s width in `font`: as measured before, or measured (and counted).
    fn width(&mut self, text: &str, font: &Font) -> f32 {
        let key = font_key(font);
        if let Some(&w) = self.measured.get(&key).and_then(|m| m.get(text)) {
            return w;
        }
        let w = self.measure(text, font);
        self.measured.entry(key).or_default().insert(text.to_owned(), w);
        w
    }

    /// A space's width in `font`.
    fn space(&mut self, font: &Font) -> f32 {
        let key = font_key(font);
        if let Some(&(_, w)) = self.spaces.iter().find(|(k, _)| *k == key) {
            return w;
        }
        let w = self.measure(" ", font);
        self.spaces.push((key, w));
        w
    }

    /// `text`'s width in `font`, asked of the [`Measure`] and counted.
    fn measure(&mut self, text: &str, font: &Font) -> f32 {
        self.stats.words += 1;
        self.m.width(text, font)
    }

    /// Gives what this engine kept back to `kept`, for the next layout.
    fn keep(&mut self, kept: &mut Intrinsics) {
        kept.widths = std::mem::take(&mut self.intrinsic);
        kept.tables = std::mem::take(&mut self.tables);
        kept.cells = std::mem::take(&mut self.cells);
        kept.asides = std::mem::take(&mut self.asides);
        kept.runs = std::mem::take(&mut self.runs);
        kept.measured = std::mem::take(&mut self.measured);
        kept.spaces = std::mem::take(&mut self.spaces);
        kept.breaks = std::mem::take(&mut self.breaks);
        kept.parents = std::mem::take(&mut self.parents);
        kept.rtl_nodes = std::mem::take(&mut self.rtl_nodes);
        kept.bidi_levels = std::mem::take(&mut self.bidi_levels);
        kept.styles = std::mem::take(&mut self.styles);
        kept.holds = std::mem::take(&mut self.holds);
    }

    /// Spends one unit of fuel, if there's any left: says whether there was.
    fn spend(&mut self) -> bool {
        if self.fuel == 0 {
            self.out_of_fuel = true;
            return false;
        }
        self.fuel -= 1;
        true
    }

    /// Goes one level deeper, unless that's past [`MAX_DEPTH`]: then counts
    /// a cut-off and says no. Each yes is paired with a [`Self::ascend`].
    fn descend(&mut self) -> bool {
        if self.depth >= MAX_DEPTH {
            self.cut_offs += 1;
            return false;
        }
        self.depth += 1;
        self.deepest = self.deepest.max(self.depth);
        true
    }

    /// Runs `f`, which lays a box out from the sink's end, and returns what
    /// it laid out as a [`Fragment`] (its part of the sink copied) if it can
    /// be copied in place of laying it out again: it didn't run out of fuel
    /// or cut recursion off, and, if `no_anchors`, put no anchors down (an
    /// inline's anchor is left out where the sink has one of its name already,
    /// so what's put down depends on what was laid out before).
    fn fragment(
        &mut self,
        w: f32,
        opacity: f32,
        no_anchors: bool,
        f: impl FnOnce(&mut Self) -> Laid,
    ) -> (Laid, Option<Fragment>) {
        let from = self.sink.mark();
        let (fuel, cut_offs, cuts, depth) = (self.fuel, self.cut_offs, self.cuts, self.depth);
        let outer = std::mem::replace(&mut self.deepest, depth);
        let laid = f(self);
        let fragment = (!self.out_of_fuel
            && self.cut_offs == cut_offs
            && self.cuts == cuts
            && !(no_anchors && self.sink.anchors.len() > from.anchors))
            .then(|| Fragment {
                w: w.to_bits(),
                opacity: opacity.to_bits(),
                laid,
                sink: Sink {
                    paints: self.sink.paints[from.paints..].to_vec(),
                    links: self.sink.links[from.links..].to_vec(),
                    anchors: self.sink.anchors[from.anchors..].to_vec(),
                    boxes: self.sink.boxes[from.boxes..].to_vec(),
                },
                fuel: fuel - self.fuel,
                depth: self.deepest - depth,
            });
        self.deepest = self.deepest.max(outer);
        (laid, fragment)
    }

    /// Whether `f`, laid out before at `w` and `opacity`, can be copied
    /// here: laying it out again would have had the fuel and depth it took.
    /// Spends the fuel (if `spend`), as laying it out would.
    fn reusable(&mut self, f: &Fragment, w: f32, opacity: f32, spend: bool) -> bool {
        let ok = f.w == w.to_bits()
            && f.opacity == opacity.to_bits()
            && (!spend || self.fuel >= f.fuel)
            && self.depth + f.depth <= MAX_DEPTH;
        if ok && spend {
            self.fuel -= f.fuel;
            self.deepest = self.deepest.max(self.depth + f.depth);
        }
        ok
    }

    fn ascend(&mut self) {
        self.depth -= 1;
    }

    fn style(&self, id: NodeId) -> &'a Style {
        &self.doc.styles[self.styles[id as usize] as usize]
    }

    fn node(&self, id: NodeId) -> &'a crate::tree::Node {
        &self.doc.nodes[id as usize]
    }

    /// What choosing node `id` does, if anything: the link it is, or for a
    /// `<details>`'s summary, [`TOGGLE`]; for a first-party page's button
    /// with a command, [`COMMAND`].
    fn link_of(&self, id: NodeId) -> Option<u32> {
        let n = self.node(id);
        n.link.or_else(|| {
            if n.role != Role::Button {
                None
            } else if self.doc.command(id).is_some() {
                self.doc.first_party(id).then_some(COMMAND)
            } else {
                self.is_summary(id).then_some(TOGGLE)
            }
        })
    }

    /// Whether `id` is the summary of the `<details>` it's in: its first
    /// child that's one, as it's the one a closed `<details>` shows.
    #[cold]
    fn is_summary(&self, id: NodeId) -> bool {
        let Some(&parent) = self.parents.get(id as usize).filter(|_| id != 0) else { return false };
        let p = self.node(parent);
        matches!(p.kind, Kind::Details { .. })
            && p.children.iter().copied().find(|&c| self.node(c).role == Role::Button) == Some(id)
    }

    fn display(&self, id: NodeId) -> Display {
        match self.node(id).kind {
            Kind::Text(_) | Kind::Break => Display::Inline,
            _ => self.style(id).display,
        }
    }

    fn is_block(&self, id: NodeId) -> bool {
        !matches!(self.display(id), Display::Inline | Display::InlineBlock | Display::None)
            || self.is_float(id)
    }

    /// A float: laid out as a block (CSS 2.1 9.7), beside what follows.
    fn is_float(&self, id: NodeId) -> bool {
        !matches!(self.node(id).kind, Kind::Text(_) | Kind::Break)
            && self.style(id).float != Side::None
            && !matches!(
                self.display(id),
                Display::None | Display::TableRowGroup | Display::TableRow | Display::TableCell
            )
    }

    /// The children a node shows: a closed `<details>` shows only its summary.
    fn shown_children(&self, id: NodeId) -> Vec<NodeId> {
        // Made the size of all the children at once: collected from a filter,
        // the list would start small and grow, allocating again each time.
        let mut kids = Vec::with_capacity(self.node(id).children.len());
        kids.extend(self.shown(id));
        kids
    }

    /// [`Self::shown_children`], without making a list.
    fn shown(&self, id: NodeId) -> impl DoubleEndedIterator<Item = NodeId> + '_ {
        let n = self.node(id);
        let shows = move |c: &NodeId| self.display(*c) != Display::None;
        // A closed <details> shows its first summary only.
        let only = match n.kind {
            Kind::Details { open: false } => {
                Some(n.children.iter().copied().filter(shows).find(|&c| self.node(c).role == Role::Button))
            }
            _ => None,
        };
        n.children.iter().copied().filter(move |c| match only {
            Some(summary) => Some(*c) == summary,
            None => shows(c),
        })
    }

    /// Does this inline hold a block somewhere inside? Asked from the top
    /// (`depth` 0), the answer is kept for the band in [`Intrinsics`].
    fn holds_block(&self, id: NodeId, depth: usize) -> bool {
        if depth == 0
            && let Some(known) = self.holds.get(id as usize).map(Cell::get).filter(|&k| k != 0)
        {
            return known == 2;
        }
        let holds = depth <= 8
            && !matches!(self.display(id), Display::InlineBlock)
            && self.shown(id).any(|c| self.is_block(c) || self.holds_block(c, depth + 1));
        if depth == 0
            && let Some(known) = self.holds.get(id as usize)
        {
            known.set(1 + holds as u8);
        }
        holds
    }

    /// The node a block container's flow ([`Self::flow`] of what it shows)
    /// starts with (or, `last`, ends with), and whether it's a block: found
    /// without making the flow.
    fn flow_end(&self, id: NodeId, last: bool) -> Option<(NodeId, bool)> {
        let (mut id, mut depth) = (id, 0);
        loop {
            let c = if last { self.shown(id).next_back() } else { self.shown(id).next() }?;
            if self.is_block(c) {
                return Some((c, true));
            }
            // An inline holding blocks is opened up, as flow_at does.
            if depth < MAX_DEPTH && self.holds_block(c, 0) {
                (id, depth) = (c, depth + 1);
                continue;
            }
            return Some((c, false));
        }
    }

    /// A block container's children in flow order, inlines that hold blocks
    /// opened up so their blocks lay out as blocks.
    fn flow(&self, children: &[NodeId], link: Option<(NodeId, u32)>, out: &mut Vec<Flow>) {
        self.flow_at(children.iter().copied(), link, out, 0);
    }

    fn flow_at(
        &self,
        children: impl Iterator<Item = NodeId>,
        link: Option<(NodeId, u32)>,
        out: &mut Vec<Flow>,
        depth: u32,
    ) {
        for c in children {
            let link = self.link_of(c).map(|l| (c, l)).or(link);
            if self.is_block(c) {
                out.push(Flow::Block(c, link));
            } else if depth < MAX_DEPTH && self.holds_block(c, 0) {
                self.flow_at(self.shown(c), link, out, depth + 1);
            } else {
                out.push(Flow::Inline(c, link));
            }
        }
    }

    /// The top margin a block shows outside itself: its own, collapsed with
    /// its first child's when nothing (border, padding) is between them.
    fn collapsed_top(&self, id: NodeId, cw: f32) -> f32 {
        self.collapsed_top_at(id, cw, 0)
    }

    fn collapsed_top_at(&self, id: NodeId, cw: f32, depth: u32) -> f32 {
        let s = self.style(id);
        let own = px(s.margin[0], cw);
        if self.is_bfc(id)
            || s.border[0].used_width() > 0.0
            || px(s.padding[0], cw) > 0.0
            || depth >= MAX_DEPTH
        {
            return own;
        }
        match self.flow_end(id, false) {
            Some((c, true)) if !self.is_table_part(c) => {
                collapse(own, self.collapsed_top_at(c, cw, depth + 1))
            }
            _ => own,
        }
    }

    fn collapsed_bottom(&self, id: NodeId, cw: f32) -> f32 {
        self.collapsed_bottom_at(id, cw, 0)
    }

    fn collapsed_bottom_at(&self, id: NodeId, cw: f32, depth: u32) -> f32 {
        let s = self.style(id);
        let own = px(s.margin[2], cw);
        if self.is_bfc(id)
            || s.border[2].used_width() > 0.0
            || px(s.padding[2], cw) > 0.0
            || s.height != Length::Auto
            || height_limits(s).0 > 0.0
            || depth >= MAX_DEPTH
        {
            return own;
        }
        match self.flow_end(id, true) {
            Some((c, true)) if !self.is_table_part(c) => {
                collapse(own, self.collapsed_bottom_at(c, cw, depth + 1))
            }
            _ => own,
        }
    }

    /// Boxes whose margins never collapse with their children's. The root
    /// (the body) isn't one: its margin collapses with its first and last
    /// children's, as in a browser, where the `html` element around it is
    /// the formatting context.
    fn is_bfc(&self, id: NodeId) -> bool {
        self.style(id).overflow_hidden
            || self.is_float(id)
            || matches!(
                self.display(id),
                Display::Table
                    | Display::TableCell
                    | Display::InlineBlock
                    | Display::TableCaption
                    | Display::Flex
            )
            || matches!(self.node(id).kind, Kind::Image(_) | Kind::Placeholder(_))
    }

    fn is_table_part(&self, id: NodeId) -> bool {
        matches!(self.display(id), Display::TableRowGroup | Display::TableRow | Display::TableCell)
    }

    /// The width a block's border box takes in a containing block `cw` wide,
    /// and its left margin.
    fn block_width(&mut self, id: NodeId, cw: f32, parent_align: TextAlign) -> (f32, f32) {
        let s = self.style(id);
        let pb = self.h_padding_border(s, cw);
        let (ml, mr) = (s.margin[3], s.margin[1]);
        let is_table = self.display(id) == Display::Table;
        let mut w = match (&self.node(id).kind, s.width) {
            // A block-level picture is as wide as it is, not as its container
            // (CSS 2.1 10.3.4): its own width, or its width attribute's.
            (Kind::Image(img), _) => self.image_box(id, img, cw).0 + pb,
            (_, Length::Auto) if is_table => self.table_auto_width(id, cw - px(ml, cw) - px(mr, cw)),
            (_, Length::Auto) => cw - px(ml, cw) - px(mr, cw),
            (_, l) => px(l, cw) + pb,
        };
        if let Length::Px(_) | Length::Percent(_) = s.max_width {
            w = w.min(px(s.max_width, cw) + pb);
        }
        if let Length::Px(_) | Length::Percent(_) = s.min_width {
            w = w.max(px(s.min_width, cw) + pb);
        }
        if is_table {
            // A table is never narrower than its content can go.
            w = w.max(self.intrinsic_of(id).0 + pb);
        }
        w = w.max(pb);
        // Auto margins share only room there is: a box wider than its parent
        // starts at its left edge and overflows to the right, as in CSS.
        let free = (cw - w).max(0.0);
        // Tables and, now they're as wide as they are, block pictures.
        let legacy = is_table || matches!(self.node(id).kind, Kind::Image(_));
        let left = match (ml, mr) {
            (Length::Auto, Length::Auto) => free / 2.0,
            (Length::Auto, _) => free - px(mr, cw),
            _ if legacy
                && parent_align == TextAlign::Center
                && ml == Length::Px(0.0)
                && mr == Length::Px(0.0) =>
            {
                // `<td align="center">` and `<center>` centre the tables and
                // pictures inside.
                free / 2.0
            }
            _ if legacy
                && parent_align == TextAlign::Right
                && ml == Length::Px(0.0)
                && mr == Length::Px(0.0) =>
            {
                free
            }
            _ => px(ml, cw),
        };
        (w, left)
    }

    fn h_padding_border(&self, s: &Style, cw: f32) -> f32 {
        px(s.padding[1], cw) + px(s.padding[3], cw) + s.border[1].used_width() + s.border[3].used_width()
    }

    /// Lays out block-level `id` with its border box at (`x`, `y`), `w` wide.
    fn block_box(&mut self, id: NodeId, x: f32, y: f32, w: f32, opacity: f32) -> Laid {
        self.stats.boxes += 1;
        let forced = self.forced_height.take();
        let s = self.style(id);
        let opacity = opacity * s.opacity;
        if self.display(id) == Display::Table {
            return self.table(id, x, y, w, opacity);
        }
        if let Kind::Image(img) = &self.node(id).kind {
            return self.block_image(id, img, x, y, w, opacity);
        }
        let paint_start = self.sink.paints.len();
        let (pt, pr, pb, pl) =
            (px(s.padding[0], w), px(s.padding[1], w), px(s.padding[2], w), px(s.padding[3], w));
        let b = s.border.map(|b| b.used_width());
        let cx = x + b[3] + pl;
        let cy = y + b[0] + pt;
        let cwid = (w - b[1] - b[3] - pl - pr).max(0.0);
        if let Some(a) = &self.node(id).anchor {
            self.sink.anchors.push((a.clone(), y));
        }
        let clip = s.overflow_hidden;
        // The box's own paints (and its clip) go under its content; they're
        // held here and filled in once the height is known, so the content
        // needn't move to make room.
        let under_n = self.reserve_box_paints(Some(id), s);
        if clip {
            self.sink.paints.push(Paint::EndClip);
        }
        // `min-height` and `max-height` hold a given height, or, with
        // `overflow: hidden`, the content's: `max-height: 0` hides an
        // email's preheader. Content that isn't clipped is never cut short,
        // as with `height` (where Chrome lets it overflow the box).
        let cell = self.display(id) == Display::TableCell;
        let (lo, hi) = if cell { (0.0, f32::INFINITY) } else { height_limits(s) };
        let cap = match s.height {
            Length::Px(_) | Length::Percent(_) => px(s.height, w).min(hi).max(lo),
            _ => hi.max(lo),
        };
        // Clipped to nothing (a preheader), with no padding below for it to
        // show in: what's inside can't be seen, so isn't laid out.
        let shut = clip && cap <= 0.0 && pb <= 0.0 && forced.is_none() && !cell;
        let kids = if shut { Vec::new() } else { self.shown_children(id) };
        let link = self.link_of(id).map(|l| (id, l));
        let flow = if self.display(id) == Display::Flex {
            let given = match s.height {
                Length::Px(h) => Some(h),
                _ => forced.map(|f| (f - pt - pb - b[0] - b[2]).max(0.0)),
            };
            let outer = std::mem::take(&mut self.floats);
            let laid = self.flex(id, &kids, link, cx, cy, cwid, given, opacity);
            self.floats = outer;
            laid
        } else {
            self.content(id, &kids, link, cx, cy, cwid, opacity)
        };
        // Children's negative margins can add up to less than nothing, but a
        // box's content is never less than empty.
        let edges = pt + pb + b[0] + b[2];
        let mut height = flow.height.max(0.0) + edges;
        if let Some(f) = forced {
            height = height.max(f);
        }
        if let Length::Px(_) | Length::Percent(_) = s.height {
            let want = px(s.height, w).min(hi).max(lo) + edges;
            height = if clip { want } else { height.max(want) };
        } else {
            if clip {
                height = height.min(hi + edges);
            }
            height = height.max(lo + edges);
        }
        let rect = Rect { x, y, w, h: height };
        self.sink.boxes.push((id, rect, true));
        self.fill_box_paints(paint_start, under_n, Some(id), s, rect, opacity);
        if clip {
            self.sink.paints[paint_start + under_n] = Paint::Clip {
                rect: Rect { x: cx - pl, y: cy - pt, w: cwid + pl + pr, h: height - b[0] - b[2] },
            };
            self.sink.paints.push(Paint::EndClip);
        }
        if self.display(id) == Display::ListItem {
            self.marker(id, x, x + w, y, flow.first_baseline, opacity);
        }
        Laid { height, first_baseline: flow.first_baseline, last_baseline: flow.last_baseline }
    }

    /// A `display: block` picture, its border box at (`x`, `y`), `w` wide: as
    /// high as its picture is for that width (CSS 2.1 10.6.2), unless its
    /// height is given, and painted as an inline one is. Laid out as an empty
    /// block, it was nothing high and never drawn.
    fn block_image(&mut self, id: NodeId, img: &Image, x: f32, y: f32, w: f32, opacity: f32) -> Laid {
        let s = self.style(id);
        let b = s.border.map(|b| b.used_width());
        let (pt, pb) = (px(s.padding[0], w), px(s.padding[2], w));
        let inner = (w - self.h_padding_border(s, w)).max(0.0);
        // The width it asked for: where max-width made it narrower, a height
        // it gives shrinks with it, as an inline picture's does.
        let asked = match s.width {
            Length::Px(w) => Some(w),
            Length::Auto => img.width.map(|w| w as f32),
            _ => None,
        };
        let shrunk = |h: f32| match asked {
            Some(a) if a > inner && a > 0.0 => h * inner / a,
            _ => h,
        };
        let h = match (s.height, img.height, self.image_ratio(id, img)) {
            (Length::Px(h), ..) => shrunk(h),
            (Length::Auto, Some(h), _) if asked.is_some() || s.width != Length::Auto => shrunk(h as f32),
            (_, _, Some(ratio)) => inner * ratio,
            // No picture yet and no height: a line for its alt text, as a
            // browser shows a picture it couldn't load.
            _ if img.alt.is_empty() => 0.0,
            _ => line_height(s),
        };
        let (lo, hi) = height_limits(s);
        let height = h.min(hi).max(lo).clamp(0.0, crate::style::MAX_LENGTH) + pt + pb + b[0] + b[2];
        let rect = Rect { x, y, w, h: height };
        // Painted straight into the sink: a list of its own for each picture
        // cost an allocation per picture per layout.
        let mut paints = std::mem::take(&mut self.sink.paints);
        self.atomic(id, rect, opacity, &mut paints);
        self.sink.paints = paints;
        Laid { height, first_baseline: None, last_baseline: None }
    }

    /// A box's background and border.
    /// Holds places for a box's paints, whose rect isn't known yet: as many
    /// as [`Self::box_paints`] makes for this style, whatever the rect.
    fn reserve_box_paints(&mut self, id: Option<NodeId>, s: &Style) -> usize {
        let n = self.box_paint_count(id, s);
        self.sink.paints.extend(std::iter::repeat_n(Paint::EndClip, n));
        n
    }

    /// Fills the places [`Self::reserve_box_paints`] held, from `at`.
    fn fill_box_paints(
        &mut self,
        at: usize,
        n: usize,
        id: Option<NodeId>,
        s: &Style,
        rect: Rect,
        opacity: f32,
    ) {
        debug_assert_eq!(self.box_paint_count(id, s), n);
        // Out of the sink while they're made: making them reads the
        // engine, and they go straight into their places.
        let mut paints = std::mem::take(&mut self.sink.paints);
        let mut i = at;
        self.box_paints(id, s, rect, opacity, |p| {
            paints[i] = p;
            i += 1;
        });
        debug_assert_eq!(i, at + n);
        self.sink.paints = paints;
    }

    /// How many paints [`Self::box_paints`] makes for a box, without making
    /// them: what [`Self::reserve_box_paints`] holds room for.
    fn box_paint_count(&self, id: Option<NodeId>, s: &Style) -> usize {
        if !s.visible {
            return 0;
        }
        usize::from(!s.background.is_transparent())
            + usize::from(s.background_image && id.and_then(|id| self.background_of(id)).is_some())
            + usize::from(s.border.iter().any(|b| b.used_width() > 0.0))
    }

    /// A box's fill, background picture and border, in that order, each
    /// handed to `put` as it's made: this runs for every box, every layout,
    /// so there's nothing in between to allocate or copy.
    fn box_paints(
        &self,
        id: Option<NodeId>,
        s: &Style,
        rect: Rect,
        opacity: f32,
        mut put: impl FnMut(Paint),
    ) {
        if !s.visible {
            return;
        }
        if !s.background.is_transparent() {
            put(Paint::Fill { rect, color: faded(s.background, opacity), radius: s.border_radius });
        }
        if s.background_image
            && let Some(b) = id.and_then(|id| self.background_of(id))
        {
            put(self.background_paint(b, s, rect, opacity));
        }
        if s.border.iter().any(|b| b.used_width() > 0.0) {
            put(Paint::Border {
                rect,
                widths: s.border.map(|b| b.used_width()),
                colors: s.border.map(|b| faded(b.color.unwrap_or(s.color), opacity)),
                styles: s.border.map(|b| b.style),
                radius: s.border_radius,
            });
        }
    }

    /// The picture node holding `id`'s `background-image`: its first child,
    /// if that's one.
    fn background_of(&self, id: NodeId) -> Option<NodeId> {
        let first = *self.node(id).children.first()?;
        matches!(&self.node(first).kind, Kind::Image(img) if img.background).then_some(first)
    }

    /// Box `s`'s background picture `b` for its border box `rect`: placed
    /// in the padding box by `background-size` and `-position`, repeated
    /// as `background-repeat` says, cut to the border box. Nowhere until
    /// the picture's size is known (before it's fetched, or never).
    fn background_paint(&self, b: NodeId, s: &Style, rect: Rect, opacity: f32) -> Paint {
        let bw = s.border.map(|b| b.used_width());
        let pad = Rect {
            x: rect.x + bw[3],
            y: rect.y + bw[0],
            w: (rect.w - bw[1] - bw[3]).max(0.0),
            h: (rect.h - bw[0] - bw[2]).max(0.0),
        };
        let natural =
            (self.image_size)(b).filter(|&(w, h)| w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite());
        let (tw, th) = match (natural, s.background_size) {
            (None, _) => (0.0, 0.0),
            (Some(n), BackgroundSize::Auto) => n,
            (Some((w, h)), BackgroundSize::Cover) => {
                let k = (pad.w / w).max(pad.h / h);
                (w * k, h * k)
            }
            (Some((w, h)), BackgroundSize::Contain) => {
                let k = (pad.w / w).min(pad.h / h);
                (w * k, h * k)
            }
            (Some((w, h)), BackgroundSize::Size(sw, sh)) => match (sw, sh) {
                (Length::Auto, Length::Auto) => (w, h),
                (Length::Auto, sh) => {
                    let th = px(sh, pad.h);
                    (w * th / h, th)
                }
                (sw, Length::Auto) => {
                    let tw = px(sw, pad.w);
                    (tw, h * tw / w)
                }
                (sw, sh) => (px(sw, pad.w), px(sh, pad.h)),
            },
        };
        let (tw, th) = (tw.clamp(0.0, MAX_LENGTH), th.clamp(0.0, MAX_LENGTH));
        let at = |l: Length, room: f32| match l {
            Length::Px(p) => p,
            Length::Percent(p) => room * p / 100.0,
            Length::Auto => 0.0,
        };
        let placed = Rect {
            x: pad.x + at(s.background_position[0], pad.w - tw),
            y: pad.y + at(s.background_position[1], pad.h - th),
            w: tw,
            h: th,
        };
        Paint::Background { clip: rect, rect: placed, repeat: s.background_repeat, node: b, opacity }
    }

    /// A list item's marker, outside its box (`left` to `right`): to the
    /// left, or to the right in right-to-left text.
    #[allow(clippy::too_many_arguments)]
    fn marker(&mut self, id: NodeId, left: f32, right: f32, y: f32, baseline: Option<f32>, opacity: f32) {
        let s = self.style(id);
        if !s.visible {
            return;
        }
        let index = self
            .node(self.parents[id as usize])
            .children
            .iter()
            .take_while(|&&c| c != id)
            .filter(|&&c| self.display(c) == Display::ListItem)
            .count()
            + 1;
        let text = match s.list_style {
            ListStyle::None => return,
            ListStyle::Disc => "•".to_string(),
            ListStyle::Circle => "◦".to_string(),
            ListStyle::Square => "▪".to_string(),
            ListStyle::Decimal => format!("{index}."),
            ListStyle::LowerAlpha => format!("{}.", alpha(index)),
            ListStyle::UpperAlpha => format!("{}.", alpha(index).to_uppercase()),
            ListStyle::LowerRoman => format!("{}.", roman(index)),
            ListStyle::UpperRoman => format!("{}.", roman(index).to_uppercase()),
        };
        let font = Font::of(s);
        let w = self.width(&text, &font);
        let baseline = baseline.unwrap_or_else(|| y + self.m.ascent(&font));
        let gap = font.size * 0.5;
        self.sink.paints.push(Paint::Text {
            x: if s.rtl { right + gap } else { left - w - gap },
            y: baseline,
            w,
            text,
            font,
            color: faded(s.color, opacity),
            letter_spacing: 0.0,
            node: id,
        });
    }

    /// Lays out a block container's children from (`x`, `y`), `w` wide:
    /// blocks stacked with their margins collapsed, inline runs as lines,
    /// orphan table parts as an anonymous table. Nothing, past [`MAX_DEPTH`].
    #[allow(clippy::too_many_arguments)]
    fn content(
        &mut self,
        container: NodeId,
        kids: &[NodeId],
        link: Option<(NodeId, u32)>,
        x: f32,
        y: f32,
        w: f32,
        opacity: f32,
    ) -> Laid {
        if !self.spend() || !self.descend() {
            return Laid::default();
        }
        let laid = self.content_within(container, kids, link, x, y, w, opacity);
        self.ascend();
        laid
    }

    #[allow(clippy::too_many_arguments)]
    fn content_within(
        &mut self,
        container: NodeId,
        kids: &[NodeId],
        link: Option<(NodeId, u32)>,
        x: f32,
        y: f32,
        w: f32,
        opacity: f32,
    ) -> Laid {
        let mut flow = Vec::new();
        self.flow(kids, link, &mut flow);
        // A formatting context of its own (and the page's) keeps the floats
        // inside it to itself, and is as high as they are.
        let outer_floats =
            (container == 0 || self.is_bfc(container)).then(|| std::mem::take(&mut self.floats));
        let s = self.style(container);
        let through_top =
            !self.is_bfc(container) && s.border[0].used_width() == 0.0 && px(s.padding[0], w) == 0.0;
        let through_bottom = !self.is_bfc(container)
            && s.border[2].used_width() == 0.0
            && px(s.padding[2], w) == 0.0
            && s.height == Length::Auto;
        let align = s.text_align;
        let mut cursor = y;
        // The block whose bottom margin waits to collapse with what comes
        // next: worked out only once something does, or the container ends
        // without letting it through.
        let mut pending: Option<NodeId> = None;
        let mut first = true;
        let mut out = Laid::default();
        let mut i = 0;
        // Out of fuel, the page ends where layout got to.
        while i < flow.len() && !self.out_of_fuel {
            if cursor > self.until {
                self.cuts += 1;
                break;
            }
            match flow[i] {
                Flow::Block(c, _) if self.is_table_part(c) => {
                    // Consecutive orphan rows and cells make one anonymous table.
                    let start = i;
                    while i < flow.len() && matches!(flow[i], Flow::Block(c, _) if self.is_table_part(c)) {
                        i += 1;
                    }
                    let parts: Vec<NodeId> = flow[start..i]
                        .iter()
                        .map(|f| match f {
                            Flow::Block(c, _) | Flow::Inline(c, _) => *c,
                        })
                        .collect();
                    cursor += pending.take().map_or(0.0, |p| self.collapsed_bottom(p, w));
                    let laid = self.table_from(container, &parts, x, cursor, w, opacity);
                    out.first_baseline = out.first_baseline.or(laid.first_baseline);
                    cursor += laid.height;
                    first = false;
                    continue;
                }
                Flow::Block(c, blink) if self.is_float(c) && self.floats.len() < MAX_FLOATS => {
                    // Floats above this are done with: nothing below is beside them.
                    self.floats.retain(|f| f.bottom > cursor);
                    let at = cursor + pending.map_or(0.0, |p| self.collapsed_bottom(p, w));
                    self.place_float(c, blink, x, at, w, opacity);
                    i += 1;
                }
                Flow::Block(c, blink) => {
                    // A first child's top margin shows outside, where the
                    // container lets it through: then it isn't needed here.
                    let m = if first && through_top {
                        0.0
                    } else {
                        let before = pending.take().map_or(0.0, |p| self.collapsed_bottom(p, w));
                        collapse(before, self.collapsed_top(c, w))
                    };
                    let mut at = cursor + m;
                    let clear = self.style(c).clear;
                    if clear != Side::None {
                        at = at.max(self.cleared(clear));
                    }
                    // Boxes that can't go under a float (tables, pictures,
                    // `overflow: hidden`) go beside it, or below.
                    let (mut bx, mut room) = (x, w);
                    if !self.floats.is_empty() && self.is_bfc(c) {
                        (at, bx, room) = self.beside_floats(c, at, x, w);
                    }
                    let (bw, left) = self.block_width(c, room, align);
                    let x = bx;
                    let before = self.sink.links.len();
                    let laid = self.block_box(c, x + left, at, bw, opacity);
                    let own = self.link_of(c);
                    if let Some((ln, l)) = blink
                        && own.is_none()
                    {
                        // A block inside a link: all of it is the link.
                        self.sink.links.truncate(before);
                        self.sink.links.push((ln, l, Rect { x: x + left, y: at, w: bw, h: laid.height }));
                    } else if own == Some(TOGGLE) {
                        // A summary: its whole row opens and closes its
                        // details, as in a browser, not only its words. Links
                        // inside it stay links.
                        let mut k = 0;
                        self.sink.links.retain(|l| {
                            k += 1;
                            k <= before || l.0 != c
                        });
                        self.sink.links.push((c, TOGGLE, Rect { x: x + left, y: at, w: bw, h: laid.height }));
                    }
                    out.first_baseline = out.first_baseline.or(laid.first_baseline);
                    out.last_baseline = laid.last_baseline.or(out.last_baseline);
                    cursor = at + laid.height;
                    pending = Some(c);
                    first = false;
                    i += 1;
                }
                Flow::Inline(..) => {
                    let start = i;
                    while i < flow.len() && matches!(flow[i], Flow::Inline(..)) {
                        i += 1;
                    }
                    cursor += pending.take().map_or(0.0, |p| self.collapsed_bottom(p, w));
                    let laid = self.inline_run(container, &flow[start..i], x, cursor, w, first, opacity);
                    if laid.height > 0.0 {
                        out.first_baseline = out.first_baseline.or(laid.first_baseline);
                        out.last_baseline = laid.last_baseline.or(out.last_baseline);
                        first = false;
                    }
                    cursor += laid.height;
                }
            }
        }
        if !through_bottom && let Some(p) = pending {
            cursor += self.collapsed_bottom(p, w);
        }
        if let Some(outer) = outer_floats {
            cursor = self.floats.iter().map(|f| f.bottom).fold(cursor, f32::max);
            self.floats = outer;
        }
        out.height = cursor - y;
        out
    }

    /// Lays float `c` out at `y` or below, as far left (or right) in the
    /// line `x`..`x + w` as the floats already there let it go.
    #[allow(clippy::too_many_arguments)]
    fn place_float(&mut self, c: NodeId, link: Option<(NodeId, u32)>, x: f32, y: f32, w: f32, opacity: f32) {
        let s = self.style(c);
        let left = s.float == Side::Left;
        let m = |l: Length| if l == Length::Auto { 0.0 } else { px(l, w) };
        let (mt, mr, mb, ml) = (m(s.margin[0]), m(s.margin[1]), m(s.margin[2]), m(s.margin[3]));
        // As wide as its content, within the line (shrink-to-fit, 10.3.5),
        // unless it has a width.
        let shrinks = s.width == Length::Auto
            && self.display(c) != Display::Table
            && !matches!(self.node(c).kind, Kind::Image(_));
        let bw = if shrinks {
            let (lo, hi) = self.contribution(c);
            (hi.min(w).max(lo) - ml.max(0.0) - mr.max(0.0)).max(0.0)
        } else {
            self.block_width(c, w, TextAlign::Start).0
        };
        let outer = (bw + ml + mr).max(0.0);
        let mut top = y;
        if s.clear != Side::None {
            top = top.max(self.cleared(s.clear));
        }
        // Never above an earlier float (CSS 2.1 9.5.1, rule 5).
        if let Some(f) = self.floats.last() {
            top = top.max(f.top);
        }
        let fx = loop {
            let (l, r) = self.room(x, w, top, top);
            let at = if left { l } else { (r - outer).max(x) };
            if r - l + 0.01 >= outer {
                break at;
            }
            match self.next_bottom(top) {
                Some(b) => top = b,
                None => break at,
            }
        };
        let before = self.sink.links.len();
        let laid = self.block_box(c, fx + ml, top + mt, bw, opacity);
        if let Some((ln, l)) = link
            && self.link_of(c).is_none()
        {
            // A picture inside a link: all of it is the link.
            self.sink.links.truncate(before);
            self.sink.links.push((ln, l, Rect { x: fx + ml, y: top + mt, w: bw, h: laid.height }));
        }
        let bottom = top + (mt + laid.height + mb).max(0.0);
        self.floats.push(Float { left, x0: fx, x1: fx + outer, top, bottom });
    }

    /// Where block `c`, at `at` in the line `x`..`x + w`, goes beside the
    /// floats there: its top (lower, if it doesn't fit beside them), and
    /// the left and width of the room it has.
    fn beside_floats(&mut self, c: NodeId, at: f32, x: f32, w: f32) -> (f32, f32, f32) {
        let s = self.style(c);
        let need = match (&self.node(c).kind, self.display(c)) {
            (Kind::Image(_), _) => self.block_width(c, w, TextAlign::Start).0,
            (_, Display::Table) => {
                let pb = self.h_padding_border(s, w);
                let min = self.intrinsic_of(c).0 + pb;
                if let Length::Px(p) = s.width { min.max(p + pb) } else { min }
            }
            _ => 0.0,
        };
        let mut at = at;
        loop {
            let (l, r) = self.room(x, w, at, at);
            if r - l + 0.01 >= need {
                return (at, l, r - l);
            }
            match self.next_bottom(at) {
                Some(b) => at = b,
                None => return (at, l, r - l),
            }
        }
    }

    /// The room floats leave in the line `x`..`x + w` from `top` to
    /// `bottom`: its left and right.
    fn room(&self, x: f32, w: f32, top: f32, bottom: f32) -> (f32, f32) {
        let (mut l, mut r) = (x, x + w);
        for f in &self.floats {
            if f.top < bottom.max(top + 0.01) && f.bottom > top + 0.01 {
                if f.left {
                    l = l.max(f.x1);
                } else {
                    r = r.min(f.x0);
                }
            }
        }
        (l, r.max(l))
    }

    /// The nearest bottom of a float below `y`.
    fn next_bottom(&self, y: f32) -> Option<f32> {
        self.floats.iter().map(|f| f.bottom).filter(|&b| b > y + 0.01).min_by(f32::total_cmp)
    }

    /// The bottom of the floats on `side`, which `clear: side` goes below.
    fn cleared(&self, side: Side) -> f32 {
        self.floats
            .iter()
            .filter(|f| side == Side::Both || f.left == (side == Side::Left))
            .map(|f| f.bottom)
            .fold(f32::NEG_INFINITY, f32::max)
    }

    /// Each line's room (left, from `x`, and width) beside the floats, for
    /// a run at `y` made of `pieces`: moved down (`y`) past floats its
    /// widest word doesn't fit beside. Lines past the floats are `w` wide.
    fn bands(&self, pieces: &[Piece], container: NodeId, x: f32, w: f32, y: &mut f32) -> Vec<(f32, f32)> {
        let lh = line_height(self.style(container)).max(1.0);
        let need = pieces
            .iter()
            .map(|p| match p {
                Piece::Word { width, .. } | Piece::Atomic { width, .. } => *width,
                _ => 0.0,
            })
            .fold(0.0, f32::max)
            .min(w);
        loop {
            let (l, r) = self.room(x, w, *y, *y + lh);
            if r - l + 0.01 >= need {
                break;
            }
            match self.next_bottom(*y) {
                Some(b) => *y = b,
                None => break,
            }
        }
        let end = self.floats.iter().map(|f| f.bottom).fold(*y, f32::max);
        // No more lines than pieces.
        let most = pieces.len() + 1;
        let mut out = Vec::new();
        let mut t = *y;
        while t < end && out.len() < most {
            let (l, r) = self.room(x, w, t, t + lh);
            out.push((l - x, r - l));
            t += lh;
        }
        out
    }

    /// Breaks a run of inline content into lines and places them.
    #[allow(clippy::too_many_arguments)]
    fn inline_run(
        &mut self,
        container: NodeId,
        items: &[Flow],
        x: f32,
        y: f32,
        w: f32,
        first_in_block: bool,
        opacity: f32,
    ) -> Laid {
        // The lists are lent back and forth so a page's paragraphs share them;
        // a run inside a run (an inline-block's) starts lists of its own.
        let mut pieces = std::mem::take(&mut self.scratch.pieces);
        pieces.clear();
        let outer_top = std::mem::replace(&mut self.run_top, y);
        if first_in_block {
            self.summary_marker(container, None, &mut pieces);
        }
        for f in items {
            if let Flow::Inline(id, link) = *f {
                self.pieces(id, link, w, &mut pieces);
            }
        }
        // Whitespace alone makes no lines.
        if pieces
            .iter()
            .all(|p| matches!(p, Piece::Space { keep: false, .. } | Piece::Open { .. } | Piece::Close { .. }))
        {
            self.scratch.pieces = pieces;
            self.run_top = outer_top;
            return Laid::default();
        }
        let cs = self.style(container);
        let indent = if first_in_block { px(cs.text_indent, w) } else { 0.0 };
        // Beside floats, lines are shorter, and the run may start lower.
        let mut top = y;
        let bands = if self.floats.iter().any(|f| f.bottom > y + 0.01) {
            self.bands(&pieces, container, x, w, &mut top)
        } else {
            Vec::new()
        };
        let mut placed = std::mem::take(&mut self.scratch.placed);
        let mut lines = std::mem::take(&mut self.scratch.lines);
        placed.clear();
        lines.clear();
        // Right-to-left text puts pieces in another order, seen (#805): their
        // levels are worked out on the block's pieces, which a new width
        // doesn't change, and kept.
        let rtl = self.bidi && self.style(container).rtl;
        let rtl_nodes = &self.rtl_nodes;
        let bidi = self.bidi
            && (rtl || !rtl_nodes.is_empty()
                && pieces.iter().any(
                    |p| matches!(p, Piece::Word { node, .. } if rtl_nodes.get(*node as usize) == Some(&true)),
                ));
        // Each placed piece's level, with bidi; nothing to keep without.
        let levels = if bidi {
            self.break_lines_bidi(container, rtl, &mut pieces, w, indent, &bands, &mut placed, &mut lines)
        } else {
            self.break_lines::<false>(
                &mut pieces,
                w,
                indent,
                &bands,
                &mut placed,
                &mut lines,
                &mut Vec::new(),
            );
            Vec::new()
        };
        let mut cursor = top;
        let mut out = Laid::default();
        for (n, line) in lines.iter().enumerate() {
            if cursor > self.until {
                self.cuts += 1;
                break;
            }
            if !self.spend() {
                break;
            }
            self.stats.lines += 1;
            let (bx, bw) = bands.get(n).copied().unwrap_or((0.0, w));
            let line_x = if n == 0 { x + bx + indent } else { x + bx };
            let line_w = if n == 0 { bw - indent } else { bw };
            let on_line = &placed[line.start..line.end];
            let last = n + 1 == lines.len();
            let cs = self.style(container);
            let baseline = if cs.text_overflow == TextOverflow::Ellipsis
                && cs.overflow_hidden
                && line.width > line_w + 0.01
            {
                let (cut, width) = self.ellipsized(container, on_line, line_w);
                let mut cut_levels = Vec::new();
                if bidi {
                    self.levels_of(&cut, rtl, &mut cut_levels);
                }
                let at = bidi.then_some(&cut_levels[..]);
                self.place_line::<true>(container, &cut, width, line_x, cursor, line_w, w, opacity, last, at)
            } else {
                if bidi {
                    let at = Some(&levels[line.start..line.end]);
                    self.place_line::<true>(
                        container, on_line, line.width, line_x, cursor, line_w, w, opacity, last, at,
                    )
                } else {
                    self.place_line::<false>(
                        container, on_line, line.width, line_x, cursor, line_w, w, opacity, last, None,
                    )
                }
            };
            out.first_baseline = out.first_baseline.or(Some(baseline.0));
            out.last_baseline = Some(baseline.0);
            cursor += baseline.1;
        }
        placed.clear();
        if bidi {
            self.scratch.block_levels = levels;
        }
        self.scratch.pieces = pieces;
        self.scratch.placed = placed;
        self.scratch.lines = lines;
        self.run_top = outer_top;
        out.height = cursor - y;
        out
    }

    /// An inline node as pieces for line breaking. None, past [`MAX_DEPTH`].
    fn pieces(&mut self, id: NodeId, link: Option<(NodeId, u32)>, avail: f32, out: &mut Vec<Piece<'a>>) {
        if self.spend() && self.descend() {
            self.pieces_within(id, link, avail, out);
            self.ascend();
        }
    }

    fn pieces_within(
        &mut self,
        id: NodeId,
        link: Option<(NodeId, u32)>,
        avail: f32,
        out: &mut Vec<Piece<'a>>,
    ) {
        let n = self.node(id);
        let s = self.style(id);
        let link = self.link_of(id).map(|l| (id, l)).or(link);
        match &n.kind {
            Kind::Text(t) => self.words(id, t, s, link, out),
            Kind::Break => out.push(Piece::Break),
            Kind::Image(img) => {
                let (w, h) = self.image_box(id, img, avail);
                // The piece holds its margins, as an inline-block's does:
                // placing it takes them off again.
                let edges = self.h_padding_border(s, avail)
                    + px(s.margin[3], avail).max(0.0)
                    + px(s.margin[1], avail).max(0.0);
                let v = s.border[0].used_width() + s.border[2].used_width();
                out.push(Piece::Atomic { node: id, width: w + edges, height: h + v, baseline: h + v, link });
            }
            Kind::Placeholder(label) => {
                let font = Font::of(s);
                let w = self.width(label, &font) + 16.0;
                let h = line_height(s) + 8.0;
                // Its margins too, as an image's: placing it takes them off.
                let margins = px(s.margin[3], avail).max(0.0) + px(s.margin[1], avail).max(0.0);
                out.push(Piece::Atomic {
                    node: id,
                    width: w + margins,
                    height: h,
                    baseline: h - 4.0 - font.size * 0.3,
                    link,
                });
            }
            _ if s.display == Display::InlineBlock => {
                let (min, max) = self.intrinsic_of(id);
                let edges = self.h_padding_border(s, avail);
                let mut w = match s.width {
                    Length::Auto => (max + edges).min(avail).max(min + edges),
                    l => px(l, avail) + edges,
                };
                // `max-width` and then `min-width`, as for a block (#527: the
                // fluid-hybrid email's columns, `width:100%; max-width:290px`).
                // A percentage of nothing, while measuring, is left out.
                let limit = |l: Length| match l {
                    Length::Px(_) => Some(px(l, avail) + edges),
                    Length::Percent(_) if !self.widths_only => Some(px(l, avail) + edges),
                    _ => None,
                };
                if let Some(m) = limit(s.max_width) {
                    w = w.min(m);
                }
                if let Some(m) = limit(s.min_width) {
                    w = w.max(m);
                }
                let laid = if self.widths_only { Laid::default() } else { self.laid_aside(id, w).0 };
                let ml = px(s.margin[3], avail).max(0.0);
                let mr = px(s.margin[1], avail).max(0.0);
                let baseline = laid.last_baseline.unwrap_or(laid.height);
                out.push(Piece::Atomic { node: id, width: w + ml + mr, height: laid.height, baseline, link });
            }
            _ => {
                let left =
                    px(s.padding[3], avail) + s.border[3].used_width() + px(s.margin[3], avail).max(0.0);
                let right =
                    px(s.padding[1], avail) + s.border[1].used_width() + px(s.margin[1], avail).max(0.0);
                out.push(Piece::Open { node: id, width: left });
                self.summary_marker(id, link, out);
                for c in self.shown_children(id) {
                    self.pieces(c, link, avail, out);
                }
                out.push(Piece::Close { node: id, width: right });
            }
        }
    }

    /// A `<summary>`'s disclosure triangle, open or closed.
    fn summary_marker(&mut self, id: NodeId, link: Option<(NodeId, u32)>, out: &mut Vec<Piece<'a>>) {
        if self.node(id).role == Role::Button
            && let Kind::Details { open } = self.node(self.parents[id as usize]).kind
        {
            let marker = if open { "▾ " } else { "▸ " };
            let width = self.width(marker, &Font::of(self.style(id)));
            out.push(Piece::Word { node: id, text: Cow::Borrowed(marker), width, link });
        }
    }

    fn words(
        &mut self,
        id: NodeId,
        text: &'a str,
        s: &Style,
        link: Option<(NodeId, u32)>,
        out: &mut Vec<Piece<'a>>,
    ) {
        self.stats.text_runs += 1;
        let style = self.style_index(id);
        let i = id as usize;
        if !matches!(&self.runs.at[i], Some(r) if r.style as usize == style && r.len as usize == text.len()) {
            self.measure_run(i, text, s, style);
        }
        let Some(run) = &self.runs.at[i] else { return };
        let keep = matches!(s.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
        // Each word is a slice of the text, borrowed when the text is the
        // page's own: no copy for every word at every width.
        out.extend(self.runs.pieces[run.from as usize..run.to as usize].iter().map(|p| match *p {
            RunPiece::Word { start, end, width } => {
                let (a, b) = (start as usize, end as usize);
                let text = match &run.transformed {
                    None => Cow::Borrowed(&text[a..b]),
                    Some(t) => Cow::Owned(t[a..b].to_string()),
                };
                Piece::Word { node: id, text, width, link }
            }
            RunPiece::Space { width, natural } => Piece::Space { node: id, width, natural, link, keep },
            RunPiece::Break => Piece::Break,
        }));
    }

    /// The index in [`Doc::styles`] of node `id`'s style in this band.
    fn style_index(&self, id: NodeId) -> usize {
        self.styles[id as usize] as usize
    }

    /// Text node `node`'s text broken into words and spaces in style `s`,
    /// each measured, kept in [`Self::runs`].
    fn measure_run(&mut self, node: usize, text: &str, s: &Style, style: usize) {
        let font = Font::of(s);
        let transformed = match s.text_transform {
            TextTransform::None => None,
            TextTransform::Uppercase => Some(text.to_uppercase()),
            TextTransform::Lowercase => Some(text.to_lowercase()),
            TextTransform::Capitalize => {
                let mut t = String::with_capacity(text.len());
                let mut start = true;
                for c in text.chars() {
                    if start && c.is_alphabetic() {
                        t.extend(c.to_uppercase());
                    } else {
                        t.push(c);
                    }
                    start = c.is_whitespace();
                }
                Some(t)
            }
        };
        let t = transformed.as_deref().unwrap_or(text);
        let ls = s.letter_spacing;
        let pre = matches!(s.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
        let space_w = self.space(&font) + ls;
        let mut pieces = std::mem::take(&mut self.runs.pieces);
        if pieces.capacity() == 0 {
            // Room for about a word and a space for every six bytes of text,
            // so a page's pieces seldom need the list to grow.
            pieces.reserve(self.text_bytes / 3 + 16);
        }
        if let Some(old) = &self.runs.at[node] {
            self.runs.stale += (old.to - old.from) as usize;
        }
        // Mostly stale (band after band measured again): start the list afresh.
        if self.runs.stale > pieces.len() / 2 + 1024 {
            pieces.clear();
            self.runs.at.iter_mut().for_each(|r| *r = None);
            self.runs.stale = 0;
        }
        let from = pieces.len();
        let mut start = 0;
        let flush = |e: &mut Self, end: usize, start: usize, pieces: &mut Vec<RunPiece>| {
            if end > start {
                let word = &t[start..end];
                let width = e.measure(word, &font) + ls * word.chars().count() as f32;
                pieces.push(RunPiece::Word { start: start as u32, end: end as u32, width });
            }
        };
        for (i, c) in t.char_indices() {
            match c {
                '\n' if pre || s.white_space == WhiteSpace::PreLine => {
                    flush(self, i, start, &mut pieces);
                    start = i + 1;
                    pieces.push(RunPiece::Break);
                }
                ' ' | '\t' | '\n' => {
                    flush(self, i, start, &mut pieces);
                    start = i + 1;
                    let width = if c == '\t' && pre { space_w * 8.0 } else { space_w };
                    pieces.push(RunPiece::Space { width, natural: space_w });
                }
                _ => {}
            }
        }
        flush(self, t.len(), start, &mut pieces);
        let to = pieces.len();
        self.runs.pieces = pieces;
        let transformed = transformed.map(String::into_boxed_str);
        self.runs.at[node] = Some(Run {
            style: style as u32,
            len: text.len() as u32,
            from: from as u32,
            to: to as u32,
            transformed,
        });
    }

    fn can_wrap(&self, node: NodeId) -> bool {
        wraps_in(self.style(node))
    }

    /// Breaks `pieces` (taking them, leaving the list empty) into lines `w`
    /// wide, the first `indent` narrower: their pieces go in `placed`, in
    /// order, and each line's range of them in `lines`.
    /// With `BIDI`, `sources` gets, for each placed piece, the index in
    /// `pieces` of the piece it's (part of), so levels worked out for those
    /// can be looked up for these (see [`Engine::block_levels`]).
    // The last line's `finish!` sets what's never read again.
    #[allow(clippy::too_many_arguments, unused_assignments)]
    fn break_lines<const BIDI: bool>(
        &mut self,
        pieces: &mut Vec<Piece<'a>>,
        w: f32,
        indent: f32,
        bands: &[(f32, f32)],
        placed: &mut Vec<Piece<'a>>,
        lines: &mut Vec<Line>,
        sources: &mut Vec<u32>,
    ) {
        let _span = tracing::debug_span!("layout.line_breaking").entered();
        placed.reserve(pieces.len());
        // The line being filled: its pieces are placed[start..], `filled` wide.
        let mut start = placed.len();
        let mut filled = 0.0f32;
        let mut has_content = false;
        let avail = |n: usize| {
            let full = bands.get(n).map_or(w, |b| b.1);
            if n == 0 { full - indent } else { full }
        };
        // Spaces dropped from line ends since the last piece's sources were
        // noted: always before the piece being placed adds any of its own.
        let mut dropped = 0usize;
        // Ends the line being filled. A macro, not a closure, so it's always
        // inlined: it's on every line's path.
        macro_rules! finish {
            () => {{
                // Spaces at the end of a line hang outside it.
                while placed.len() > start
                    && let Some(Piece::Space { keep: false, width, .. }) = placed.last()
                {
                    filled -= width;
                    placed.pop();
                    if BIDI {
                        dropped += 1;
                    }
                }
                lines.push(Line { start, end: placed.len(), width: filled });
                start = placed.len();
                filled = 0.0;
                has_content = false;
            }};
        }
        // Notes `source` as the piece placed since the last note came from.
        macro_rules! note {
            ($source:expr) => {{
                sources.truncate(sources.len() - std::mem::take(&mut dropped));
                sources.resize(placed.len(), $source as u32);
            }};
        }
        let count = pieces.len();
        for (source, p) in pieces.drain(..).enumerate() {
            if BIDI && source > 0 {
                note!(source - 1);
            }
            match p {
                Piece::Break => {
                    placed.push(Piece::Break);
                    finish!();
                }
                Piece::Space { keep, width, .. } => {
                    let after_space = matches!(
                        placed[start..]
                            .iter()
                            .rev()
                            .find(|p| !matches!(p, Piece::Open { .. } | Piece::Close { .. })),
                        Some(Piece::Space { .. })
                    );
                    if !keep && (!has_content || after_space) {
                        continue;
                    }
                    filled += width;
                    placed.push(p);
                }
                Piece::Open { width, .. } | Piece::Close { width, .. } => {
                    filled += width;
                    placed.push(p);
                }
                Piece::Word { node, mut text, mut width, link } => {
                    let room = avail(lines.len());
                    // One look at the style per word: this is every word's path.
                    let s = self.style(node);
                    let wraps = wraps_in(s);
                    // `word-break: break-all` fills the line between letters
                    // instead of starting another.
                    let break_all = wraps && s.break_all && text.chars().nth(1).is_some();
                    // A word that doesn't fit and has places inside it a line
                    // may break (UAX 14: after a hyphen or a soft hyphen,
                    // between CJK characters): as much of it as fits ends
                    // this line, and the rest goes on to the next. Only the
                    // word at the end of a line is looked at, so other words
                    // cost nothing.
                    if wraps && !break_all && filled + width > room + 0.01 && may_break_inside(&text) {
                        let font = Font::of(s);
                        let ls = s.letter_spacing;
                        loop {
                            let left = avail(lines.len()) - filled;
                            if width <= left + 0.01 {
                                break;
                            }
                            let mut breaks = std::mem::take(&mut self.breaks);
                            breaks_inside(&text, &mut breaks);
                            let found = self.break_inside(
                                &mut breaks,
                                &text,
                                left,
                                has_content,
                                &placed[start..],
                                &font,
                                ls,
                                s,
                            );
                            self.breaks = breaks;
                            let fit = match found {
                                Found::Fits(f) => f,
                                Found::NoBreak | Found::Letters => break,
                                Found::EndLine => {
                                    finish!();
                                    continue;
                                }
                            };
                            let (end, drawn, w) = fit;
                            placed.push(Piece::Word { node, text: drawn, width: w, link });
                            filled += w;
                            has_content = true;
                            finish!();
                            text = slice(&text, end..text.len());
                            width = self.measure(&text, &font) + ls * text.chars().count() as f32;
                        }
                    }
                    if has_content
                        && wraps
                        && !break_all
                        && filled + width > room + 0.01
                        && self.break_allowed(&placed[start..])
                    {
                        finish!();
                    }
                    let room = avail(lines.len());
                    let too_long = s.overflow_wrap != OverflowWrap::Normal && width > room && filled < 0.01;
                    if wraps && (too_long || (break_all && filled + width > room + 0.01)) {
                        // Broken between letters: longer than a whole line,
                        // or filling one.
                        let font = Font::of(s);
                        let ls = s.letter_spacing;
                        let mut part = String::new();
                        for c in text.chars() {
                            part.push(c);
                            let pw = self.measure(&part, &font) + ls * part.chars().count() as f32;
                            // A letter that doesn't fit after what's on the
                            // line starts the next one.
                            if part.chars().count() == 1
                                && has_content
                                && pw > avail(lines.len()) - filled + 0.01
                                && self.break_allowed_in(&placed[start..], break_all)
                            {
                                finish!();
                            }
                            if pw > avail(lines.len()) - filled && part.chars().count() > 1 {
                                part.pop();
                                let width = self.measure(&part, &font) + ls * part.chars().count() as f32;
                                placed.push(Piece::Word {
                                    node,
                                    text: Cow::Owned(std::mem::take(&mut part)),
                                    width,
                                    link,
                                });
                                filled += width;
                                has_content = true;
                                finish!();
                                part.push(c);
                            }
                        }
                        let width = self.measure(&part, &font) + ls * part.chars().count() as f32;
                        placed.push(Piece::Word { node, text: Cow::Owned(part), width, link });
                        filled += width;
                        has_content = true;
                        continue;
                    }
                    filled += width;
                    placed.push(Piece::Word { node, text, width, link });
                    has_content = true;
                }
                Piece::Atomic { node, width, .. } => {
                    let wraps = self.can_wrap(node) || self.parent_wraps(node);
                    if has_content
                        && wraps
                        && filled + width > avail(lines.len()) + 0.01
                        && self.break_allowed(&placed[start..])
                    {
                        finish!();
                    }
                    filled += width;
                    placed.push(p);
                    has_content = true;
                }
            }
        }
        if BIDI && count > 0 {
            note!(count - 1);
        }
        if placed.len() > start {
            finish!();
        }
        if BIDI {
            note!(count.saturating_sub(1));
        }
        // A trailing <br> ends its line; it doesn't start an empty one.
    }

    /// Where `word`, `left` too wide for the room left on its line, breaks
    /// at one of `breaks`: the longest part that fits (a part grows with its
    /// end, so it's found by halves), or else the line ends before the word,
    /// or on a line of its own where not even the shortest part fits, that
    /// part sticks out (or with overflow-wrap, the word breaks between
    /// letters).
    #[allow(clippy::too_many_arguments)]
    fn break_inside(
        &mut self,
        breaks: &mut [usize],
        word: &Cow<'a, str>,
        left: f32,
        has_content: bool,
        line: &[Piece],
        font: &Font,
        ls: f32,
        s: &Style,
    ) -> Found<'a> {
        if breaks.is_empty() {
            return Found::NoBreak;
        }
        let part = |e: &mut Self, end: usize| {
            part_of(word, end, |t| e.measure(t, font) + ls * t.chars().count() as f32)
        };
        let (mut lo, mut hi, mut fit) = (0, breaks.len(), None);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let (drawn, w) = part(self, breaks[mid]);
            if w <= left + 0.01 {
                fit = Some((breaks[mid], drawn, w));
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        match fit {
            Some(f) => Found::Fits(f),
            None if has_content && self.break_allowed(line) => Found::EndLine,
            None if s.overflow_wrap != OverflowWrap::Normal => Found::Letters,
            None => {
                let (drawn, w) = part(self, breaks[0]);
                Found::Fits((breaks[0], drawn, w))
            }
        }
    }

    /// `line`, too wide for `room`, cut to end with "…" where it fits
    /// (`text-overflow: ellipsis`): words up to the last that fits whole,
    /// then as many of the next one's letters as fit, then the ellipsis in
    /// the block's font. What follows is left out, but for its inline boxes'
    /// ends, so each box opened is closed. Its pieces, and their width.
    fn ellipsized(&mut self, container: NodeId, line: &[Piece<'a>], room: f32) -> (Vec<Piece<'a>>, f32) {
        const ELLIPSIS: &str = "\u{2026}";
        let ellipsis_w = self.measure(ELLIPSIS, &Font::of(self.style(container)));
        let fits = room - ellipsis_w;
        let mut out = Vec::with_capacity(line.len() + 1);
        let mut width = 0.0;
        let mut cut = false;
        let mut ended = false;
        let mut skipped = 0usize;
        for p in line {
            match p {
                // Boxes opened after the cut are left out, with their ends.
                Piece::Open { .. } if cut => skipped += 1,
                Piece::Close { .. } if skipped > 0 => skipped -= 1,
                Piece::Open { width: w, .. } | Piece::Close { width: w, .. } => {
                    width += w;
                    out.push(p.clone());
                }
                _ if cut => {}
                Piece::Word { node, text, width: w, link } => {
                    if width + w <= fits + 0.01 {
                        width += w;
                        out.push(p.clone());
                        continue;
                    }
                    // As many letters as fit.
                    let s = self.style(*node);
                    let font = Font::of(s);
                    let ls = s.letter_spacing;
                    let mut end = 0;
                    let mut part_w = 0.0;
                    for (i, c) in text.char_indices() {
                        let e = i + c.len_utf8();
                        let pw = self.measure(&text[..e], &font) + ls * text[..e].chars().count() as f32;
                        if width + pw > fits + 0.01 {
                            break;
                        }
                        (end, part_w) = (e, pw);
                    }
                    if end > 0 {
                        let part = match text {
                            Cow::Borrowed(t) => Cow::Borrowed(&t[..end]),
                            Cow::Owned(t) => Cow::Owned(t[..end].to_owned()),
                        };
                        out.push(Piece::Word { node: *node, text: part, width: part_w, link: *link });
                        width += part_w;
                    }
                    cut = true;
                }
                Piece::Space { width: w, .. } | Piece::Atomic { width: w, .. } => {
                    if width + w <= fits + 0.01 {
                        width += w;
                        out.push(p.clone());
                    } else {
                        cut = true;
                    }
                }
                Piece::Break => out.push(Piece::Break),
            }
            if cut && !ended {
                out.push(Piece::Word {
                    node: container,
                    text: Cow::Borrowed(ELLIPSIS),
                    width: ellipsis_w,
                    link: None,
                });
                width += ellipsis_w;
                ended = true;
            }
        }
        (out, width)
    }

    fn parent_wraps(&self, node: NodeId) -> bool {
        self.can_wrap(self.parents[node as usize])
    }

    /// [`Self::break_allowed`], or between the letters of words that
    /// `word-break: break-all` breaks anywhere (`letters`).
    fn break_allowed_in(&self, line: &[Piece], letters: bool) -> bool {
        letters || self.break_allowed(line)
    }

    /// Whether the line ends somewhere a break may go: after a space, or
    /// between two boxes (images side by side may wrap, as browsers allow).
    fn break_allowed(&self, line: &[Piece]) -> bool {
        for p in line.iter().rev() {
            match p {
                Piece::Open { .. } | Piece::Close { .. } => continue,
                Piece::Space { .. } | Piece::Atomic { .. } => return true,
                Piece::Word { .. } => return false,
                Piece::Break => return true,
            }
        }
        true
    }

    /// The embedding level of each of `pieces` by UAX 9 (#805), into `out`:
    /// from the levels of their text, as one paragraph of `rtl`'s
    /// direction, spaces as spaces and a box as U+FFFC. An inline box's
    /// edges take the level of the text next to them inside it, so they move
    /// with that text. Worked out once for a block's pieces, before they're
    /// broken into lines, as UAX 9 has it.
    /// [`Self::break_lines`] for a block with right-to-left text: also
    /// gives each placed piece's level. Kept out of the way of the usual
    /// case, which it would otherwise be compiled into.
    #[allow(clippy::too_many_arguments)]
    #[cold]
    #[inline(never)]
    fn break_lines_bidi(
        &mut self,
        container: NodeId,
        rtl: bool,
        pieces: &mut Vec<Piece<'a>>,
        w: f32,
        indent: f32,
        bands: &[(f32, f32)],
        placed: &mut Vec<Piece<'a>>,
        lines: &mut Vec<Line>,
    ) -> Vec<u8> {
        let mut sources = std::mem::take(&mut self.scratch.sources);
        sources.clear();
        let (key, kept) = self.block_levels(container, pieces, rtl);
        self.break_lines::<true>(pieces, w, indent, bands, placed, lines, &mut sources);
        let mut levels = std::mem::take(&mut self.scratch.block_levels);
        levels.clear();
        levels.extend(sources.iter().map(|&i| kept[i as usize]));
        self.bidi_levels.insert(key.0, (key.1, kept));
        self.scratch.sources = sources;
        levels
    }

    /// The levels of `pieces`, a block's (see [`Self::levels_of`]): as kept
    /// from the last layout if they're the same pieces, which they are but
    /// for their widths when only the view's width changed. With what to
    /// keep them under: the block, and how many pieces and bytes of text.
    #[allow(clippy::type_complexity)]
    fn block_levels(
        &mut self,
        container: NodeId,
        pieces: &[Piece],
        rtl: bool,
    ) -> ((NodeId, (usize, usize)), Vec<u8>) {
        let bytes: usize =
            pieces.iter().map(|p| if let Piece::Word { text, .. } = p { text.len() } else { 1 }).sum();
        let size = (pieces.len(), bytes);
        match self.bidi_levels.remove(&container) {
            Some((kept, levels)) if kept == size => ((container, size), levels),
            other => {
                let mut levels = other.map(|(_, l)| l).unwrap_or_default();
                self.levels_of(pieces, rtl, &mut levels);
                ((container, size), levels)
            }
        }
    }

    fn levels_of(&mut self, pieces: &[Piece], rtl: bool, out: &mut Vec<u8>) {
        use unicode_bidi::{Level, ParagraphBidiInfo};
        out.clear();
        out.resize(pieces.len(), EDGE);
        let mut quick = Quick::new(rtl);
        let fed = pieces.iter().enumerate().all(|(i, p)| match p {
            Piece::Word { text, .. } => text.chars().all(|c| quick.push(i, c, out)),
            Piece::Space { .. } => quick.push(i, ' ', out),
            Piece::Atomic { .. } => quick.push(i, '\u{FFFC}', out),
            _ => true,
        });
        let base = if rtl { Level::rtl() } else { Level::ltr() };
        if fed {
            quick.finish(out);
        } else {
            // The whole algorithm, on the paragraph's text.
            let s = &mut self.scratch;
            s.line_text.clear();
            s.starts.clear();
            for p in pieces {
                s.starts.push(s.line_text.len());
                match p {
                    Piece::Word { text, .. } => s.line_text.push_str(text),
                    Piece::Space { .. } => s.line_text.push(' '),
                    Piece::Atomic { .. } => s.line_text.push('\u{FFFC}'),
                    _ => {}
                }
            }
            let info = ParagraphBidiInfo::new(&s.line_text, Some(base));
            for ((p, &at), level) in pieces.iter().zip(&s.starts).zip(out.iter_mut()) {
                *level = match p {
                    Piece::Word { text, .. } if text.is_empty() => EDGE,
                    Piece::Word { .. } | Piece::Space { .. } | Piece::Atomic { .. } => {
                        info.levels.get(at).map_or(base.number(), |l| l.number())
                    }
                    _ => EDGE,
                };
            }
        }
        for (i, p) in pieces.iter().enumerate() {
            if out[i] == EDGE {
                let near = match p {
                    Piece::Open { .. } => out[i + 1..].iter().find(|&&l| l != EDGE),
                    _ => out[..i].iter().rev().find(|&&l| l != EDGE),
                };
                out[i] = near.copied().unwrap_or(base.number());
            }
        }
    }

    /// Puts `line`'s pieces, at `levels` (see [`Self::levels_of`]), in the
    /// order they're seen, into `scratch.order` as indexes, with the levels
    /// used in `scratch.levels`. Rule L1 first: spaces ending the line, or
    /// before a forced break, take the paragraph's level. Then rule L2: from
    /// the highest level down to the lowest odd one, every run of pieces at
    /// that level or higher reverses.
    fn visual_order(&mut self, line: &[Piece], levels: &[u8], rtl: bool) {
        let s = &mut self.scratch;
        let base = u8::from(rtl);
        s.levels.clear();
        s.levels.extend_from_slice(levels);
        s.order.clear();
        let mut trailing = true;
        for (i, p) in line.iter().enumerate().rev() {
            match p {
                Piece::Space { .. } if trailing => s.levels[i] = base,
                Piece::Break => trailing = true,
                Piece::Open { .. } | Piece::Close { .. } => {}
                _ => trailing = false,
            }
        }
        s.order.extend(0..line.len());
        let (Some(&max), Some(&min)) = (s.levels.iter().max(), s.levels.iter().min()) else {
            return;
        };
        let lowest_odd = min | 1;
        let mut level = max;
        while level >= lowest_odd {
            let mut i = 0;
            while i < s.order.len() {
                if s.levels[s.order[i]] >= level {
                    let j =
                        (i..s.order.len()).find(|&j| s.levels[s.order[j]] < level).unwrap_or(s.order.len());
                    s.order[i..j].reverse();
                    i = j;
                } else {
                    i += 1;
                }
            }
            level -= 1;
        }
    }

    /// Places one line: works out its height from what's on it, aligns it,
    /// and paints it. Returns its baseline and its height. `w` is the room
    /// on the line, less than the block's width `of` on a first line a
    /// `text-indent` pushes in (past the block's right edge, a large one):
    /// boxes' percentage margins and paddings are of the block's width, as
    /// [`Self::pieces`] took them.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn place_line<const BIDI: bool>(
        &mut self,
        container: NodeId,
        line: &[Piece],
        line_width: f32,
        x: f32,
        y: f32,
        w: f32,
        of: f32,
        opacity: f32,
        last: bool,
        levels: Option<&[u8]>,
    ) -> (f32, f32) {
        let cs = self.style(container);
        let strut = Font::of(cs);
        let (sa, sd) = (self.m.ascent(&strut), self.m.descent(&strut));
        let slh = line_height(cs);
        let mut above = sa + (slh - sa - sd) / 2.0;
        let mut below = slh - above;
        // `vertical-align: middle` puts a box's middle half an x-height above
        // the baseline.
        let mid = self.m.x_height(&strut) / 2.0;
        // The tallest boxes aligned to the line's top and to its bottom,
        // which fit to the line rather than its baseline.
        let (mut to_top, mut to_bottom) = (0.0f32, 0.0f32);
        // Vertical metrics of what's on the line.
        for p in line {
            match p {
                Piece::Word { node, .. } | Piece::Space { node, .. } => {
                    let s = self.style(*node);
                    let f = Font::of(s);
                    let (a, d) = (self.m.ascent(&f), self.m.descent(&f));
                    let lh = line_height(s);
                    let shift = self.shift(s);
                    let top = a + (lh - a - d) / 2.0 - shift;
                    above = above.max(top);
                    below = below.max(lh - top);
                }
                Piece::Atomic { node, height, baseline, .. } => {
                    let s = self.style(*node);
                    let (a, d) = match s.vertical_align {
                        VerticalAlign::Middle => (height / 2.0 + mid, height / 2.0 - mid),
                        VerticalAlign::Top => {
                            to_top = to_top.max(*height);
                            continue;
                        }
                        VerticalAlign::Bottom => {
                            to_bottom = to_bottom.max(*height);
                            continue;
                        }
                        _ => (*baseline, height - baseline),
                    };
                    above = above.max(a);
                    below = below.max(d);
                }
                _ => {}
            }
        }
        // A box at the top taller than the rest makes the line deeper below
        // the baseline; one at the bottom, higher above it.
        below += (to_top - above - below).max(0.0);
        above += (to_bottom - above - below).max(0.0);
        let height = above + below;
        let line_h = height;
        let baseline = y + above;
        let free = w - line_width;
        // A block's last line, and a line a <br> ends, aren't justified.
        let ends_paragraph = last || matches!(line.last(), Some(Piece::Break));
        let start = match cs.text_align {
            TextAlign::Center => free / 2.0,
            TextAlign::Right => free,
            TextAlign::Start if cs.rtl => free,
            _ => 0.0,
        }
        .max(0.0);
        let spaces = line.iter().filter(|p| matches!(p, Piece::Space { .. })).count();
        let justify = if cs.text_align == TextAlign::Justify && !ends_paragraph && spaces > 0 && free > 0.0 {
            free / spaces as f32
        } else {
            0.0
        };
        // Right-to-left text puts the pieces in another order, seen (#805).
        // Compiled twice: without bidi, the branches for it go.
        let bidi = BIDI && levels.is_some_and(|l| l.len() == line.len()) && !line.is_empty();
        if let Some(levels) = levels.filter(|_| bidi) {
            self.visual_order(line, levels, cs.rtl);
        }
        // The order the pieces are seen in, their levels, and where each was
        // put: used only with bidi.
        let (order, levels, mut placed_at) = if bidi {
            let mut placed_at = std::mem::take(&mut self.scratch.placed_at);
            placed_at.clear();
            placed_at.resize(line.len(), (0.0, 0.0));
            (std::mem::take(&mut self.scratch.order), std::mem::take(&mut self.scratch.levels), placed_at)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let mut pen = x + start;
        // Inline boxes' extents on this line, painted under the text.
        let mut open: Vec<(NodeId, f32)> = Vec::new();
        let mut spans: Vec<(NodeId, f32, f32)> = Vec::new();
        let mut text_paints = std::mem::take(&mut self.scratch.text_paints);
        // Words in one font and colour, a plain space apart, make one run of
        // text: (its paint's index, where the run's next word would start, the
        // space before it, whether it's right-to-left).
        let mut run: Option<(usize, f32, &str, bool)> = None;
        // The bytes of text left on the line, so a run's string is made big
        // enough for the rest of it at once rather than grown word by word.
        let mut left: usize = line
            .iter()
            .map(|p| match p {
                Piece::Word { text, .. } => text.len(),
                Piece::Space { .. } => 1,
                _ => 0,
            })
            .sum();
        for (k, p) in line.iter().enumerate() {
            let (i, p) = if bidi { (order[k], &line[order[k]]) } else { (k, p) };
            let at = pen;
            // Right-to-left words join only each other, in the order
            // they're read: the shaper orders the text it's given itself.
            let rtl_word = bidi && levels[i] % 2 == 1;
            match p {
                // Seen out of order, a box's extent is worked out after.
                Piece::Open { width, .. } | Piece::Close { width, .. } if bidi => pen += width,
                Piece::Open { node, width } => {
                    open.push((*node, pen));
                    pen += width;
                }
                Piece::Close { node, width } => {
                    pen += width;
                    if let Some(i) = open.iter().rposition(|(n, _)| n == node) {
                        let (_, x0) = open.remove(i);
                        spans.push((*node, x0, pen));
                    }
                }
                Piece::Word { node, text, width, link } => {
                    let s = self.style(*node);
                    let by = baseline + self.shift(s);
                    left = left.saturating_sub(text.len());
                    if s.visible {
                        let font = Font::of(s);
                        let color = faded(s.color, opacity);
                        let joined = run
                            .take()
                            .filter(|(_, at, _, rtl)| *rtl == rtl_word && (at - pen).abs() < 0.01)
                            .and_then(|(i, _, gap, _)| match text_paints.get_mut(i) {
                                Some(Paint::Text {
                                    x,
                                    y,
                                    w,
                                    text: t,
                                    font: f,
                                    color: c,
                                    letter_spacing,
                                    ..
                                }) if *y == by
                                    && *f == font
                                    && *c == color
                                    && *letter_spacing == s.letter_spacing =>
                                {
                                    if rtl_word {
                                        // Seen right to left, the word read
                                        // first comes last: the run's text
                                        // stays in the order it's read, for
                                        // the shaper to turn around.
                                        t.insert_str(0, gap);
                                        t.insert_str(0, text);
                                    } else {
                                        t.push_str(gap);
                                        t.push_str(text);
                                    }
                                    *w = pen + width - *x;
                                    Some(i)
                                }
                                _ => None,
                            });
                        let i = joined.unwrap_or_else(|| {
                            let mut t = String::with_capacity(text.len() + left);
                            t.push_str(text);
                            text_paints.push(Paint::Text {
                                x: pen,
                                y: by,
                                w: *width,
                                text: t,
                                font,
                                color,
                                letter_spacing: s.letter_spacing,
                                node: *node,
                            });
                            text_paints.len() - 1
                        });
                        run = Some((i, pen + width, "", rtl_word));
                        self.decorate(s, pen, by, *width, opacity, &mut text_paints);
                    }
                    if let Some((ln, l)) = link {
                        let lh = line_height(s);
                        self.sink.links.push((
                            *ln,
                            *l,
                            Rect { x: pen, y: by - above.min(lh), w: *width, h: lh },
                        ));
                    }
                    pen += width;
                }
                Piece::Space { node, width, natural, link, .. } => {
                    left = left.saturating_sub(1);
                    let s = self.style(*node);
                    let wid = width + justify;
                    let space = *natural;
                    // A space as wide as the font's own joins the words either side.
                    run = run.take().filter(|(_, at, gap, _)| {
                        gap.is_empty()
                            && (at - pen).abs() < 0.01
                            && s.visible
                            && justify == 0.0
                            && (space - width).abs() < 0.01
                    });
                    if let Some(r) = run.as_mut() {
                        r.1 = pen + wid;
                        r.2 = " ";
                    }
                    if s.visible {
                        self.decorate(s, pen, baseline + self.shift(s), wid, opacity, &mut text_paints);
                    }
                    if let Some((ln, l)) = link {
                        let lh = line_height(s);
                        self.sink.links.push((
                            *ln,
                            *l,
                            Rect { x: pen, y: baseline - above.min(lh), w: wid, h: lh },
                        ));
                    }
                    pen += wid;
                }
                Piece::Atomic { node, width, height, baseline: b, link } => {
                    let s = self.style(*node);
                    let ml = px(s.margin[3], of).max(0.0);
                    let top = match s.vertical_align {
                        VerticalAlign::Middle => baseline - height / 2.0 - mid,
                        VerticalAlign::Top => y,
                        VerticalAlign::Bottom => y + line_h - height,
                        _ => baseline - b,
                    };
                    let bw = width - ml - px(s.margin[1], of).max(0.0);
                    let rect = Rect { x: pen + ml, y: top, w: bw, h: *height };
                    self.atomic(*node, rect, opacity, &mut text_paints);
                    if let Some((ln, l)) = link {
                        self.sink.links.push((*ln, *l, rect));
                    }
                    pen += width;
                }
                Piece::Break => {}
            }
            if bidi {
                placed_at[i] = (at, pen - at);
            }
        }
        if bidi {
            // A box covers its pieces wherever they were put, and boxes
            // still open run to the last of theirs on the line.
            let mut boxes: Vec<(NodeId, f32, f32)> = Vec::new();
            for (p, &(at, w)) in line.iter().zip(&placed_at) {
                let (a, b) = (at.min(at + w), at.max(at + w));
                for e in boxes.iter_mut() {
                    (e.1, e.2) = (e.1.min(a), e.2.max(b));
                }
                match p {
                    Piece::Open { node, .. } => boxes.push((*node, a, b)),
                    Piece::Close { node, .. } => {
                        if let Some(j) = boxes.iter().rposition(|(n, ..)| n == node) {
                            spans.push(boxes.remove(j));
                        }
                    }
                    _ => {}
                }
            }
            spans.append(&mut boxes);
        } else {
            // Boxes still open run to the end of the line.
            for (node, x0) in open {
                spans.push((node, x0, pen));
            }
        }
        if bidi {
            self.scratch.order = order;
            self.scratch.levels = levels;
            self.scratch.placed_at = placed_at;
        }
        for (node, x0, x1) in spans {
            let s = self.style(node);
            let f = Font::of(s);
            let (a, d) = (self.m.ascent(&f), self.m.descent(&f));
            let (pt, pb) = (px(s.padding[0], of), px(s.padding[2], of));
            let (bt, bb) = (s.border[0].used_width(), s.border[2].used_width());
            // Negative letter-spacing can draw text back over itself, past
            // where its box began: the box is then no width, not less.
            let rect = Rect {
                x: x0,
                y: baseline - a - pt - bt,
                w: (x1 - x0).max(0.0),
                h: a + d + pt + pb + bt + bb,
            };
            self.sink.boxes.push((node, rect, false));
            if let Some(name) = &self.node(node).anchor
                && !self.sink.anchors.iter().any(|(n, _)| n == name)
            {
                self.sink.anchors.push((name.clone(), y));
            }
            let mut paints = std::mem::take(&mut self.sink.paints);
            self.box_paints(Some(node), s, rect, opacity, |p| paints.push(p));
            self.sink.paints = paints;
        }
        self.sink.paints.append(&mut text_paints);
        self.scratch.text_paints = text_paints;
        (baseline, height)
    }

    /// How far a `sub` or `super` baseline moves down (positive) or up.
    fn shift(&self, s: &Style) -> f32 {
        match s.vertical_align {
            VerticalAlign::Sub => s.font_size * 0.3,
            VerticalAlign::Super => -s.font_size * 0.5,
            _ => 0.0,
        }
    }

    /// Runs for every word and space: most have no lines, so it's kept
    /// small enough to inline, and the drawing is out of line.
    #[inline]
    fn decorate(&self, s: &Style, x: f32, baseline: f32, w: f32, opacity: f32, out: &mut Vec<Paint>) {
        // Negative letter-spacing can make a word narrower than nothing (its
        // letters overlap): it has no line under it, not one of minus width.
        if (s.underline || s.line_through || s.overline) && w > 0.0 {
            Self::decoration_lines(s, x, baseline, w, opacity, out);
        }
    }

    #[inline(never)]
    fn decoration_lines(s: &Style, x: f32, baseline: f32, w: f32, opacity: f32, out: &mut Vec<Paint>) {
        let thick = (s.font_size / 14.0).max(1.0);
        let color = faded(s.decoration_color.unwrap_or(s.color), opacity);
        // Dots are as long as the line is thick; dashes three times that.
        let dash = match s.decoration_style {
            DecorationStyle::Dotted => thick,
            DecorationStyle::Dashed => thick * 3.0,
            _ => 0.0,
        };
        let mut line = |y: f32| {
            // A line that carries on from the word or space before (just
            // drawn, with perhaps that word's text or another line after it)
            // grows to take this one in: one line under a link, as Chrome
            // draws it, not one for each word and space. (So a dashed line's
            // dashes run on from word to word, too.)
            let start = out.len().saturating_sub(3);
            for p in out[start..].iter_mut().rev() {
                let (r, same) = match p {
                    Paint::Fill { rect, color: c, radius } => {
                        (rect, dash == 0.0 && *c == color && *radius == 0.0)
                    }
                    Paint::Line { rect, color: c, dash: d } => (rect, *d == dash && *c == color),
                    _ => continue,
                };
                if same && r.y == y && r.h == thick && (r.x + r.w - x).abs() < 0.01 {
                    r.w = x + w - r.x;
                    return;
                }
            }
            let rect = Rect { x, y, w, h: thick };
            out.push(if dash > 0.0 {
                Paint::Line { rect, color, dash }
            } else {
                Paint::Fill { rect, color, radius: 0.0 }
            })
        };
        // A double line: a second as thick, a line's width off the first,
        // away from the text (or either side of it, struck through).
        let double = s.decoration_style == DecorationStyle::Double;
        let mut lines = |y: f32, away: f32| {
            if double {
                let (a, b) = if away == 0.0 { (y - thick, y + thick) } else { (y, y + away * thick * 2.0) };
                line(a);
                line(b);
            } else {
                line(y);
            }
        };
        if s.underline {
            lines(baseline + s.font_size * 0.12, 1.0);
        }
        if s.line_through {
            lines(baseline - s.font_size * 0.3, 0.0);
        }
        if s.overline {
            lines(baseline - s.font_size * 0.9, -1.0);
        }
    }

    /// Paints an image, placeholder or inline-block in its place.
    fn atomic(&mut self, node: NodeId, rect: Rect, opacity: f32, out: &mut Vec<Paint>) {
        self.stats.boxes += 1;
        let s = self.style(node);
        self.sink.boxes.push((node, rect, true));
        match &self.node(node).kind {
            Kind::Image(_) => {
                self.box_paints(Some(node), s, rect, opacity, |p| out.push(p));
                let b = s.border.map(|b| b.used_width());
                let (pt, pl) = (px(s.padding[0], rect.w), px(s.padding[3], rect.w));
                let inner = Rect {
                    x: rect.x + b[3] + pl,
                    y: rect.y + b[0] + pt,
                    w: (rect.w - b[1] - b[3] - pl - px(s.padding[1], rect.w)).max(0.0),
                    h: (rect.h - b[0] - b[2] - pt - px(s.padding[2], rect.h)).max(0.0),
                };
                if s.visible {
                    out.push(Paint::Image { rect: inner, node, opacity: opacity * s.opacity });
                }
            }
            Kind::Placeholder(label) => {
                if s.visible {
                    let color = faded(s.color, opacity * 0.6);
                    out.push(Paint::Border {
                        rect,
                        widths: [1.0; 4],
                        colors: [color; 4],
                        styles: [BorderStyle::Dashed; 4],
                        radius: 4.0,
                    });
                    let font = Font::of(s);
                    let a = self.m.ascent(&font);
                    out.push(Paint::Text {
                        x: rect.x + 8.0,
                        y: rect.y + 4.0 + (line_height(s) - a - self.m.descent(&font)) / 2.0 + a,
                        w: self.width(label, &font),
                        text: label.clone(),
                        font,
                        color,
                        letter_spacing: 0.0,
                        node,
                    });
                }
            }
            _ => {
                // An inline-block: what was laid out aside, moved into place.
                let (_, mut mine) = self.laid_aside(node, rect.w);
                mine.offset(rect.x, rect.y);
                if opacity < 1.0 {
                    fade_all(&mut mine.paints, opacity);
                }
                out.extend(mine.paints);
                self.sink.links.extend(mine.links);
                self.sink.anchors.extend(mine.anchors);
                self.sink.boxes.extend(mine.boxes.into_iter().map(|(k, v, _)| (k, v, false)));
            }
        }
    }

    /// An inline-block laid out at (0, 0), `w` wide: as before, if it was
    /// laid out at that width last time.
    fn laid_aside(&mut self, id: NodeId, w: f32) -> (Laid, Sink) {
        if let Some(f) = self.asides.get(&id).cloned() {
            let first = !self.asides_used.contains(&id);
            if self.reusable(&f, w, 1.0, first) {
                self.stats.aside_hits += 1;
                if first {
                    self.asides_used.push(id);
                }
                return (f.laid, f.sink.clone());
            }
        }
        self.stats.aside_misses += 1;
        let saved = std::mem::take(&mut self.sink);
        // Where it ends up isn't known yet. Aligned to the top of its line, it's
        // no higher than the top of its run, so what's below the page's line
        // can be left out. Otherwise where it sits depends on its last line's
        // baseline, so all of it is laid out.
        let inside = match self.style(id).vertical_align {
            VerticalAlign::Top => self.until - self.run_top,
            _ => f32::INFINITY,
        };
        let until = std::mem::replace(&mut self.until, inside);
        let (laid, fragment) = self.fragment(w, 1.0, false, |e| e.block_box(id, 0.0, 0.0, w, 1.0));
        self.until = until;
        let sink = std::mem::replace(&mut self.sink, saved);
        self.asides_used.push(id);
        match fragment {
            Some(f) => {
                self.asides.insert(id, Arc::new(f));
            }
            None => {
                self.asides.remove(&id);
            }
        }
        (laid, sink)
    }

    /// An image's content size: its attributes, its style, its picture's
    /// natural size, scaled to keep its shape when only one side is given.
    /// A picture's height for each unit of its width: its own, once it's
    /// here, or its width and height attributes'.
    fn image_ratio(&self, id: NodeId, img: &Image) -> Option<f32> {
        ratio_of((self.image_size)(id), img)
    }

    fn image_box(&mut self, id: NodeId, img: &Image, avail: f32) -> (f32, f32) {
        let s = self.style(id);
        let natural = (self.image_size)(id);
        let attr_w = img.width.map(|w| w as f32);
        let attr_h = img.height.map(|h| h as f32);
        let w = match s.width {
            Length::Auto => attr_w,
            l => Some(px(l, avail)),
        };
        let h = match s.height {
            Length::Auto => attr_h,
            Length::Percent(_) => None,
            l => Some(px(l, avail)),
        };
        let ratio = ratio_of(natural, img);
        let (mut w, mut h) = match (w, h) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, ratio.map_or(w, |r| w * r)),
            (None, Some(h)) => (ratio.map_or(h, |r| if r > 0.0 { h / r } else { h }), h),
            (None, None) => match natural {
                Some(n) => n,
                None => {
                    // No size and no picture yet: room for the alt text.
                    let font = Font::of(s);
                    if img.alt.is_empty() {
                        (0.0, 0.0)
                    } else {
                        (self.width(&img.alt, &font) + 4.0, line_height(s))
                    }
                }
            },
        };
        if let Length::Px(_) | Length::Percent(_) = s.max_width {
            let max = px(s.max_width, avail);
            if w > max {
                h *= max / w;
                w = max;
            }
        }
        // Then its height's limits, its width following where only the
        // height was given (CSS 2.1 10.4).
        let (lo, hi) = height_limits(s);
        let limited = h.min(hi).max(lo);
        if limited != h {
            if s.width == Length::Auto && attr_w.is_none() && h > 0.0 {
                w *= limited / h;
            }
            h = limited;
        }
        (w.clamp(0.0, crate::style::MAX_LENGTH), h.clamp(0.0, crate::style::MAX_LENGTH))
    }

    // ---- Intrinsic widths ----

    /// The (min-content, max-content) widths of a node's content box.
    fn intrinsic_of(&mut self, id: NodeId) -> (f32, f32) {
        if let Some(&v) = self.intrinsic.get(&id) {
            self.stats.intrinsic_hits += 1;
            return v;
        }
        self.stats.intrinsic_misses += 1;
        let outermost = !std::mem::replace(&mut self.in_intrinsic, true);
        let span =
            if outermost { tracing::info_span!("layout.intrinsic_widths") } else { tracing::Span::none() };
        let _in = span.enter();
        let v = if self.display(id) == Display::Table {
            let shape = self.table_shape(id, &self.shown_children(id));
            let Columns { min, max, .. } = &shape.columns;
            let spacing = self.spacing(id) * (shape.grid.ncols as f32 + 1.0);
            (min.iter().sum::<f32>() + spacing, max.iter().sum::<f32>() + spacing)
        } else if self.display(id) == Display::Flex {
            self.flex_intrinsic(id)
        } else {
            let kids = self.shown_children(id);
            self.content_intrinsic(&kids)
        };
        self.in_intrinsic = !outermost;
        self.intrinsic.insert(id, v);
        v
    }

    /// Content's (min-content, max-content) widths. Nothing, past [`MAX_DEPTH`].
    fn content_intrinsic(&mut self, kids: &[NodeId]) -> (f32, f32) {
        if !self.spend() || !self.descend() {
            return (0.0, 0.0);
        }
        let v = self.content_intrinsic_within(kids);
        self.ascend();
        v
    }

    fn content_intrinsic_within(&mut self, kids: &[NodeId]) -> (f32, f32) {
        let mut flow = Vec::new();
        self.flow(kids, None, &mut flow);
        let (mut min, mut max) = (0.0f32, 0.0f32);
        // Floats side by side, and what's beside them, add up.
        let mut beside = 0.0f32;
        let mut i = 0;
        while i < flow.len() {
            match flow[i] {
                Flow::Block(c, _) => {
                    let (a, b) = self.contribution(c);
                    if self.style(c).clear != Side::None {
                        beside = 0.0;
                    }
                    min = min.max(a);
                    max = max.max(beside + b);
                    if self.is_float(c) {
                        beside += b;
                    }
                    i += 1;
                }
                Flow::Inline(..) => {
                    let start = i;
                    while i < flow.len() && matches!(flow[i], Flow::Inline(..)) {
                        i += 1;
                    }
                    let mut pieces = Vec::new();
                    let was = std::mem::replace(&mut self.widths_only, true);
                    for f in &flow[start..i] {
                        if let Flow::Inline(id, link) = *f {
                            self.pieces(id, link, 0.0, &mut pieces);
                        }
                    }
                    self.widths_only = was;
                    let (a, b) = self.pieces_intrinsic(&pieces);
                    min = min.max(a);
                    max = max.max(beside + b);
                }
            }
        }
        (min, max)
    }

    fn pieces_intrinsic(&self, pieces: &[Piece]) -> (f32, f32) {
        let (mut min, mut max) = (0.0f32, 0.0f32);
        let (mut word, mut line) = (0.0f32, 0.0f32);
        for p in pieces {
            match p {
                Piece::Word { node, text, width, .. } => {
                    line += width;
                    let s = self.style(*node);
                    if !wraps_in(s) {
                        word += width;
                        continue;
                    }
                    if s.break_all || s.overflow_wrap == OverflowWrap::Anywhere {
                        // It may break between any two letters: its widest
                        // letter is as narrow as it gets (each as wide as
                        // the word's average, as measuring each costs more).
                        // An ASCII word's letters are its bytes, which needn't
                        // be counted: that cost every word of a break-word
                        // email (all of Postmark's) 3-4% of its first layout.
                        let n = if text.is_ascii() { text.len() } else { text.chars().count() }.max(1) as f32;
                        min = min.max(word + width / n);
                        word = 0.0;
                        continue;
                    }
                    word += width;
                }
                Piece::Space { node, width, .. } => {
                    line += width;
                    if self.can_wrap(*node) {
                        min = min.max(word);
                        word = 0.0;
                    } else {
                        word += width;
                    }
                }
                Piece::Open { width, .. } | Piece::Close { width, .. } => {
                    word += width;
                    line += width;
                }
                Piece::Atomic { width, .. } => {
                    min = min.max(word);
                    word = *width;
                    line += width;
                    min = min.max(word);
                    word = 0.0;
                }
                Piece::Break => {
                    min = min.max(word);
                    max = max.max(line);
                    word = 0.0;
                    line = 0.0;
                }
            }
        }
        (min.max(word), max.max(line))
    }

    /// What a block child adds to its parent's intrinsic widths: its own,
    /// with its padding, border and fixed margins, or its fixed width.
    fn contribution(&mut self, id: NodeId) -> (f32, f32) {
        let s = self.style(id);
        let edges = px(s.padding[1], 0.0)
            + px(s.padding[3], 0.0)
            + s.border[1].used_width()
            + s.border[3].used_width()
            + px(s.margin[1], 0.0).max(0.0)
            + px(s.margin[3], 0.0).max(0.0);
        if let Length::Px(w) = s.width {
            let min = if self.display(id) == Display::Table { self.intrinsic_of(id).0.max(w) } else { w };
            return (min + edges, min.max(w) + edges);
        }
        let (min, max) = match &self.node(id).kind {
            Kind::Image(img) => {
                let img = img.clone();
                let (w, _) = self.image_box(id, &img, 0.0);
                (w, w)
            }
            _ => self.intrinsic_of(id),
        };
        let mut v = (min + edges, max + edges);
        if let Length::Px(m) = s.max_width {
            v.1 = v.1.min(m + edges).max(v.0);
        }
        v
    }

    // ---- Tables ----

    fn spacing(&self, table: NodeId) -> f32 {
        let s = self.style(table);
        if s.border_collapse { 0.0 } else { s.border_spacing }
    }

    /// The width an auto-width table takes: its content's preferred width,
    /// within what's available, never less than its content's minimum.
    fn table_auto_width(&mut self, id: NodeId, avail: f32) -> f32 {
        let s = self.style(id);
        let pb = self.h_padding_border(s, avail);
        let (min, max) = self.intrinsic_of(id);
        (max + pb).min(avail).max(min + pb)
    }

    fn table(&mut self, id: NodeId, x: f32, y: f32, w: f32, opacity: f32) -> Laid {
        let kids = self.shown_children(id);
        self.table_from(id, &kids, x, y, w, opacity)
    }

    /// Lays out a table whose rows come from `parts` (its children, or the
    /// orphan table parts of an anonymous table) with its border box at
    /// (`x`, `y`), `w` wide.
    fn table_from(&mut self, id: NodeId, parts: &[NodeId], x: f32, y: f32, w: f32, opacity: f32) -> Laid {
        if !self.spend() {
            return Laid::default();
        }
        self.pass((id, parts.first().copied().unwrap_or(NodeId::MAX)));
        let outermost = !std::mem::replace(&mut self.in_table, true);
        let span = if outermost { tracing::info_span!("layout.tables") } else { tracing::Span::none() };
        let laid = span.in_scope(|| self.table_within(id, parts, x, y, w, opacity));
        self.in_table = !outermost;
        laid
    }

    fn table_within(&mut self, id: NodeId, parts: &[NodeId], x: f32, y: f32, w: f32, opacity: f32) -> Laid {
        let anonymous = self.display(id) != Display::Table;
        let s = self.style(id);
        let (b, pad) = if anonymous {
            ([0.0; 4], [0.0; 4])
        } else {
            (s.border.map(|b| b.used_width()), s.padding.map(|p| px(p, w)))
        };
        let spacing = if anonymous { 0.0 } else { self.spacing(id) };
        if !anonymous && let Some(a) = &self.node(id).anchor {
            self.sink.anchors.push((a.clone(), y));
        }
        let key = (id, parts.first().copied().unwrap_or(NodeId::MAX));
        let shape = self.table_shape(id, parts);
        let grid = &shape.grid;
        // The table's own paints go first, filled in once its height is known.
        let paint_start = self.sink.paints.len();
        let table_n = if anonymous { 0 } else { self.reserve_box_paints(Some(id), s) };
        let inner_x = x + b[3] + pad[3];
        let inner_w = (w - b[1] - b[3] - pad[1] - pad[3]).max(0.0);
        let mut cursor = y + b[0] + pad[0];
        // Captions go above, as wide as the table.
        for &c in &grid.captions {
            let laid = self.block_box(c, inner_x, cursor, inner_w, opacity);
            cursor += laid.height;
        }
        let widths = self.column_widths(key, &shape, inner_w - spacing * (grid.ncols as f32 + 1.0));
        let col_x: Vec<f32> = {
            let mut xs = Vec::with_capacity(grid.ncols + 1);
            let mut at = inner_x + spacing;
            for w in &widths {
                xs.push(at);
                at += w + spacing;
            }
            xs.push(at);
            xs
        };
        // Row backgrounds, then each cell's box and content. Each cell is
        // laid out where it ends up in the lists, at (0, 0), to learn its
        // height, then moved into place: places are held for the boxes'
        // paints, so nothing laid out needs copying.
        let row_bg: Vec<Option<usize>> = grid
            .rows
            .iter()
            .map(|r| {
                let rs = self.style(r.node?);
                (rs.visible && !rs.background.is_transparent()).then(|| {
                    self.sink.paints.push(Paint::EndClip);
                    self.sink.paints.len() - 1
                })
            })
            .collect();
        let mut laid_cells: Vec<(usize, &Slot, Held, f32, Laid)> = Vec::new();
        let mut nrows = grid.rows.len();
        let mut row_h: Vec<f32> =
            grid.rows.iter().map(|r| r.node.map_or(0.0, |n| px(self.style(n).height, 0.0))).collect();
        // Each row's top, as far as is known before the rows below it: no
        // lower than it ends up (a cell over several rows only makes them
        // taller), so a cell's content can stop where the page's does.
        let until = self.until;
        let mut row_top = cursor + spacing;
        for (ri, row) in grid.rows.iter().enumerate() {
            if row_top > until {
                self.cuts += 1;
                nrows = ri;
                break;
            }
            self.until = until - row_top;
            for slot in &row.cells {
                let cw = widths[slot.col..slot.col + slot.colspan].iter().sum::<f32>()
                    + spacing * (slot.colspan as f32 - 1.0);
                let under_at = self.sink.paints.len();
                let under_n = slot.node.map_or(0, |n| self.reserve_box_paints(Some(n), self.style(n)));
                let from = self.sink.mark();
                let laid = self.cell(slot, cw, opacity);
                let to = self.sink.mark();
                if slot.rowspan == 1 {
                    row_h[ri] = row_h[ri].max(self.cell_height(slot, cw, &laid));
                }
                laid_cells.push((ri, slot, Held { under_at, under_n, from, to }, cw, laid));
            }
            row_top += row_h[ri] + spacing;
        }
        self.until = until;
        // Rows left out have no background.
        for i in row_bg[nrows..].iter().flatten() {
            self.sink.paints[*i] =
                Paint::Fill { rect: Rect::default(), color: Rgba::TRANSPARENT, radius: 0.0 };
        }
        row_h.truncate(nrows);
        // Cells over several rows stretch the last row they cover if need be.
        for (ri, slot, _, cw, laid) in &laid_cells {
            if slot.rowspan > 1 {
                let end = (ri + slot.rowspan).min(nrows);
                let have: f32 = row_h[*ri..end].iter().sum::<f32>() + spacing * (end - ri - 1) as f32;
                let need = self.cell_height(slot, *cw, laid);
                if need > have {
                    row_h[end - 1] += need - have;
                }
            }
        }
        let mut row_y = Vec::with_capacity(nrows + 1);
        let mut at = cursor + spacing;
        for h in &row_h {
            row_y.push(at);
            at += h + spacing;
        }
        row_y.push(at);
        let grid_bottom = if nrows == 0 { cursor } else { at };
        let table_right = col_x[grid.ncols] - spacing;
        for (ri, row) in grid.rows.iter().enumerate().take(nrows) {
            if let Some(n) = row.node {
                let rs = self.style(n);
                let rect = Rect {
                    x: inner_x + spacing,
                    y: row_y[ri],
                    // A row of no cells (no columns) is no width, not minus a gap.
                    w: (table_right - inner_x - spacing).max(0.0),
                    h: row_h[ri],
                };
                self.sink.boxes.push((n, rect, true));
                if let Some(i) = row_bg[ri] {
                    self.sink.paints[i] =
                        Paint::Fill { rect, color: faded(rs.background, opacity), radius: 0.0 };
                }
            }
        }
        let mut first_baseline = None;
        for (ri, slot, Held { under_at, under_n, from, to }, cw, laid) in laid_cells {
            let end = (ri + slot.rowspan).min(nrows);
            // Its rows and the gaps between them, summed rather than the
            // difference of two edges, which rounding can make less than
            // nothing beside a huge cellspacing (#559).
            let h = row_h[ri..end].iter().sum::<f32>() + spacing * end.saturating_sub(ri + 1) as f32;
            let rect = Rect { x: col_x[slot.col], y: row_y[ri], w: cw, h };
            let valign = slot.node.map_or(VerticalAlign::Top, |n| self.style(n).vertical_align);
            let dy = match valign {
                VerticalAlign::Middle => (h - laid.height) / 2.0,
                VerticalAlign::Bottom => h - laid.height,
                _ => 0.0,
            }
            .max(0.0);
            if let Some(n) = slot.node {
                self.sink.boxes.push((n, rect, true));
                self.fill_box_paints(under_at, under_n, Some(n), self.style(n), rect, opacity);
            }
            if ri == 0 {
                first_baseline = first_baseline.or(laid.first_baseline.map(|b| b + rect.y + dy));
            }
            self.sink.offset_between(from, to, rect.x, rect.y + dy);
        }
        let height = grid_bottom - y + pad[2] + b[2];
        let height = if anonymous { height } else { height.max(px(s.height, 0.0)) };
        if !anonymous {
            let rect = Rect { x, y, w, h: height };
            self.sink.boxes.push((id, rect, true));
            self.fill_box_paints(paint_start, table_n, Some(id), s, rect, opacity);
        }
        Laid { height, first_baseline, last_baseline: None }
    }

    /// Lays out one cell's content at (0, 0), `w` wide (moved into place later).
    /// Laid out at that width last time, it's copied instead.
    fn cell(&mut self, slot: &Slot, w: f32, opacity: f32) -> Laid {
        let Some(n) = slot.node else {
            self.stats.boxes += 1;
            return self.content(slot.style_from, &slot.anon, None, 0.0, 0.0, w, opacity);
        };
        if self.cells.len() < self.doc.nodes.len() {
            self.cells.resize(self.doc.nodes.len(), None);
        }
        let seen = match &self.cells[n as usize] {
            Some(KeptCell::Laid(f)) => {
                let f = f.clone();
                if self.reusable(&f, w, opacity, true) {
                    self.stats.cells_reused += 1;
                    let s = &f.sink;
                    self.sink.paints.extend_from_slice(&s.paints);
                    self.sink.links.extend_from_slice(&s.links);
                    self.sink.anchors.extend_from_slice(&s.anchors);
                    self.sink.boxes.extend_from_slice(&s.boxes);
                    return f.laid;
                }
                false
            }
            Some(KeptCell::Seen { w: sw, opacity: so }) => *sw == w.to_bits() && *so == opacity.to_bits(),
            None => false,
        };
        if !seen {
            self.cells[n as usize] = Some(KeptCell::Seen { w: w.to_bits(), opacity: opacity.to_bits() });
            return self.cell_box(n, w, opacity);
        }
        let (laid, fragment) = self.fragment(w, opacity, true, |e| e.cell_box(n, w, opacity));
        match fragment {
            Some(f) => {
                self.cells[n as usize] = Some(KeptCell::Laid(Arc::new(f)));
            }
            None => {
                self.cells[n as usize] = None;
            }
        }
        laid
    }

    /// Lays out cell `n`'s content at (0, 0), `w` wide.
    fn cell_box(&mut self, n: NodeId, w: f32, opacity: f32) -> Laid {
        self.stats.boxes += 1;
        {
            {
                let s = self.style(n);
                let b = s.border.map(|b| b.used_width());
                let pad = s.padding.map(|p| px(p, w));
                let link = self.link_of(n).map(|l| (n, l));
                let kids = self.shown_children(n);
                let cw = (w - b[1] - b[3] - pad[1] - pad[3]).max(0.0);
                if let Some(a) = &self.node(n).anchor {
                    self.sink.anchors.push((a.clone(), 0.0));
                }
                let mut laid =
                    self.content(n, &kids, link, b[3] + pad[3], b[0] + pad[0], cw, opacity * s.opacity);
                // Its content's height: what `height` asks for (of its row)
                // is in [`Self::cell_height`], as `vertical-align` needs this.
                laid.height += b[0] + b[2] + pad[0] + pad[2];
                laid
            }
        }
    }

    /// The height a cell asks of its row: its content's, or its `height`
    /// (of its content box, as in a browser) with its padding and border.
    fn cell_height(&self, slot: &Slot, w: f32, laid: &Laid) -> f32 {
        let Some(n) = slot.node else { return laid.height };
        let s = self.style(n);
        match s.height {
            Length::Px(h) => {
                // Collapsed borders are shared with the next cell's: half each.
                let share = if s.border_collapse { 0.5 } else { 1.0 };
                let edges = px(s.padding[0], w)
                    + px(s.padding[2], w)
                    + (s.border[0].used_width() + s.border[2].used_width()) * share;
                laid.height.max(h + edges)
            }
            _ => laid.height,
        }
    }

    /// A table's rows and cells placed on a grid of columns.
    fn grid(&self, table: NodeId, parts: &[NodeId]) -> Grid {
        let mut g = Grid { rows: Vec::new(), ncols: 0, captions: Vec::new(), cols: Vec::new() };
        let mut rows: Vec<(Option<NodeId>, Vec<NodeId>)> = Vec::new();
        let mut loose: Vec<NodeId> = Vec::new();
        let flush_loose = |loose: &mut Vec<NodeId>, rows: &mut Vec<(Option<NodeId>, Vec<NodeId>)>| {
            if !loose.is_empty() {
                rows.push((None, std::mem::take(loose)));
            }
        };
        for &p in parts {
            match self.display(p) {
                Display::TableCaption => g.captions.push(p),
                Display::TableColumn => {
                    let kids = self.shown_children(p);
                    if kids.is_empty() {
                        g.cols.push(p);
                    } else {
                        g.cols.extend(kids);
                    }
                }
                Display::TableRowGroup => {
                    flush_loose(&mut loose, &mut rows);
                    // Loose cells between rows share one anonymous row, as in CSS.
                    let mut loose_cells: Vec<NodeId> = Vec::new();
                    for r in self.shown_children(p) {
                        if self.display(r) == Display::TableRow {
                            flush_loose(&mut loose_cells, &mut rows);
                            rows.push((Some(r), self.shown_children(r)));
                        } else {
                            loose_cells.push(r);
                        }
                    }
                    flush_loose(&mut loose_cells, &mut rows);
                }
                Display::TableRow => {
                    flush_loose(&mut loose, &mut rows);
                    rows.push((Some(p), self.shown_children(p)));
                }
                _ => loose.push(p),
            }
        }
        flush_loose(&mut loose, &mut rows);
        const MAX_COLS: usize = 1000;
        let mut taken: Vec<usize> = Vec::new(); // rows left for each column, from rowspans above
        for (node, kids) in rows {
            let mut cells = Vec::new();
            let mut col = 0;
            let mut anon: Vec<NodeId> = Vec::new();
            let mut place = |slot_node: Option<NodeId>,
                             anon_kids: Vec<NodeId>,
                             colspan: usize,
                             rowspan: usize,
                             taken: &mut Vec<usize>,
                             col: &mut usize| {
                while *col < taken.len() && taken[*col] > 0 {
                    *col += 1;
                }
                if *col >= MAX_COLS {
                    return;
                }
                let colspan = colspan.min(MAX_COLS - *col);
                if taken.len() < *col + colspan {
                    taken.resize(*col + colspan, 0);
                }
                for t in &mut taken[*col..*col + colspan] {
                    *t = rowspan;
                }
                cells.push(Slot {
                    node: slot_node,
                    anon: anon_kids,
                    style_from: node.unwrap_or(table),
                    col: *col,
                    colspan,
                    rowspan,
                });
                *col += colspan;
            };
            for k in kids {
                // Anything shown as a cell gets a cell of its own, a `<td>` or
                // not (`<span style="display: table-cell">`). Wrapped in an
                // anonymous cell instead, its content would be itself, which
                // makes the same anonymous table again, without end.
                if self.display(k) == Display::TableCell {
                    let (colspan, rowspan) = match self.node(k).kind {
                        Kind::Cell { colspan, rowspan } => (colspan as usize, rowspan as usize),
                        _ => (1, 1),
                    };
                    if !anon.is_empty() {
                        place(None, std::mem::take(&mut anon), 1, 1, &mut taken, &mut col);
                    }
                    place(Some(k), Vec::new(), colspan, rowspan, &mut taken, &mut col);
                } else {
                    anon.push(k);
                }
            }
            if !anon.is_empty() {
                place(None, anon, 1, 1, &mut taken, &mut col);
            }
            g.ncols = g.ncols.max(col).max(taken.len());
            for t in &mut taken {
                *t = t.saturating_sub(1);
            }
            g.rows.push(Row { node, cells });
        }
        let n = g.rows.len();
        // Rowspans can't reach past the last row.
        for (ri, row) in g.rows.iter_mut().enumerate() {
            for c in &mut row.cells {
                c.rowspan = c.rowspan.min(n - ri).max(1);
            }
        }
        g
    }

    /// Each column's (min, max) widths, and fixed and percentage widths.
    fn columns(&mut self, grid: &Grid, table: NodeId) -> Columns {
        self.spend();
        let n = grid.ncols;
        let mut min = vec![0.0f32; n];
        let mut max = vec![0.0f32; n];
        let mut fixed: Vec<Option<f32>> = vec![None; n];
        let mut pct: Vec<Option<f32>> = vec![None; n];
        let spacing = self.spacing(table);
        // <col width>.
        let mut c = 0;
        for &col in &grid.cols {
            let span = match self.node(col).kind {
                Kind::Column { span } => span as usize,
                _ => 1,
            };
            for i in c..(c + span).min(n) {
                match self.style(col).width {
                    Length::Px(p) => fixed[i] = Some(p),
                    Length::Percent(p) => pct[i] = Some(p),
                    Length::Auto => {}
                }
            }
            c += span;
        }
        let mut multi = Vec::new();
        for row in &grid.rows {
            for slot in &row.cells {
                let (cmin, cmax, cw) = self.cell_intrinsic(slot);
                if slot.colspan == 1 {
                    let i = slot.col;
                    min[i] = min[i].max(cmin);
                    max[i] = max[i].max(cmax);
                    match cw {
                        Length::Px(p) => fixed[i] = Some(fixed[i].map_or(p, |f| f.max(p))),
                        Length::Percent(p) => pct[i] = Some(pct[i].map_or(p, |f| f.max(p))),
                        Length::Auto => {}
                    }
                } else {
                    multi.push((slot.col, slot.colspan, cmin, cmax));
                }
            }
        }
        multi.sort_by_key(|m| m.1);
        for (col, span, cmin, cmax) in multi {
            let range = col..(col + span).min(n);
            let gaps = spacing * (span as f32 - 1.0);
            // Extra width goes to the columns that want more already.
            let weights: Vec<f32> = range.clone().map(|i| max[i]).collect();
            let total: f32 = weights.iter().sum();
            for (want, have) in [(cmin, &mut min), (cmax, &mut max)] {
                let sum: f32 = have[range.clone()].iter().sum::<f32>() + gaps;
                if want > sum {
                    let extra = want - sum;
                    for (k, i) in range.clone().enumerate() {
                        have[i] += if total > 0.0 { extra * weights[k] / total } else { extra / span as f32 };
                    }
                }
            }
        }
        for i in 0..n {
            if let Some(f) = fixed[i] {
                max[i] = f.max(min[i]);
            }
            max[i] = max[i].max(min[i]);
        }
        Columns { min, max, fixed, pct }
    }

    /// A cell's (min, max) border-box widths and its `width`.
    fn cell_intrinsic(&mut self, slot: &Slot) -> (f32, f32, Length) {
        match slot.node {
            Some(n) => {
                let s = self.style(n);
                let edges = px(s.padding[1], 0.0)
                    + px(s.padding[3], 0.0)
                    + s.border[1].used_width()
                    + s.border[3].used_width();
                let (min, max) = self.intrinsic_of(n);
                let w = match s.width {
                    Length::Px(p) => Length::Px(p + edges),
                    l => l,
                };
                (min + edges, max + edges, w)
            }
            None => {
                let (min, max) = self.content_intrinsic(&slot.anon);
                (min, max, Length::Auto)
            }
        }
    }

    /// Shares `avail` among the columns, as browsers' automatic table layout does.
    /// Shares `avail` among the columns: as last time, if that was at the same width.
    fn column_widths(&mut self, key: TableKey, shape: &TableShape, avail: f32) -> Vec<f32> {
        let avail = avail.max(0.0);
        if let Some((bits, w)) = self.tables.widths.get(&key)
            && *bits == avail.to_bits()
        {
            return w.clone();
        }
        let w = share_columns(&shape.columns, shape.grid.ncols, avail);
        self.tables.widths.insert(key, (avail.to_bits(), w.clone()));
        w
    }

    /// Counts a pass over table `key`.
    fn pass(&mut self, key: TableKey) {
        self.stats.table_passes += 1;
        let n = self.passes.entry(key).or_default();
        *n += 1;
        self.stats.most_table_passes = self.stats.most_table_passes.max(*n);
    }

    /// Table `id`'s grid of `parts` and its columns, worked out once a band
    /// (that's a pass over it, counted).
    fn table_shape(&mut self, id: NodeId, parts: &[NodeId]) -> Arc<TableShape> {
        let key = (id, parts.first().copied().unwrap_or(NodeId::MAX));
        if let Some(t) = self.tables.shapes.get(&key) {
            return t.clone();
        }
        self.pass(key);
        let grid = self.grid(id, parts);
        let columns = self.columns(&grid, id);
        let shape = Arc::new(TableShape { grid, columns });
        self.tables.shapes.insert(key, shape.clone());
        shape
    }
}

/// Shares `avail` among `n` columns, as browsers' automatic table layout does.
fn share_columns(columns: &Columns, n: usize, avail: f32) -> Vec<f32> {
    let Columns { min, max, fixed, pct } = columns;
    {
        let mut w: Vec<f32> = (0..n)
            .map(|i| match (pct[i], fixed[i]) {
                (Some(p), _) => (p / 100.0 * avail).max(min[i]),
                (None, Some(f)) => f.max(min[i]),
                _ => max[i],
            })
            .collect();
        let sum: f32 = w.iter().sum();
        if sum < avail {
            let extra = avail - sum;
            let auto: Vec<usize> = (0..n).filter(|&i| pct[i].is_none() && fixed[i].is_none()).collect();
            let grow: Vec<usize> = if auto.is_empty() { (0..n).collect() } else { auto };
            let total: f32 = grow
                .iter()
                .map(|&i| if pct[i].is_some() || fixed[i].is_some() { w[i] } else { max[i] })
                .sum();
            for &i in &grow {
                let weight = if pct[i].is_some() || fixed[i].is_some() { w[i] } else { max[i] };
                w[i] += if total > 0.0 { extra * weight / total } else { extra / grow.len() as f32 };
            }
        } else if sum > avail {
            // Shrink toward the minimums: automatic columns first, then the others.
            let mut over = sum - avail;
            for pass in 0..2 {
                let which: Vec<usize> =
                    (0..n).filter(|&i| (pass == 0) == (pct[i].is_none() && fixed[i].is_none())).collect();
                let room: f32 = which.iter().map(|&i| w[i] - min[i]).sum();
                if room <= 0.0 {
                    continue;
                }
                let take = over.min(room);
                for &i in &which {
                    // Rounding can take a hair more than a column has to
                    // give, leaving it below its minimum: below nothing, for
                    // an empty one (#730).
                    w[i] = (w[i] - take * (w[i] - min[i]) / room).max(min[i]);
                }
                over -= take;
                if over <= 0.0 {
                    break;
                }
            }
        }
        w
    }
}

/// A table's columns: content widths, and widths the markup asks for.
#[derive(Debug)]
struct Columns {
    min: Vec<f32>,
    max: Vec<f32>,
    fixed: Vec<Option<f32>>,
    pct: Vec<Option<f32>>,
}

#[derive(Debug)]
struct Grid {
    rows: Vec<Row>,
    ncols: usize,
    captions: Vec<NodeId>,
    cols: Vec<NodeId>,
}

#[derive(Debug)]
struct Row {
    node: Option<NodeId>,
    cells: Vec<Slot>,
}

#[derive(Debug)]
struct Slot {
    /// The cell, or `None` for an anonymous cell around `anon`.
    node: Option<NodeId>,
    anon: Vec<NodeId>,
    /// Whose style an anonymous cell's content flows in.
    style_from: NodeId,
    col: usize,
    colspan: usize,
    rowspan: usize,
}

/// Fades paints laid out at full opacity.
fn fade_all(paints: &mut [Paint], opacity: f32) {
    for p in paints {
        match p {
            Paint::Fill { color, .. } | Paint::Line { color, .. } | Paint::Text { color, .. } => {
                *color = faded(*color, opacity)
            }
            Paint::Border { colors, .. } => *colors = colors.map(|c| faded(c, opacity)),
            Paint::Image { opacity: o, .. } | Paint::Background { opacity: o, .. } => *o *= opacity,
            Paint::Clip { .. } | Paint::EndClip => {}
        }
    }
}

fn alpha(mut n: usize) -> String {
    let mut s = Vec::new();
    while n > 0 {
        n -= 1;
        s.push((b'a' + (n % 26) as u8) as char);
        n /= 26;
    }
    s.iter().rev().collect()
}

fn roman(mut n: usize) -> String {
    if n == 0 || n >= 4000 {
        return n.to_string();
    }
    let mut s = String::new();
    for (v, r) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

/// A box's (`min-height`, `max-height`) content heights. Lengths only: a
/// percentage of a containing block whose height is its content's is no
/// limit, as in a browser.
fn height_limits(s: &Style) -> (f32, f32) {
    let lo = match s.min_height {
        Length::Px(p) => p,
        _ => 0.0,
    };
    let hi = match s.max_height {
        Length::Px(p) => p,
        _ => f32::INFINITY,
    };
    (lo, hi)
}

/// A picture's height for each unit of its width, from its own size
/// (`natural`) once it's here, or else its width and height attributes.
fn ratio_of(natural: Option<(f32, f32)>, img: &Image) -> Option<f32> {
    natural.filter(|n| n.0 > 0.0 && n.1 > 0.0).map(|n| n.1 / n.0).or(match (img.width, img.height) {
        (Some(w), Some(h)) if w > 0 => Some(h as f32 / w as f32),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    /// The quick levels (see `simple_levels`) are the whole algorithm's,
    /// wherever they're used, for text built from letters of both
    /// directions, spaces, punctuation, marks, brackets and digits.
    #[test]
    fn right_to_left_text_is_found_by_its_bytes() {
        let rtl = |c: char| {
            matches!(c,
                '\u{590}'..='\u{8FF}'
                | '\u{FB1D}'..='\u{FDFF}'
                | '\u{FE70}'..='\u{FEFF}'
                | '\u{10800}'..='\u{10FFF}'
                | '\u{1E800}'..='\u{1EFFF}'
                | '\u{200F}' | '\u{202B}' | '\u{202E}' | '\u{2067}')
        };
        for c in (0..=0x10FFFu32).filter_map(char::from_u32) {
            // Alone, among other text, and across a 32-byte chunk's end.
            let across = format!("{}\u{201C}{c}", "a".repeat(30));
            for text in [format!("{c}"), format!("ab {c} cd"), format!("\u{201C}{c}"), across] {
                assert_eq!(super::has_rtl(&text), rtl(c), "{c:?} in {text:?}");
            }
        }
    }

    #[test]
    fn simple_bidi_levels_are_the_full_algorithms() {
        use super::{EDGE, Quick};
        let alphabet = [
            'a', 'b', 'א', 'ב', 'ا', 'ب', ' ', ' ', ' ', '.', ',', '!', '-', '+', '%', '\u{300}', '(', ')',
            '1', '2', '٣', '\u{FFFC}', '"', '\u{AD}',
        ];
        // Levels by byte where the quick way covers `text`, each character's
        // at its first byte.
        let quick = |text: &str, rtl: bool| -> Option<Vec<u8>> {
            let mut out = vec![EDGE; text.len()];
            let mut q = Quick::new(rtl);
            text.char_indices().all(|(i, c)| q.push(i, c, &mut out)).then(|| {
                q.finish(&mut out);
                out
            })
        };
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut covered = 0;
        for _ in 0..20_000 {
            let mut text = String::new();
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            for _ in 0..(seed % 16) {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                text.push(alphabet[(seed >> 33) as usize % alphabet.len()]);
            }
            for rtl in [false, true] {
                if let Some(out) = quick(&text, rtl) {
                    covered += 1;
                    let level = if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
                    let info = unicode_bidi::ParagraphBidiInfo::new(&text, Some(level));
                    for (i, _) in text.char_indices() {
                        assert_eq!(out[i], info.levels[i].number(), "{text:?} rtl {rtl} at {i}");
                    }
                }
            }
        }
        assert!(covered > 10_000, "the quick way covers most text: {covered}");
        // Text like most mail's takes it, numbers and all.
        for (text, rtl) in
            [("مرحبا بكم من فريقنا 0", true), ("abc 12 שלום עולם!", false), ("שלום, world.", true)]
        {
            assert!(quick(text, rtl).is_some(), "{text}");
        }
        // The classes it knows without the table are the table's.
        for c in ('\0'..='\u{7F}').chain('\u{5D0}'..='\u{5EA}').chain('\u{620}'..='\u{64A}') {
            assert_eq!(super::class_of(c), unicode_bidi::bidi_class(c), "{c:?}");
        }
    }

    use super::*;

    #[test]
    fn list_counters() {
        assert_eq!(alpha(1), "a");
        assert_eq!(alpha(27), "aa");
        assert_eq!(roman(14), "xiv");
        assert_eq!(roman(1999), "mcmxcix");
    }

    #[test]
    fn shrinking_columns_leaves_none_below_its_minimum() {
        // Fuzzing found rounding take a hair more than an empty column had,
        // leaving it a little less than no width (#730).
        let columns = Columns {
            min: vec![0.0, 0.0, 30.0],
            max: vec![0.0, 0.0, 30.0],
            fixed: vec![None; 3],
            pct: vec![Some(40.0), Some(40.0), None],
        };
        for avail in (0..2000).map(|i| i as f32 * 0.37) {
            let w = share_columns(&columns, 3, avail);
            for (i, w) in w.iter().enumerate() {
                assert!(*w >= columns.min[i], "column {i} {w} at {avail}");
            }
        }
    }

    #[test]
    fn margins_collapse_as_css_does() {
        assert_eq!(collapse(10.0, 20.0), 20.0);
        assert_eq!(collapse(-5.0, 20.0), 15.0);
        assert_eq!(collapse(-5.0, -8.0), -8.0);
    }
}
