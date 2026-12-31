//! The `html` node: a simple HTML tree (the `simplehtml` crate's [`Doc`], as an
//! app's sandboxed worker made it from an email or help page) laid out with the
//! compositor's fonts and drawn as quads and runs of text.
//!
//! The scene parses a node's `doc` prop once, when it's set ([`parse`]). Layout
//! lays it out at the width the node gets ([`lay_out`], kept for the widths
//! last asked for), turning the tree's paints into what the renderer draws, in
//! the node's own coordinates. Drawing ([`draw`]) only offsets them to where
//! the node is and leaves out what's clipped away, so scrolling a long message
//! measures nothing.

use std::sync::Arc;

use glyphon::cosmic_text::{Ellipsize, Hinting, ShapeBuffer};
use glyphon::{Buffer, FontSystem, LayoutLine, Metrics, ShapeLine, Shaping, Wrap};
use protocol::{NodeId, Props};
use rustc_hash::FxHashMap;
use serde_json::Value;
use simplehtml::layout::{self as hl, Corners, GradientShape as HlShape, Measure, Paint};
use simplehtml::style::{BorderStyle, Family};
use simplehtml::{Doc, Limits, Profile};

use crate::scene::{
    Align, ColorStop, Dash, Extent, Gradient, GradientShape, ImageItem, Inset, Layer, Length, QuadItem, Rect,
    Rgba, StopAt, TextItem,
};
use crate::style::{Font, Style};

/// A node's `doc` prop as a tree, if it is one and within the limits, taken
/// as untrusted whatever it says ([`parse_as`]).
pub fn parse(value: Value) -> Result<Arc<Doc>, String> {
    parse_as(value, Profile::Untrusted)
}

/// [`parse`], keeping what the tree says it is only if that's what the node
/// `asked` for: a first-party page (its `firstParty` prop) or a web page (its
/// `webPage`). What made the tree can't choose: a mail worker's tree that says
/// it's either, in Mail's node, is taken as untrusted, and held to the
/// untrusted limits.
pub fn parse_as(value: Value, asked: Profile) -> Result<Arc<Doc>, String> {
    check_as(serde_json::from_value(value).map_err(|e| format!("html: {e}"))?, asked)
}

/// [`parse_as`] for a tree that's been read already.
pub fn check_as(mut doc: Doc, asked: Profile) -> Result<Arc<Doc>, String> {
    if doc.version != simplehtml::VERSION {
        return Err(format!("html: version {} (this compositor reads {})", doc.version, simplehtml::VERSION));
    }
    if doc.profile != asked {
        doc.demote();
    }
    doc.validate(&Limits::of(doc.profile)).map_err(|e| format!("html: {e}"))?;
    Ok(Arc::new(doc))
}

/// The version of the html node's embedding API this compositor provides
/// (docs/html-embedding.md). An app's SDK sends the one it was written for
/// as the node's `api` prop; a page for a newer one is shown as its text
/// ([`plain_page`]), as what it relies on may not be here. Adding props or
/// callbacks keeps the version; anything an app could notice breaking bumps it.
pub const API: u64 = 1;

/// Whether an html node's `api` prop asks for more than [`API`]. A node
/// without one is taken as written for version 1.
pub fn newer_api(api: Option<&Value>) -> Option<u64> {
    api.and_then(Value::as_u64).filter(|&v| v > API)
}

/// How big an html node's text is, as a share of its own size (`textScale`).
pub fn text_scale(p: &Props) -> f32 {
    p.get("textScale").and_then(Value::as_f64).map_or(1.0, |s| s.clamp(0.5, 3.0) as f32)
}

/// One thing a laid-out document draws, in the node's coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Quad {
        rect: Rect,
        color: Rgba,
        border_color: Rgba,
        border_width: f32,
        radius: f32,
        /// Which corners are square whatever the radius ([`QuadItem::square`]).
        square: u8,
        /// Each corner's radii, where `radius` and `square` can't say them
        /// ([`QuadItem::corners`]).
        exact: Exact,
        /// Its border in dashes or dots ([`QuadItem::dash`]).
        dash: Dash,
    },
    /// A run of text on one line: `rect` is its line box, top left where the
    /// renderer starts the line.
    Text {
        rect: Rect,
        text: String,
        font: Font,
        color: Rgba,
    },
    /// A picture the page names by `cid:`, a relative path or a web URL (in
    /// lower case): drawn from the blob the node's `images` gives for it once
    /// that's decoded, a box till then. The node never fetches anything: a web
    /// picture shows only if the app's service fetched it and gave its blob.
    Image {
        rect: Rect,
        cid: String,
        /// Its corners' radius (one for all, as the image shader rounds).
        radius: f32,
        /// The part of the picture drawn over `rect` ([`ImageItem::uv`]).
        uv: Rect,
        /// For a mask's picture (an icon): the colour drawn, as opaque at
        /// each point as the picture is there, in place of its own colours.
        tint: Option<Rgba>,
    },
    /// A box's shadow (`box-shadow`, first-party pages): `rect` is all it
    /// covers, its blur CSS's blur radius (see [`shadow`]).
    Shadow {
        rect: Rect,
        color: Rgba,
        radius: f32,
        square: u8,
        exact: Exact,
        blur: f32,
        inset: Option<Inset>,
        /// For an outer shadow, where it never shows: under its box (its
        /// border box, in from each side by its largest corner radius), as
        /// CSS clips it. Left undrawn, so the shader doesn't shade pixels
        /// the box hides, and a translucent box doesn't show it.
        hole: Option<Rect>,
    },
    /// A box's gradient background (first-party pages), filling `rect`.
    Gradient {
        rect: Rect,
        radius: f32,
        square: u8,
        exact: Exact,
        gradient: Gradient,
    },
    /// What follows, to the matching `EndClip`, is cut to `rect`.
    Clip(Rect),
    EndClip,
}

/// A link's boxes, in the node's coordinates: `link` is its index in the
/// document's `links`, or `simplehtml::layout::TOGGLE` for a `<details>`'s
/// summary, or `simplehtml::layout::COMMAND` for a button with a command.
pub use simplehtml::layout::LinkArea as LinkBox;
/// A page's text without its layout, for copying, finding and a plain page.
pub use simplehtml::text::{Join, TextFlow, plain_text, text_of};

/// A document laid out at one width.
#[derive(Debug, Clone)]
pub struct Laid {
    pub doc: Arc<Doc>,
    pub width: f32,
    pub height: f32,
    pub background: Rgba,
    pub items: Vec<Item>,
    /// Which of the page's text nodes each text item is from, as (item index,
    /// node), in item order, so copied text can tell where blocks and line
    /// breaks are (see [`Laid::source`]). Kept apart from `items`, which each
    /// frame of a scroll draws.
    pub sources: Vec<(u32, simplehtml::NodeId)>,
    /// In document order, which is also Tab's.
    pub links: Vec<LinkBox>,
    pub anchors: Vec<(String, f32)>,
    /// Each laid-out node's border box, for the accessibility tree.
    pub boxes: rustc_hash::FxHashMap<simplehtml::NodeId, hl::Rect>,
    /// How far right anything it draws reaches, at its own size.
    pub wide: f32,
    /// Layout ran out of fuel and stopped: a note under the page says so.
    pub truncated: bool,
    /// Times layout reached its depth limit (see `simplehtml::layout::MAX_DEPTH`).
    pub cut_offs: u32,
    /// Laid out only down to a line, as while its window is being resized
    /// ([`lay_out_until`]): what's below is left out, and `height` is the
    /// page's when last laid out whole.
    pub partial: bool,
    /// The open modal dialogs and shown popovers, drawn over the rest
    /// (simplehtml's `Layout::top_layer`): a click outside a popover hides it.
    pub top_layer: Vec<hl::TopLayer>,
    /// Where the page's host elements' boxes are (simplehtml's
    /// `Layout::hosts`): the app's widgets for them are placed there.
    pub hosts: Vec<hl::HostBox>,
    /// The page in a dark theme's colours, made the first time it's drawn
    /// in one (a first-party page: see [`Laid::for_theme`]).
    pub dark: std::sync::OnceLock<Box<Laid>>,
}

impl Laid {
    /// What to draw for a page in a theme whose text is `style`'s, in a node
    /// with props `p`: a page that follows the theme ([`follows_theme`]) has
    /// its colours turned dark in a dark one ([`Laid::dark`]), as it was
    /// written for a light one. Pictures, and other pages from outside the
    /// app (mail), stay as they are. Chosen before [`draw`], which is the same
    /// for either.
    pub fn for_theme(&self, p: &Props, style: &Style) -> &Laid {
        if follows_theme(&self.doc, p) && is_light(style.color) { self.dark() } else { self }
    }

    /// [`Laid::dark`]: the page with its colours turned dark, keeping their
    /// hues. Pictures' boxes, drawn alike in either theme, stay.
    #[cold]
    fn dark(&self) -> &Laid {
        self.dark.get_or_init(|| {
            let items = self
                .items
                .iter()
                .map(|i| match i {
                    Item::Quad { rect, color, border_color, border_width, radius, square, exact, dash } => {
                        Item::Quad {
                            rect: *rect,
                            color: dark_fill(*color),
                            border_color: dark_fill(*border_color),
                            border_width: *border_width,
                            radius: *radius,
                            square: *square,
                            exact: *exact,
                            dash: *dash,
                        }
                    }
                    Item::Text { rect, text, font, color } => Item::Text {
                        rect: *rect,
                        text: text.clone(),
                        font: font.clone(),
                        color: dark_text(*color),
                    },
                    // A mask's colour is an icon's: turned as text is.
                    Item::Image { rect, cid, radius, uv, tint: Some(tint) } => Item::Image {
                        rect: *rect,
                        cid: cid.clone(),
                        radius: *radius,
                        uv: *uv,
                        tint: Some(dark_text(*tint)),
                    },
                    other => other.clone(),
                })
                .collect();
            Box::new(Laid {
                background: dark_fill(self.background),
                items,
                dark: Default::default(),
                ..self.clone()
            })
        })
    }

    /// The page's accessibility tree (see `simplehtml::a11y`), with bounds in
    /// the node's coordinates.
    pub fn accessibility(&self) -> Vec<simplehtml::a11y::A11yNode> {
        let layout = hl::Layout { width: self.width, boxes: self.boxes.clone(), ..hl::Layout::default() };
        simplehtml::a11y::tree(&self.doc, &layout)
    }

    /// The link (its index in `links`) under (`x`, `y`), in the node's
    /// coordinates: the innermost, which comes last, as a link inside a
    /// `<summary>` lies over the summary's row.
    pub fn link_at(&self, x: f32, y: f32) -> Option<usize> {
        hl::link_index_at(&self.links, x, y)
    }

    /// Link `i`'s address.
    pub fn href(&self, i: usize) -> Option<&str> {
        self.doc.href(self.links.get(i)?.link)
    }

    /// Where `#name` starts.
    pub fn anchor(&self, name: &str) -> Option<f32> {
        hl::anchor_in(&self.anchors, name)
    }

    /// The box round all of link `i`'s rectangles.
    pub fn link_bounds(&self, i: usize) -> Option<Rect> {
        self.links.get(i)?.bounds().map(rect)
    }
}

/// Most measured words kept; past it they're all let go.
const WIDTHS_MAX: usize = 32 * 1024;

/// How many threads measure a new page's words ([`Cache::measure_ahead`]):
/// three of the Pi 4's four cores, the compositor's own thread waiting.
pub const AHEAD_THREADS: usize = 3;

/// The fewest unmeasured words a new page measures ahead, on threads
/// ([`Cache::measure_ahead`]). On the Pi, starting the threads costs about
/// half a millisecond, more than measuring a few dozen words.
pub const AHEAD_LEAST: usize = 100;

/// Font systems for measuring words on threads ([`Cache::measure_ahead`]),
/// each shaping as the compositor's does, kept from page to page.
pub struct WordPool {
    fonts: Vec<FontSystem>,
}

impl WordPool {
    /// [`AHEAD_THREADS`] font systems like `fonts`.
    pub fn new(fonts: &FontSystem) -> WordPool {
        WordPool { fonts: (0..AHEAD_THREADS).map(|_| crate::fonts::like(fonts)).collect() }
    }
}

/// Measurements kept between layouts: words' widths, and where a line's
/// baseline sits below its top, by font.
#[derive(Default)]
pub struct Cache {
    /// By font, then word: looked up by `&str`, so a word already measured
    /// costs no allocation (a resize looks up every word of the page every frame).
    /// Hashed with FxHash: SipHash on every word was a tenth of a layout.
    widths: FxHashMap<FontKey, FxHashMap<String, f32>>,
    /// How many words `widths` holds, all fonts together.
    words: usize,
    baselines: FxHashMap<FontKey, f32>,
    /// What text of normal weight in our own font is drawn at, where that isn't 400
    /// ([`Font::regular`]). The widths are measured with it.
    regular: Option<u16>,
    families: FxHashMap<u8, Arc<[String]>>,
    /// Kept for measuring the next word: what shaping and laying out one
    /// line needs, made once rather than in a new `Buffer` for every word.
    shaper: Shaper,
}

/// One line shaped and laid out as [`line`]'s `Buffer` does it, with its
/// lists kept from word to word.
#[derive(Default)]
struct Shaper {
    shape: Option<ShapeLine>,
    scratch: ShapeBuffer,
    lines: Vec<LayoutLine>,
}

impl Shaper {
    /// `text`'s width set on one line in `font`: [`line`]'s widest run,
    /// for text with no line breaks in it.
    fn width(&mut self, fonts: &mut FontSystem, text: &str, font: &Font) -> f32 {
        let attrs = crate::fonts::attrs(fonts.db(), font);
        let list = crate::fonts::attrs_list(text, &attrs);
        // What Buffer::new and set_text set: the tab width, no width
        // limit and so no wrapping, no ellipsis, alignment or mono width.
        let shape = match &mut self.shape {
            Some(shape) => {
                shape.build(fonts, text, &list, Shaping::Advanced, 8);
                shape
            }
            None => self.shape.insert(ShapeLine::new(fonts, text, &list, Shaping::Advanced, 8)),
        };
        shape.layout_to_buffer(
            &mut self.scratch,
            font.size,
            None,
            Wrap::WordOrGlyph,
            Ellipsize::None,
            None,
            &mut self.lines,
            None,
            Hinting::default(),
        );
        self.lines.iter().map(|l| l.w).fold(0.0, f32::max)
    }
}

type FontKey = (u8, u32, u16, bool);

fn key(f: &hl::Font) -> FontKey {
    (f.family as u8, f.size.to_bits(), f.weight, f.italic)
}

impl Cache {
    /// Text of normal weight in our own font is drawn at `weight` from now on. Whether
    /// that's a change, after which every page wants laying out again.
    pub fn set_regular(&mut self, weight: u16) -> bool {
        let regular = Some(weight).filter(|w| *w != 400);
        if regular == self.regular {
            return false;
        }
        *self = Cache { regular, ..Cache::default() };
        true
    }

    fn font(&mut self, f: &hl::Font) -> Font {
        let families = self
            .families
            .entry(f.family as u8)
            .or_insert_with(|| {
                let names = crate::fonts::html_families(f.family);
                names.iter().map(|n| n.to_string()).collect::<Vec<_>>().into()
            })
            .clone();
        Font {
            families,
            size: f.size,
            weight: osfonts::html_weight(f),
            // A page's own fonts and weights are its own.
            regular: match self.regular {
                Some(w) if f.family == Family::Sans && f.weight == 400 => w,
                _ => 400,
            },
            italic: f.italic,
            icon_gap: None,
            letter_spacing: 0.0,
        }
    }

    fn width(&mut self, fonts: &mut FontSystem, text: &str, f: &hl::Font) -> f32 {
        if let Some(&w) = self.widths.get(&key(f)).and_then(|m| m.get(text)) {
            return w;
        }
        let font = self.font(f);
        let w = if text.contains(['\n', '\r']) {
            // More than one line: as the renderer lays it out.
            line(fonts, text, &font).layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
        } else {
            self.shaper.width(fonts, text, &font)
        };
        self.keep(text, f, w);
        w
    }

    /// Keeps `text`'s width in `f`, `w`.
    fn keep(&mut self, text: &str, f: &hl::Font, w: f32) {
        if self.words >= WIDTHS_MAX {
            self.widths.clear();
            self.words = 0;
        }
        if self.widths.entry(key(f)).or_default().insert(text.to_owned(), w).is_none() {
            self.words += 1;
        }
    }

    /// Whether it has `text`'s width in `f`.
    fn has(&self, text: &str, f: &hl::Font) -> bool {
        self.widths.get(&key(f)).is_some_and(|m| m.contains_key(text))
    }

    /// Measures the words a layout of `doc` for a view `view` wide asks for
    /// that this hasn't measured, on `pool`'s threads, so a new page's first
    /// layout finds them measured (#1038). On the Pi that halves a wordy
    /// email's first layout. Only for [`AHEAD_LEAST`] words or more:
    /// starting the threads costs more than measuring a few dozen. The pool
    /// is made the first time. How many words it measured.
    pub fn measure_ahead(
        &mut self,
        pool: &mut Option<WordPool>,
        fonts: &FontSystem,
        doc: &Doc,
        view: f32,
    ) -> usize {
        let words: Vec<(String, hl::Font)> =
            hl::words(doc, view).into_iter().filter(|(t, f)| !self.has(t, f)).collect();
        if words.len() < AHEAD_LEAST {
            return 0;
        }
        let pool = pool.get_or_insert_with(|| WordPool::new(fonts));
        let chunk = words.len().div_ceil(pool.fonts.len());
        // The threads send back only widths: the words kept are this
        // thread's own strings. Strings allocated on the threads and kept
        // here left the heap mixed, and every frame's allocations after
        // cost ~10% more (the scroll bench).
        let regular = self.regular;
        let widths: Vec<Option<Vec<f32>>> = std::thread::scope(|s| {
            let handles: Vec<_> = (pool.fonts.iter_mut())
                .zip(words.chunks(chunk))
                .map(|(fonts, part)| {
                    s.spawn(move || {
                        let mut cache = Cache { regular, ..Cache::default() };
                        part.iter().map(|(text, f)| cache.width(fonts, text, f)).collect::<Vec<f32>>()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().ok()).collect()
        });
        let mut measured = 0;
        for (part, widths) in words.chunks(chunk).zip(widths) {
            let Some(widths) = widths else { continue };
            for ((text, f), w) in part.iter().zip(widths) {
                self.keep(text, f, w);
                measured += 1;
            }
        }
        measured
    }

    /// Measures each of `words` (text and font, as layout asks for them)
    /// and keeps its width: for measuring a page's words before laying it
    /// out (see [`Cache::measure_ahead`]).
    pub fn measure_all(&mut self, fonts: &mut FontSystem, words: &[(String, hl::Font)]) {
        for (text, f) in words {
            self.width(fonts, text, f);
        }
    }

    /// Takes in the widths and baselines `other` measured.
    pub fn merge(&mut self, other: Cache) {
        for (font, widths) in other.widths {
            let mine = self.widths.entry(font).or_default();
            let before = mine.len();
            mine.extend(widths);
            self.words += mine.len() - before;
        }
        self.baselines.extend(other.baselines);
    }

    /// How far below a line's top the renderer puts its baseline.
    fn baseline(&mut self, fonts: &mut FontSystem, f: &hl::Font) -> f32 {
        if let Some(&b) = self.baselines.get(&key(f)) {
            return b;
        }
        let font = self.font(f);
        let buffer = line(fonts, "x", &font);
        let b = buffer.layout_runs().next().map_or(f.size, |r| r.line_y);
        self.baselines.insert(key(f), b);
        b
    }
}

/// `text` shaped on one line, with the renderer's metrics (line height 1.3 ×
/// size), as a text item draws it.
fn line(fonts: &mut FontSystem, text: &str, font: &Font) -> Buffer {
    let mut buffer = Buffer::new(fonts, Metrics::new(font.size, font.size * 1.3));
    let attrs = crate::fonts::attrs(fonts.db(), font);
    crate::fonts::set_text(&mut buffer, text, &attrs, None);
    buffer.set_size(None, None);
    buffer.shape_until_scroll(fonts, false);
    buffer
}

struct Measurer<'a> {
    fonts: &'a mut FontSystem,
    cache: &'a mut Cache,
}

impl Measure for Measurer<'_> {
    fn width(&mut self, text: &str, font: &hl::Font) -> f32 {
        self.cache.width(self.fonts, text, font)
    }

    fn normal_line_height(&mut self, font: &hl::Font) -> f32 {
        osfonts::html_line_height(self.fonts, font)
    }
}

/// Exact corners `s` times their size.
fn scale_exact(exact: &mut Exact, s: f32) {
    if let Some(c) = exact {
        *c = c.scaled(s);
    }
}

/// A quad's corners, each one's radii across and down ([`QuadItem::corners`]).
pub type Exact = Option<crate::scene::Radii>;

/// Corners as the GPU's quads round them: one radius, the largest of
/// them (as the app UI's `Style::round`), with the corners that have none
/// square; and, unless that says them exactly (every rounded corner the
/// same circle), each corner's radii, which the quad shader's full path
/// draws exactly (issue 1034).
fn round(c: &Corners) -> (f32, u8, Exact) {
    let mut square = 0;
    let mut radius: f32 = 0.0;
    for (i, [x, y]) in c.get().into_iter().enumerate() {
        if x > 0.0 && y > 0.0 {
            radius = radius.max(x.min(y));
        } else {
            square |= 1 << i;
        }
    }
    if radius <= 0.0 {
        return (0.0, 0, None);
    }
    let all = c.get();
    let circle = all.iter().all(|&[x, y]| (x <= 0.0 || y <= 0.0) || (x == radius && y == radius));
    if circle {
        return (radius, square, None);
    }
    // The largest radius either way: what's surely clear of every corner,
    // for occlusion.
    let largest = all.iter().flatten().fold(0.0_f32, |m, &r| m.max(r));
    (largest, square, Some(crate::scene::Radii::new(all)))
}

/// A picture placed at `rect` and cut to its box `clip`, as what of it falls
/// in the box, drawn over the box: so the image shader's radius rounds the
/// box's corners, not the picture's (which reach past the box when
/// `object-fit: cover` crops it). Corners round only when they're all the
/// same circle, as the shader has one radius and no square ones.
fn picture(rect: Rect, clip: Rect, radius: &Corners, cid: String) -> Item {
    let (r, square, exact) = round(radius);
    let radius = if square == 0 && exact.is_none() { r } else { 0.0 };
    let shown = rect.intersect(&clip);
    if shown.is_empty() || rect.w <= 0.0 || rect.h <= 0.0 || shown == rect {
        return Item::Image {
            rect,
            cid,
            radius: if shown == clip { radius } else { 0.0 },
            uv: Rect::UNIT,
            tint: None,
        };
    }
    let uv = Rect {
        x: (shown.x - rect.x) / rect.w,
        y: (shown.y - rect.y) / rect.h,
        w: shown.w / rect.w,
        h: shown.h / rect.h,
    };
    Item::Image { rect: shown, cid, radius: if shown == clip { radius } else { 0.0 }, uv, tint: None }
}

/// `r` but for `hole` (inside it), as up to four strips: across the top and
/// the bottom, and down each side between them.
fn around(r: Rect, hole: Rect) -> [Rect; 4] {
    let (right, bottom) = (r.x + r.w, r.y + r.h);
    let (h_right, h_bottom) = (hole.x + hole.w, hole.y + hole.h);
    [
        Rect { x: r.x, y: r.y, w: r.w, h: hole.y - r.y },
        Rect { x: r.x, y: h_bottom, w: r.w, h: bottom - h_bottom },
        Rect { x: r.x, y: hole.y, w: hole.x - r.x, h: hole.h },
        Rect { x: h_right, y: hole.y, w: right - h_right, h: hole.h },
    ]
}

/// `rect` filled with `color`, square, with no border.
fn solid(rect: Rect, color: Rgba) -> Item {
    Item::Quad {
        rect,
        color,
        border_color: Rgba::TRANSPARENT,
        border_width: 0.0,
        radius: 0.0,
        square: 0,
        exact: None,
        dash: Dash::Solid,
    }
}

/// A `<summary>`'s disclosure triangle for text `size` big on a baseline from
/// `x`, `y`: Chrome's, 0.66 em wide and centred a third of an em up. The
/// system's fonts don't have simplehtml's `▸` and `▾`, but Inter has larger
/// ones, drawn smaller.
fn triangle([x, y]: [f32; 2], size: f32, open: bool, color: Rgba) -> Item {
    // Where Inter's are, in ems: their left edge and their middle's height.
    let (text, left, middle) = if open { ("▼", 0.049, 0.341) } else { ("▶", 0.093, 0.364) };
    let em = size * 0.725;
    // A line's baseline in the renderer: Inter's ascent and descent (0.969 and
    // 0.242 em) centred in 1.3 em.
    let baseline = em * (0.65 + (0.969 - 0.242) / 2.0);
    let top = y - size * 0.33 + em * middle - baseline;
    let font = Font {
        families: std::sync::Arc::from([crate::fonts::UI_FAMILY.to_owned()]),
        size: em,
        ..Font::default()
    };
    Item::Text {
        rect: Rect { x: x - em * left, y: top, w: em * 2.0, h: (em * 1.3).ceil() },
        text: text.into(),
        font,
        color,
    }
}

/// Draws a border with round corners whose sides aren't all alike as one
/// shape, where quads can: one the colour of the fill it's on (a button padded
/// by its border), or one with sides missing (part of an inline box that goes
/// on over lines). Whether it did.
fn uneven_rounded(
    items: &mut Vec<Item>,
    r: Rect,
    widths: &[f32; 4],
    shown: &[bool; 4],
    colors: &[simplehtml::Rgba; 4],
    styles: &[BorderStyle; 4],
    radius: &Corners,
) -> bool {
    let Some(first) = (0..4).find(|&i| shown[i]) else { return false };
    let alike = (0..4).all(|i| !shown[i] || (colors[i] == colors[first] && styles[i] == BorderStyle::Solid));
    if !alike || radius.is_square() {
        return false;
    }
    let (radius_of, square, exact) = round(radius);
    let ink = rgba(colors[first]);
    // The fill behind it, of the same colour, has the whole shape.
    if colors[first].0[3] == 255
        && matches!(items.last(), Some(Item::Quad { rect, color, border_width, radius, square: s, exact: e, .. })
            if *rect == r && *color == ink && *border_width == 0.0
                && (*radius, *s, *e) == (radius_of, square, exact))
    {
        return true;
    }
    // Sides missing, the others as wide as each other: a whole border that
    // reaches past the missing ones, cut to the box. Corners there are square.
    let w = widths[first];
    // Each corner is between the side before it and its own.
    let open = |corner: usize| !shown[corner] || !shown[(corner + 3) % 4];
    let square_there = radius.get().iter().enumerate().all(|(i, &[x, y])| !open(i) || x <= 0.0 || y <= 0.0);
    if !(0..4).all(|i| !shown[i] || widths[i] == w) || !square_there {
        return false;
    }
    let past = |i: usize| if shown[i] { 0.0 } else { w + 1.0 };
    let [t, rt, b, l] = std::array::from_fn(past);
    items.push(Item::Clip(r));
    items.push(Item::Quad {
        rect: Rect { x: r.x - l, y: r.y - t, w: r.w + l + rt, h: r.h + t + b },
        color: Rgba::TRANSPARENT,
        border_color: ink,
        border_width: w,
        radius: radius_of,
        square,
        exact,
        dash: Dash::Solid,
    });
    items.push(Item::EndClip);
    true
}

/// One side's border in `style` along `rect`: one quad, dashed or dotted
/// along its longer side by the shader when the style is (see
/// [`QuadItem::dash`]), as simplehtml's CPU painter draws a side's bar.
fn styled_bar(items: &mut Vec<Item>, rect: Rect, color: Rgba, style: BorderStyle) {
    let mut item = solid(rect, color);
    if let Item::Quad { dash, .. } = &mut item {
        *dash = match style {
            BorderStyle::Dashed => Dash::Dashed,
            BorderStyle::Dotted => Dash::Dotted,
            _ => Dash::Solid,
        };
    }
    items.push(item);
}

/// A `box-shadow` as quads draw one (see [`Item::Shadow`]): an outer one
/// the box moved and grown by its spread, an inset one inside the padding
/// box `rect`. A quad's shadow edge fades by a smoothstep over `blur` either
/// side, which is CSS's Gaussian (its deviation half the blur radius) to
/// within a few percent when `blur` is CSS's blur radius itself.
fn shadow(
    rect: Rect,
    radius: &Corners,
    offset: [f32; 2],
    blur: f32,
    spread: f32,
    color: Rgba,
    inset: bool,
) -> Option<Item> {
    if color.0[3] == 0 {
        return None;
    }
    if inset {
        let (radius, square, exact) = round(radius);
        let inset = Some(Inset { dx: offset[0], dy: offset[1], spread });
        return (rect.w > 0.0 && rect.h > 0.0).then_some(Item::Shadow {
            rect,
            color,
            radius,
            square,
            exact,
            blur,
            inset,
            hole: None,
        });
    }
    let shape = Rect { x: rect.x + offset[0], y: rect.y + offset[1], ..rect }.expand(spread);
    let blur = blur.max(0.5);
    let most = radius.get().iter().flatten().fold(0.0f32, |m, &r| m.max(r));
    let hole = Some(rect.expand(-most)).filter(|h| h.w > 0.0 && h.h > 0.0);
    let (radius, square, exact) = round(&radius.grown(spread));
    (shape.w > 0.0 && shape.h > 0.0).then_some(Item::Shadow {
        rect: shape.expand(blur),
        color,
        radius,
        square,
        exact,
        blur,
        inset: None,
        hole,
    })
}

/// A gradient background (see [`Item::Gradient`]) as the quads' gradients
/// draw one, its geometry in fractions of `rect`, so it scales with the
/// page. A linear one is along CSS's line for its angle, through the box's
/// middle; layout may have moved its line to fit stops past its ends, so
/// each stop is put where it falls on that line.
fn gradient(
    rect: Rect,
    radius: &Corners,
    shape: HlShape,
    stops: &[(f32, simplehtml::Rgba)],
    repeating: bool,
) -> Option<Item> {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    let (shape, at): (GradientShape, Box<dyn Fn(f32) -> f32>) = match shape {
        HlShape::Linear { from, to } => {
            let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
            let long = (dx * dx + dy * dy).sqrt();
            if long.is_nan() || long <= 0.0 {
                return None;
            }
            let angle = dx.atan2(-dy).to_degrees();
            let (sin, cos) = angle.to_radians().sin_cos();
            let len = (rect.w * sin).abs() + (rect.h * cos).abs();
            if len.is_nan() || len <= 0.0 {
                return None;
            }
            // Where CSS's line for this angle starts.
            let start = [rect.x + rect.w / 2.0 - sin * len / 2.0, rect.y + rect.h / 2.0 + cos * len / 2.0];
            let along = move |t: f32| {
                let p = [from[0] + dx * t, from[1] + dy * t];
                ((p[0] - start[0]) * sin - (p[1] - start[1]) * cos) / len
            };
            (GradientShape::Linear { angle }, Box::new(along))
        }
        HlShape::Radial { center, radii } => {
            let c = [
                Length::fraction((center[0] - rect.x) / rect.w),
                Length::fraction((center[1] - rect.y) / rect.h),
            ];
            let size =
                Extent::Lengths(Length::fraction(radii[0] / rect.w), Length::fraction(radii[1] / rect.h));
            (GradientShape::Radial { circle: false, center: c, size }, Box::new(|t| t))
        }
    };
    let stops: Vec<ColorStop> =
        stops.iter().map(|&(t, c)| ColorStop::new(rgba(c), Some(StopAt::Fraction(at(t))))).collect();
    let gradient = Gradient::from_stops(&stops, shape)?.with_repeating(repeating);
    let (radius, square, exact) = round(radius);
    Some(Item::Gradient { rect, radius, square, exact, gradient })
}

fn rgba(c: simplehtml::Rgba) -> Rgba {
    Rgba(c.0)
}

fn rect(r: hl::Rect) -> Rect {
    Rect { x: r.x, y: r.y, w: r.w, h: r.h }
}

/// What images draw until they're loaded: a faint box.
const IMAGE_FILL: Rgba = Rgba([128, 128, 128, 24]);
const IMAGE_EDGE: Rgba = Rgba([128, 128, 128, 64]);
/// An image thinner than this, in CSS pixels, draws nothing until it's loaded:
/// it's a spacer, and a box would be only a line.
const SPACER: f32 = 3.0;

/// The box a large picture (one the node's `largeImages` offers to load)
/// takes while its own size isn't known.
pub const LARGE_BOX: (f32, f32) = (480.0, 270.0);
/// Its button's height, and its text's size.
const LARGE_BUTTON_H: f32 = 30.0;
const LARGE_BUTTON_TEXT: f32 = 13.0;
/// The bar under its words while it loads: how tall.
const LARGE_BAR_H: f32 = 6.0;

/// What the button on large picture `cid`'s box says, if the node's
/// `largeImages` offers to load it (any case).
pub fn large_label<'a>(p: &'a Props, cid: &str) -> Option<&'a str> {
    large(p, cid).map(|l| l.label)
}

/// A large picture as `largeImages` gives it: its URL as spelled there, what
/// its button says, and how far along loading it is (0 to 1), if it's loading.
struct Large<'a> {
    url: &'a str,
    label: &'a str,
    progress: Option<f32>,
}

/// Large picture `cid`, if `largeImages` offers it: a label, or
/// `{"label": …, "progress": 0.4}` while it loads.
fn large<'a>(p: &'a Props, cid: &str) -> Option<Large<'a>> {
    let large = p.get("largeImages")?.as_object()?;
    let (k, v) =
        large.get_key_value(cid).or_else(|| large.iter().find(|(k, _)| k.eq_ignore_ascii_case(cid)))?;
    let (label, progress) = match v {
        Value::String(s) => (s.as_str(), None),
        Value::Object(o) => (
            o.get("label")?.as_str()?,
            o.get("progress").and_then(Value::as_f64).map(|f| (f as f32).clamp(0.0, 1.0)),
        ),
        _ => return None,
    };
    Some(Large { url: k.as_str(), label, progress })
}

/// The button on a large picture's box at `r`, for a label `label` long:
/// centred, as wide as its text with room either side, within the box.
fn large_button(r: Rect, label: &str) -> Rect {
    let w = (label.chars().count() as f32 * LARGE_BUTTON_TEXT * 0.6 + 32.0).min(r.w - 16.0).max(0.0);
    let h = LARGE_BUTTON_H.min(r.h - 8.0).max(0.0);
    Rect { x: r.x + (r.w - w) / 2.0, y: r.y + (r.h - h) / 2.0, w, h }
}

impl Laid {
    /// The large picture (its URL as `largeImages` spells it) whose Load
    /// button is under (`x`, `y`), if it isn't shown yet.
    pub fn large_at(&self, p: &Props, x: f32, y: f32) -> Option<String> {
        self.items.iter().find_map(|item| match item {
            Item::Image { rect, cid, .. } if image_blob(p, cid).is_none() => {
                let l = large(p, cid)?;
                let b = large_button(*rect, l.label);
                (x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h).then(|| l.url.to_string())
            }
            _ => None,
        })
    }
}

/// Lay `doc` out for a view `width` wide with the compositor's fonts, shown
/// smaller to fit if it's wider. `sizes` gives the pictures' own sizes by
/// Content-ID, relative path or web URL (lower case), once they're decoded.
pub fn lay_out(
    doc: &Arc<Doc>,
    width: f32,
    sizes: &dyn Fn(&str) -> Option<(f32, f32)>,
    fonts: &mut FontSystem,
    cache: &mut Cache,
    intrinsics: &mut hl::Intrinsics,
) -> Laid {
    let at = fitting_width(doc, width, sizes, fonts, cache, intrinsics);
    lay_out_at(doc, at, width, sizes, fonts, cache, intrinsics).fitted(width)
}

/// The width `doc` is laid out at for a view `width` wide (see
/// [`hl::fitting_width`]): the view's, or wider where the page can't be narrower.
pub fn fitting_width(
    doc: &Arc<Doc>,
    width: f32,
    sizes: &dyn Fn(&str) -> Option<(f32, f32)>,
    fonts: &mut FontSystem,
    cache: &mut Cache,
    intrinsics: &mut hl::Intrinsics,
) -> f32 {
    let cid = |node| image_cid(doc, node);
    hl::fitting_width(doc, width, &mut Measurer { fonts, cache }, &|node| sizes(&cid(node)?), intrinsics)
}

/// The pictures whose boxes their `width` and `height` attributes fix,
/// wherever the page shows them, with the height per width those give, by
/// Content-ID, relative path or web URL in lower case. Such a picture is
/// fetched only once it's near the view, and its arriving lays the page out
/// again only if its own shape differs ([`same_shape`]) (#1045).
pub fn fixed_pictures(doc: &Doc) -> std::collections::HashMap<String, f32> {
    let mut out = std::collections::HashMap::new();
    let mut loose = std::collections::HashSet::new();
    for (i, n) in doc.nodes.iter().enumerate() {
        let simplehtml::Kind::Image(img) = &n.kind else { continue };
        let Some(cid) = image_cid(doc, i as simplehtml::NodeId) else { continue };
        match (img.width, img.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                let r = h as f32 / w as f32;
                if out.insert(cid.clone(), r).is_some_and(|o: f32| (o - r).abs() > o * 0.01) {
                    loose.insert(cid);
                }
            }
            // Shown somewhere at its own size: wanted at once.
            _ => {
                loose.insert(cid);
            }
        }
    }
    for cid in loose {
        out.remove(&cid);
    }
    out
}

/// Whether a picture `natural` pixels in size has the shape `ratio` (height
/// per width), to within 1%: laid out the same with or without it.
pub fn same_shape(ratio: f32, natural: (u32, u32)) -> bool {
    natural.0 > 0 && natural.1 > 0 && ((natural.1 as f32 / natural.0 as f32) - ratio).abs() <= ratio * 0.01
}

/// A picture's Content-ID, relative path or web URL, lower case.
fn image_cid(doc: &Doc, node: simplehtml::NodeId) -> Option<String> {
    match &doc.nodes.get(node as usize)?.kind {
        simplehtml::Kind::Image(simplehtml::Image {
            src:
                simplehtml::ImageSrc::Cid(c) | simplehtml::ImageSrc::Relative(c) | simplehtml::ImageSrc::Remote(c),
            ..
        }) => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

/// Lay `doc` out `width` wide, its media queries as for a view `view` wide,
/// at its own size: [`Laid::fitted`] shows it in the view.
pub fn lay_out_at(
    doc: &Arc<Doc>,
    width: f32,
    view: f32,
    sizes: &dyn Fn(&str) -> Option<(f32, f32)>,
    fonts: &mut FontSystem,
    cache: &mut Cache,
    intrinsics: &mut hl::Intrinsics,
) -> Laid {
    lay_out_until(doc, width, view, f32::INFINITY, sizes, fonts, cache, intrinsics)
}

/// [`lay_out_at`], only down to `until` px from the top at the page's own
/// size (see [`hl::layout_until`]): for a window being resized.
#[allow(clippy::too_many_arguments)]
pub fn lay_out_until(
    doc: &Arc<Doc>,
    width: f32,
    view: f32,
    until: f32,
    sizes: &dyn Fn(&str) -> Option<(f32, f32)>,
    fonts: &mut FontSystem,
    cache: &mut Cache,
    intrinsics: &mut hl::Intrinsics,
) -> Laid {
    let cid = |node| image_cid(doc, node);
    let laid = hl::layout_until(
        doc,
        width,
        view,
        until,
        &mut Measurer { fonts, cache },
        &|node| sizes(&cid(node)?),
        intrinsics,
    );
    let _span = tracing::info_span!("html.paint_conversion").entered();
    let boxes_right = laid.boxes.values().fold(0.0_f32, |r, b| r.max(b.x + b.w));
    let boxes = laid.boxes;
    let mut items = Vec::with_capacity(laid.paints.len());
    let mut sources = Vec::new();
    for p in laid.paints {
        match p {
            Paint::Fill { rect: r, color, radius } => {
                let (radius, square, exact) = round(&radius);
                items.push(Item::Quad {
                    rect: rect(r),
                    color: rgba(color),
                    border_color: Rgba::TRANSPARENT,
                    border_width: 0.0,
                    radius,
                    square,
                    exact,
                    dash: Dash::Solid,
                })
            }
            Paint::Line { rect: r, color, dash } => dashes(&mut items, rect(r), rgba(color), dash),
            Paint::Border { rect: r, widths, colors, styles, radius } => {
                let r = rect(r);
                let shown: [bool; 4] = std::array::from_fn(|i| {
                    widths[i] > 0.0 && styles[i] != BorderStyle::None && colors[i].0[3] > 0
                });
                let even = shown.iter().all(|&s| s)
                    && widths.iter().all(|&w| w == widths[0])
                    && colors.iter().all(|&c| c == colors[0]);
                if even {
                    let (radius, square, exact) = round(&radius);
                    // In dashes or dots when every side is: else in one line.
                    let dash = match styles {
                        s if s.iter().all(|&s| s == BorderStyle::Dashed) => Dash::Dashed,
                        s if s.iter().all(|&s| s == BorderStyle::Dotted) => Dash::Dotted,
                        _ => Dash::Solid,
                    };
                    items.push(Item::Quad {
                        rect: r,
                        color: Rgba::TRANSPARENT,
                        border_color: rgba(colors[0]),
                        border_width: widths[0],
                        radius,
                        square,
                        exact,
                        dash,
                    });
                    continue;
                }
                if uneven_rounded(&mut items, r, &widths, &shown, &colors, &styles, &radius) {
                    continue;
                }
                // Uneven sides: a bar for each, in dashes or dots as its side is.
                let [t, rt, b, l] = widths;
                let sides = [
                    Rect { h: t, ..r },
                    Rect { x: r.x + r.w - rt, w: rt, ..r },
                    Rect { y: r.y + r.h - b, h: b, ..r },
                    Rect { w: l, ..r },
                ];
                for i in 0..4 {
                    if shown[i] {
                        styled_bar(&mut items, sides[i], rgba(colors[i]), styles[i]);
                    }
                }
            }
            // A <summary>'s marker, not such a character in its text.
            Paint::Text { x, y, text, font, color, node, .. }
                if (text == "▸" || text == "▾")
                    && !matches!(doc.nodes[node as usize].kind, simplehtml::Kind::Text(_)) =>
            {
                sources.push((items.len() as u32, node));
                items.push(triangle([x, y], font.size, text == "▾", rgba(color)));
            }
            Paint::Text { x, y, w, text, font, color, letter_spacing, node } => {
                // Layout measured the run word by word, which is what it needs:
                // shaping the whole run again cost every line of the page on
                // every frame of a resize, as each line's words change (#593).
                // Its width has the letter spacing after every character, as
                // the renderer draws it (tight enough, less than nothing).
                let w = w.max(0.0);
                let top = y - cache.baseline(fonts, &font);
                let f = Font { letter_spacing, ..cache.font(&font) };
                // Room to spare, so the renderer never wraps what was measured
                // to fit on one line.
                let rect = Rect { x, y: top, w: w + f.size, h: (f.size * 1.3).ceil() };
                sources.push((items.len() as u32, node));
                items.push(Item::Text { rect, text, font: f, color: rgba(color) });
            }
            Paint::Image { rect: r, clip, radius, node, .. } => match cid(node) {
                Some(cid) => items.push(picture(rect(r), rect(clip), &radius, cid)),
                None if r.w.min(r.h) < SPACER => {}
                None => items.push(Item::Quad {
                    rect: rect(r),
                    color: IMAGE_FILL,
                    border_color: IMAGE_EDGE,
                    border_width: 1.0,
                    radius: 0.0,
                    square: 0,
                    exact: None,
                    dash: Dash::Solid,
                }),
            },
            Paint::Background { clip, rect: r, radius, repeat, tint, node, .. } => {
                if let Some(cid) = cid(node) {
                    let from = items.len();
                    background(&mut items, (rect(clip), &radius), rect(r), repeat, &cid);
                    // A mask's picture: each copy in the box's colour.
                    if let Some(colour) = tint {
                        for i in &mut items[from..] {
                            if let Item::Image { tint, .. } = i {
                                *tint = Some(rgba(colour));
                            }
                        }
                    }
                }
            }
            Paint::Shadow { rect: r, radius, offset, blur, spread, color, inset } => {
                items.extend(shadow(rect(r), &radius, offset, blur, spread, rgba(color), inset));
            }
            Paint::Gradient { clip, radius, shape, stops, repeating } => {
                items.extend(gradient(rect(clip), &radius, shape, &stops, repeating));
            }
            Paint::Clip { rect: r } => items.push(Item::Clip(rect(r))),
            Paint::EndClip => items.push(Item::EndClip),
        }
    }
    let mut height = laid.height;
    if laid.truncated {
        height = cut_short_note(&mut items, laid.width, height, fonts, cache);
    }
    let mut out = Laid {
        doc: doc.clone(),
        width: laid.width,
        height,
        background: rgba(laid.background),
        items,
        sources,
        links: laid
            .links
            .into_iter()
            .map(|l| LinkBox { link: l.link, node: l.node, rects: l.rects })
            .collect(),
        anchors: laid.anchors,
        boxes,
        wide: 0.0,
        truncated: laid.truncated,
        cut_offs: laid.cut_offs,
        partial: laid.partial,
        top_layer: laid.top_layer,
        hosts: laid.hosts,
        dark: Default::default(),
    };
    // What's inside a clip reaches no further than its clip (a background
    // picture's copies run past its box).
    let mut clips: Vec<f32> = Vec::new();
    out.wide = out.items.iter().fold(boxes_right, |r, i| match i {
        Item::Clip(c) => {
            clips.push(clips.last().map_or(c.x + c.w, |&o| o.min(c.x + c.w)));
            r
        }
        Item::EndClip => {
            clips.pop();
            r
        }
        Item::Quad { rect, .. } | Item::Image { rect, .. } | Item::Gradient { rect, .. } => {
            r.max(clips.last().map_or(rect.x + rect.w, |&c| c.min(rect.x + rect.w)))
        }
        // A shadow reaches past its box, and never widens the page.
        Item::Shadow { .. } => r,
        // A run's rectangle has room to spare; its text ends a font size sooner.
        Item::Text { rect, font, .. } => r.max(rect.x + rect.w - font.size),
    });
    out
}

/// The most copies of a background picture drawn: past this, one copy is
/// stretched across the box instead, which for the 1-pixel strips such
/// pictures usually are (a gradient, a rule) looks the same.
const MOST_TILES: usize = 256;

/// A box's background picture `cid`, first copy at `first`, repeated
/// across and down as `repeat` says, all cut to `clip`. One copy that
/// covers the box (`cover`, say) is cut to its corners too; copies aren't,
/// as each would need its own part of the curve.
fn background(
    items: &mut Vec<Item>,
    (clip, radius): (Rect, &Corners),
    first: Rect,
    repeat: [bool; 2],
    cid: &str,
) {
    if first.w <= 0.0 || first.h <= 0.0 || clip.w <= 0.0 || clip.h <= 0.0 {
        return;
    }
    // Where copies start and how many go, along one axis.
    let span = |at: f32, size: f32, lo: f32, len: f32, repeats: bool| -> (f32, usize) {
        if !repeats {
            return (at, 1);
        }
        let start = at - ((at - lo) / size).ceil().max(0.0) * size;
        (start, (((lo + len - start) / size).ceil().max(1.0) as usize).min(MOST_TILES + 1))
    };
    let (x0, nx) = span(first.x, first.w, clip.x, clip.w, repeat[0]);
    let (y0, ny) = span(first.y, first.h, clip.y, clip.h, repeat[1]);
    let covers = |r: Rect| {
        r.x <= clip.x && r.y <= clip.y && r.x + r.w >= clip.x + clip.w && r.y + r.h >= clip.y + clip.h
    };
    if nx == 1 && ny == 1 && !radius.is_square() && covers(Rect { x: x0, y: y0, ..first }) {
        items.push(picture(Rect { x: x0, y: y0, ..first }, clip, radius, cid.to_string()));
        return;
    }
    items.push(Item::Clip(clip));
    if nx.saturating_mul(ny) > MOST_TILES {
        let rect = Rect {
            x: if repeat[0] { clip.x } else { first.x },
            y: if repeat[1] { clip.y } else { first.y },
            w: if repeat[0] { clip.w } else { first.w },
            h: if repeat[1] { clip.h } else { first.h },
        };
        items.push(Item::Image { rect, cid: cid.to_string(), radius: 0.0, uv: Rect::UNIT, tint: None });
    } else {
        for j in 0..ny {
            for i in 0..nx {
                let rect =
                    Rect { x: x0 + i as f32 * first.w, y: y0 + j as f32 * first.h, w: first.w, h: first.h };
                items.push(Item::Image {
                    rect,
                    cid: cid.to_string(),
                    radius: 0.0,
                    uv: Rect::UNIT,
                    tint: None,
                });
            }
        }
    }
    items.push(Item::EndClip);
}

/// The most dashes one dotted or dashed line is drawn in: past that (a
/// line across a huge page, or dashes a fraction of a pixel long), it's
/// drawn solid.
const MOST_DASHES: usize = 1024;

/// A dotted or dashed line: `rect` in dashes `dash` long with gaps as long,
/// from its left edge, the last cut to fit.
fn dashes(items: &mut Vec<Item>, r: Rect, color: Rgba, dash: f32) {
    let quad = |rect| solid(rect, color);
    if dash.is_nan() || dash <= 0.0 || r.w / (dash * 2.0) > MOST_DASHES as f32 {
        items.push(quad(r));
        return;
    }
    let mut x = r.x;
    while x < r.x + r.w {
        items.push(quad(Rect { x, w: dash.min(r.x + r.w - x), ..r }));
        x += dash * 2.0;
    }
}

/// A caught panic's message, for the log.
pub fn panic_message(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into())
}

/// `c` for a dark theme, as `simplehtml::theme` turns fills and text.
fn dark_fill(c: Rgba) -> Rgba {
    Rgba(simplehtml::theme::dark_fill(simplehtml::Rgba(c.0)).0)
}

fn dark_text(c: Rgba) -> Rgba {
    Rgba(simplehtml::theme::dark_text(simplehtml::Rgba(c.0)).0)
}

/// Whether a page follows the theme, its colours turned dark in a dark one:
/// a first-party page (an app's help) always does; one from outside the app
/// does if its node says `followTheme`, as Feeds' articles do, which are
/// mostly plain text written for any page. Mail, often styled for a white
/// page, doesn't. This changes only colours, never what the page may do.
pub fn follows_theme(doc: &Doc, p: &Props) -> bool {
    doc.profile == simplehtml::Profile::FirstParty
        || p.get("followTheme").and_then(Value::as_bool).unwrap_or(false)
}

fn is_light(c: Rgba) -> bool {
    simplehtml::theme::is_light(simplehtml::Rgba(c.0))
}

/// What a page that couldn't be laid out says above its text.
pub const AS_TEXT: &str = "This page couldn't be shown as it was made, so here is its text.";

/// A page of `doc`'s text alone, with [`AS_TEXT`] above it: what's shown when
/// laying `doc` out panicked. Its blocks are lines, a blank line between
/// paragraphs. Read without trusting the tree (it may be what broke layout):
/// nodes are looked up, not indexed, and each is visited once.
pub fn plain_page(doc: &Doc) -> Doc {
    let text = plain_text(doc);
    let esc = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    simplehtml::normalize(&format!(
        "<body><p style='color: #666; font-size: 13px'>{}</p><div style='white-space: pre-wrap'>{}</div></body>",
        esc(AS_TEXT),
        esc(&text)
    ))
}

/// What a page cut short says under what it shows.
pub const CUT_SHORT: &str = "The rest of this page isn't shown.";

/// Adds a note under a page `height` tall, `width` wide, that layout stopped
/// before its end (it ran out of fuel, see `simplehtml::layout::fuel_budget`):
/// a grey band with [`CUT_SHORT`] in it. Returns the page's height with it.
fn cut_short_note(
    items: &mut Vec<Item>,
    width: f32,
    height: f32,
    fonts: &mut FontSystem,
    cache: &mut Cache,
) -> f32 {
    let font = hl::Font { family: Family::Sans, size: 13.0, weight: 400, italic: false };
    let (pad, line) = (8.0, (font.size * 1.3).ceil());
    let band = Rect { x: 0.0, y: height + pad, w: width, h: line + 2.0 * pad };
    items.push(Item::Quad {
        rect: band,
        color: IMAGE_FILL,
        border_color: IMAGE_EDGE,
        border_width: 1.0,
        radius: 4.0,
        square: 0,
        exact: None,
        dash: Dash::Solid,
    });
    let w = cache.width(fonts, CUT_SHORT, &font);
    let f = cache.font(&font);
    items.push(Item::Text {
        rect: Rect { x: band.x + 12.0, y: band.y + pad, w: w + f.size, h: line },
        text: CUT_SHORT.to_string(),
        font: f,
        color: Rgba([96, 96, 96, 255]),
    });
    band.y + band.h + pad
}

/// The smallest a page is shown to fit its view; past it, it's cut off.
pub const MIN_ZOOM: f32 = 0.5;

/// Steps a page is shown smaller in to fit its view: 1/32, so text is a half
/// pixel smaller at 16px a step.
const ZOOM_STEPS: f32 = 32.0;

/// How much smaller a page `fits` times its size fits its view is shown: the
/// step at or below it, never below [`MIN_ZOOM`]. While a window is resized
/// its every frame has a new width, and a zoom of its own would give every run
/// of text a new size, which the renderer shapes and rasterizes afresh; in
/// steps, frames in a row share a size and the renderer keeps what it drew.
fn zoom_to_fit(fits: f32) -> f32 {
    ((fits * ZOOM_STEPS).floor() / ZOOM_STEPS).max(MIN_ZOOM)
}

impl Laid {
    /// The page's text node item `item` is from, if it's text from one (not
    /// the note a page cut short gets).
    pub fn source(&self, item: usize) -> Option<simplehtml::NodeId> {
        let i = self.sources.binary_search_by_key(&(item as u32), |&(at, _)| at).ok()?;
        Some(self.sources[i].1)
    }

    /// How much smaller it's shown in a view `width` wide: an email laid out
    /// wider than the view (a fixed 600px table in a narrow pane) is shown
    /// smaller to fit, as mail apps do, rather than cut off.
    pub fn zoom_in(&self, width: f32) -> f32 {
        if self.wide > width + 0.5 { zoom_to_fit(width / self.wide) } else { 1.0 }
    }

    /// Shown in a view `width` wide: smaller to fit if need be.
    pub fn fitted(mut self, width: f32) -> Laid {
        let zoom = self.zoom_in(width);
        if zoom != 1.0 {
            self.scale(zoom);
        }
        self.width = width;
        self
    }

    /// Shown `s` times its size: everything placed and sized by it.
    fn scale(&mut self, s: f32) {
        self.dark = Default::default();
        let r = |r: &mut Rect| *r = Rect { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s };
        for item in &mut self.items {
            match item {
                Item::Quad { rect, border_width, radius, exact, .. } => {
                    r(rect);
                    *border_width *= s;
                    *radius *= s;
                    scale_exact(exact, s);
                }
                Item::Text { rect, font, .. } => {
                    r(rect);
                    font.size *= s;
                    font.letter_spacing *= s;
                }
                Item::Image { rect, radius, .. } => {
                    r(rect);
                    *radius *= s;
                }
                Item::Gradient { rect, radius, exact, .. } => {
                    r(rect);
                    *radius *= s;
                    scale_exact(exact, s);
                }
                Item::Shadow { rect, radius, exact, blur, inset, hole, .. } => {
                    r(rect);
                    if let Some(h) = hole {
                        r(h);
                    }
                    *radius *= s;
                    scale_exact(exact, s);
                    *blur *= s;
                    if let Some(i) = inset {
                        *i = Inset { dx: i.dx * s, dy: i.dy * s, spread: i.spread * s };
                    }
                }
                Item::Clip(rect) => r(rect),
                Item::EndClip => {}
            }
        }
        for l in &mut self.links {
            for b in &mut l.rects {
                *b = hl::Rect { x: b.x * s, y: b.y * s, w: b.w * s, h: b.h * s };
            }
        }
        for (_, y) in &mut self.anchors {
            *y *= s;
        }
        for b in self.boxes.values_mut() {
            *b = hl::Rect { x: b.x * s, y: b.y * s, w: b.w * s, h: b.h * s };
        }
        self.height *= s;
        self.wide *= s;
    }
}

/// How wide a document is laid out when nothing limits the node's width.
pub const NATURAL_WIDTH: f32 = 600.0;
/// The narrowest a document is laid out.
pub const MIN_WIDTH: f32 = 120.0;

/// The width a document is laid out at in a node `width` wide (None for no limit).
pub fn layout_width(width: Option<f32>) -> f32 {
    width.unwrap_or(NATURAL_WIDTH).max(MIN_WIDTH).round()
}

/// Draw `laid` at `rect`, within `clip`. With `_focus`, the link `_link` names
/// (an index into its links) gets a focus ring.
pub fn draw(
    id: NodeId,
    p: &Props,
    laid: Option<&Laid>,
    rect: Rect,
    clip: Rect,
    style: &Style,
    layer: &mut Layer,
) {
    let Some(laid) = laid else { return };
    let (ox, oy) = (rect.x, rect.y);
    let at = |r: &Rect| Rect { x: r.x + ox, y: r.y + oy, ..*r };
    let shown = clip.intersect(&rect);
    // Pages from outside the app are written for a white page, so in a dark
    // theme they're given one, as a browser does, unless the node asks for
    // the page to follow the theme.
    if !follows_theme(&laid.doc, p) && is_light(style.color) && laid.background.0[3] < 255 {
        layer.quads.push(plain(rect, Rgba([255, 255, 255, 255]), shown));
    }
    if laid.background.0[3] > 0 {
        layer.quads.push(plain(rect, laid.background, shown));
    }
    let mut clips = vec![shown];
    for (slot, item) in laid.items.iter().enumerate() {
        let clip = *clips.last().expect("never empty");
        match item {
            Item::Quad { rect: r, color, border_color, border_width, radius, square, exact, dash } => {
                let r = at(r);
                if r.intersect(&clip).is_empty() {
                    continue;
                }
                layer.quads.push(QuadItem {
                    border_color: *border_color,
                    border_width: *border_width,
                    radius: *radius,
                    square: *square,
                    corners: *exact,
                    dash: *dash,
                    ..plain(r, *color, clip)
                });
            }
            Item::Shadow { rect: r, color, radius, square, exact, blur, inset, hole } => {
                let r = at(r);
                if r.intersect(&clip).is_empty() {
                    continue;
                }
                let quad = |clip: Rect| QuadItem {
                    radius: *radius,
                    square: *square,
                    corners: *exact,
                    blur: *blur,
                    inset: *inset,
                    ..plain(r, *color, clip)
                };
                // Around its hole, as up to four strips of the one shadow,
                // each clipped to its part.
                let hole = hole.map(|h| at(&h).intersect(&r)).filter(|h| !h.is_empty());
                let Some(h) = hole else {
                    layer.quads.push(quad(clip));
                    continue;
                };
                for strip in around(r, h) {
                    let part = strip.intersect(&clip);
                    if !part.is_empty() {
                        layer.quads.push(quad(part));
                    }
                }
            }
            Item::Gradient { rect: r, radius, square, exact, gradient } => {
                let r = at(r);
                if r.intersect(&clip).is_empty() {
                    continue;
                }
                layer.quads.push(QuadItem {
                    radius: *radius,
                    square: *square,
                    corners: *exact,
                    gradient: Some(gradient.clone()),
                    ..plain(r, Rgba::TRANSPARENT, clip)
                });
            }
            Item::Text { rect: r, text, font, color, .. } => {
                let r = at(r);
                if r.intersect(&clip).is_empty() {
                    continue;
                }
                layer.texts.push(TextItem {
                    node: id,
                    slot: slot as u32,
                    text: text.clone(),
                    font: font.clone(),
                    color: *color,
                    // Each run starts where layout put it, in a rectangle a
                    // little wider than the text: right-to-left text too.
                    align: Align::FlushLeft,
                    icon: None,
                    truncate: false,
                    highlight: None,
                    runs: None,
                    stroke: None,
                    effects: None,
                    fill: None,
                    rect: r,
                    clip,
                });
            }
            Item::Image { rect: r, cid, radius, uv, tint } => {
                let thin = r.w.min(r.h) < SPACER;
                let r = at(r);
                if r.intersect(&clip).is_empty() {
                    continue;
                }
                match image_blob(p, cid) {
                    Some(blob) => layer.images.push(ImageItem {
                        node: id,
                        blob: match tint {
                            Some(t) => crate::image::tinted_blob(blob, t.0),
                            None => blob.to_owned(),
                        },
                        pixels: None,
                        shared: None,
                        rect: r,
                        clip,
                        radius: *radius,
                        uv: *uv,
                        turn: 0,
                        shader: None,
                        group: None,
                    }),
                    None if thin => {}
                    None => {
                        layer.quads.push(QuadItem {
                            border_color: IMAGE_EDGE,
                            border_width: 1.0,
                            ..plain(r, IMAGE_FILL, clip)
                        });
                        if let Some(Large { label, progress, .. }) = large(p, cid) {
                            let b = large_button(r, label);
                            // Loading: its words, dark, over a thin bar that fills.
                            // Otherwise a button.
                            let line = (LARGE_BUTTON_TEXT * 1.3).ceil();
                            let (text_rect, ink) = match progress {
                                Some(f) => {
                                    let bar = Rect { y: b.y + b.h - LARGE_BAR_H, h: LARGE_BAR_H, ..b };
                                    let mut track = style.accent;
                                    track.0[3] = (u16::from(track.0[3]) / 4) as u8;
                                    let r = LARGE_BAR_H / 2.0;
                                    layer.quads.push(QuadItem { radius: r, ..plain(bar, track, clip) });
                                    if f > 0.0 {
                                        let done = Rect { w: (bar.w * f).max(LARGE_BAR_H), ..bar };
                                        layer
                                            .quads
                                            .push(QuadItem { radius: r, ..plain(done, style.accent, clip) });
                                    }
                                    (Rect { y: b.y, h: line, ..b }, style.color)
                                }
                                None => {
                                    layer
                                        .quads
                                        .push(QuadItem { radius: 6.0, ..plain(b, style.accent, clip) });
                                    (
                                        Rect { y: b.y + (b.h - line) / 2.0, h: line, ..b },
                                        style.var("accent-text"),
                                    )
                                }
                            };
                            let font = Font { size: LARGE_BUTTON_TEXT, weight: 600, ..style.font.clone() };
                            layer.texts.push(TextItem {
                                node: id,
                                slot: slot as u32,
                                text: label.to_string(),
                                font,
                                color: ink,
                                align: Align::Center,
                                icon: None,
                                truncate: true,
                                highlight: None,
                                runs: None,
                                stroke: None,
                                effects: None,
                                fill: None,
                                rect: text_rect,
                                clip: clip.intersect(&b),
                            });
                        }
                    }
                }
            }
            Item::Clip(r) => clips.push(at(r).intersect(&clip)),
            Item::EndClip => {
                if clips.len() > 1 {
                    clips.pop();
                }
            }
        }
    }
    // Selected text: over the page's own boxes, under its text. Measured for
    // this layout only (`_sel_for`), so a page laid out again drops it.
    if p.contains_key("_found_for") {
        draw_found(p, laid, rect, shown, style, layer);
    }
    if p.contains_key("_sel_for") {
        draw_selection(p, laid, rect, shown, style, layer);
    }
    let focused = p.get("_focus").and_then(Value::as_bool) == Some(true);
    let link = p.get("_link").and_then(Value::as_u64);
    if let (true, Some(i)) = (focused, link)
        && let Some(l) = laid.links.get(i as usize)
    {
        draw_link_ring(id, &l.rects, rect, shown, style, layer);
    }
}

/// How wide a focused link's ring is.
const RING: f32 = 2.0;

/// The ring round a focused link whose boxes in the page (one a word) are
/// `boxes`, for a page at `rect`: one round all of it. A link wrapped over
/// lines that don't lie over each other gets one a line.
#[cold]
#[inline(never)]
fn draw_link_ring(id: NodeId, boxes: &[hl::Rect], rect: Rect, shown: Rect, style: &Style, layer: &mut Layer) {
    for lines in link_lines(boxes) {
        if let [line] = lines[..] {
            layer.quads.push(QuadItem {
                border_color: style.accent,
                border_width: RING,
                radius: 3.0,
                ..plain(Rect { x: line.x + rect.x, y: line.y + rect.y, ..line }, Rgba::TRANSPARENT, shown)
            });
            continue;
        }
        // Down the lines' right sides and back up their left, along the middle of
        // the ring. Where two lines meet, it goes along the edge of the one that
        // reaches further that way.
        let mid = RING / 2.0;
        let (first, last) = (&lines[0], &lines[lines.len() - 1]);
        let (mut right, mut left) = (Vec::new(), Vec::new());
        right.push((first.x + first.w - mid, first.y + mid));
        left.push((first.x + mid, first.y + mid));
        for two in lines.windows(2) {
            let (over, under) = (&two[0], &two[1]);
            let edge = |over_reaches: bool| under.y + if over_reaches { -mid } else { mid };
            let (a, b) = (over.x + over.w, under.x + under.w);
            right.extend([(a - mid, edge(a > b)), (b - mid, edge(a > b))]);
            let (a, b) = (over.x, under.x);
            left.extend([(a + mid, edge(a < b)), (b + mid, edge(a < b))]);
        }
        right.push((last.x + last.w - mid, last.y + last.h - mid));
        left.push((last.x + mid, last.y + last.h - mid));
        let points: Vec<String> =
            right.into_iter().chain(left.into_iter().rev()).map(|(x, y)| format!("{x} {y}")).collect();
        let Ok(geometry) = crate::paths::inline(&format!("M{}Z", points.join("L"))) else { continue };
        let stroke =
            crate::paths::Stroke { width: RING, join: kurbo::Join::Round, ..crate::paths::Stroke::default() };
        let bounds = geometry.bounds;
        layer.paths.push(crate::scene::PathItem {
            node: id,
            geometry,
            origin: (rect.x, rect.y),
            scale: 1.0,
            color: style.accent,
            gradient: None,
            paint: crate::scene::Paint::Stroke(std::sync::Arc::new(stroke)),
            rect: Rect { x: bounds.x + rect.x, y: bounds.y + rect.y, ..bounds }.expand(RING),
            clip: shown,
        });
    }
}

/// A link's `boxes` (one a word, in order) as what its ring goes round: its lines,
/// with room round them, those that lie over each other together, their edges meeting.
fn link_lines(boxes: &[hl::Rect]) -> Vec<Vec<Rect>> {
    let mut lines: Vec<Rect> = Vec::new();
    for r in boxes.iter().map(|r| rect(*r)) {
        match lines.last_mut() {
            Some(l) if same_line(l, &r) => *l = l.union(&r),
            _ => lines.push(r),
        }
    }
    let mut out: Vec<Vec<Rect>> = Vec::new();
    for r in lines.into_iter().map(|r| r.expand(RING)) {
        if let Some(over) = out.last_mut().and_then(|g| g.last_mut()) {
            let gap = r.y - (over.y + over.h);
            // The ring's own width, at least, for it to go from one to the other.
            let shared = (over.x + over.w).min(r.x + r.w) - over.x.max(r.x);
            if shared > RING * 2.0 && r.y > over.y && r.y + r.h > over.y + over.h && gap < over.h.min(r.h) {
                let meet = r.y - gap / 2.0;
                over.h = meet - over.y;
                let mut r = Rect { y: meet, h: r.y + r.h - meet, ..r };
                // Ends a pixel or so apart line up, rather than make a notch.
                let (a, b) = (over.x + over.w, r.x + r.w);
                if (a - b).abs() < RING * 2.0 {
                    (over.w, r.w) = (a.max(b) - over.x, a.max(b) - r.x);
                }
                out.last_mut().expect("has a line").push(r);
                continue;
            }
        }
        out.push(vec![r]);
    }
    out
}

/// Whether `r` goes on the line of text `l` is, no further off than a wide space.
fn same_line(l: &Rect, r: &Rect) -> bool {
    let shared = (l.y + l.h).min(r.y + r.h) - l.y.max(r.y);
    let apart = (r.x - (l.x + l.w)).max(l.x - (r.x + r.w));
    shared > l.h.min(r.h) / 2.0 && apart < l.h.max(r.h)
}

/// Page `laid`'s selected text (see [`selection`]), at `rect`. Apart from
/// `draw`, and never inlined, so the loop over a page's items, which runs
/// each frame of a scroll, is compiled as it was before selections.
#[cold]
#[inline(never)]
fn draw_selection(p: &Props, laid: &Laid, rect: Rect, shown: Rect, style: &Style, layer: &mut Layer) {
    let Some(sel) = selection(p, &[laid.width as f64, laid.items.len() as f64]) else { return };
    let ink = style.selection.unwrap_or_else(|| style.var("selection"));
    for r in sel {
        layer.quads.push(plain(Rect { x: r.x + rect.x, y: r.y + rect.y, ..r }, ink, shown));
    }
}

/// What find in page found in page `laid` (`_found`, measured against
/// `_found_for` as a selection is), at `rect`: every match in the theme's
/// `found` colour, the current one in `found-current`.
#[cold]
#[inline(never)]
fn draw_found(p: &Props, laid: &Laid, rect: Rect, shown: Rect, style: &Style, layer: &mut Layer) {
    let shape = [laid.width as f64, laid.items.len() as f64];
    let Some(measured) = p.get("_found_for").and_then(Value::as_array) else { return };
    if measured.len() != 2
        || measured.iter().zip(shape).any(|(m, s)| m.as_f64().is_none_or(|m| (m - s).abs() > 0.5))
    {
        return;
    }
    let Some(found) = p.get("_found").and_then(Value::as_array) else { return };
    let (other, current) = (style.var("found"), style.var("found-current"));
    for r in found {
        let n = |i: usize| r.get(i).and_then(Value::as_f64).map(|v| v as f32);
        let (Some(x), Some(y), Some(w), Some(h)) = (n(0), n(1), n(2), n(3)) else { continue };
        let ink = if n(4) == Some(1.0) { current } else { other };
        layer
            .quads
            .push(QuadItem { radius: 2.0, ..plain(Rect { x: x + rect.x, y: y + rect.y, w, h }, ink, shown) });
    }
}

/// The rectangles of read-only text selected in a node with props `p` (`_sel`,
/// each `[x, y, w, h]` from the node's top left), if they were measured for
/// what's drawn now: `_sel_for` is `shape`, what the desktop measured them
/// against (a page's width and items, a label's width and text).
pub fn selection(p: &Props, shape: &[f64]) -> Option<Vec<Rect>> {
    let measured = p.get("_sel_for")?.as_array()?;
    if measured.len() != shape.len()
        || measured.iter().zip(shape).any(|(m, s)| m.as_f64().is_none_or(|m| (m - s).abs() > 0.5))
    {
        return None;
    }
    let rects = p.get("_sel")?.as_array()?;
    Some(
        rects
            .iter()
            .filter_map(|r| {
                let n = |i: usize| r.get(i).and_then(Value::as_f64).map(|v| v as f32);
                Some(Rect { x: n(0)?, y: n(1)?, w: n(2)?, h: n(3)? })
            })
            .collect(),
    )
}

/// The blob an html node's `images` gives for Content-ID `cid` (any case), if
/// its pixels are ready: the desktop lists those in `_sizes`, or in `_ready`
/// if their size attributes fix their boxes (see [`fixed_pictures`]).
fn image_blob<'a>(p: &'a Props, cid: &str) -> Option<&'a str> {
    let listed = |key: &str| p.get(key).and_then(Value::as_object).is_some_and(|m| m.contains_key(cid));
    if !listed("_sizes") && !listed("_ready") {
        return None;
    }
    image_hash(p, cid)
}

/// The blob an html node's `images` gives for Content-ID `cid` (any case).
pub fn image_hash<'a>(p: &'a Props, cid: &str) -> Option<&'a str> {
    let images = p.get("images")?.as_object()?;
    images
        .get(cid)
        .or_else(|| images.iter().find(|(k, _)| k.eq_ignore_ascii_case(cid)).map(|(_, v)| v))?
        .as_str()
}

/// The pictures' own sizes an html node's `_sizes` gives, by Content-ID.
pub fn image_size(p: &Props, cid: &str) -> Option<(f32, f32)> {
    let s = p.get("_sizes")?.get(cid)?.as_array()?;
    Some((s.first()?.as_f64()? as f32, s.get(1)?.as_f64()? as f32))
}

fn plain(rect: Rect, color: Rgba, clip: Rect) -> QuadItem {
    QuadItem {
        rect,
        color,
        border_color: Rgba::TRANSPARENT,
        border_width: 0.0,
        radius: 0.0,
        clip,
        gradient: None,
        blur: 0.0,
        border_gradient: None,
        square: 0,
        inset: None,
        corners: None,
        dash: crate::scene::Dash::Solid,
    }
}

#[cfg(test)]
mod tests {
    use protocol::{NodeKind, SceneOp};
    use serde_json::json;

    use crate::scene::{ROOT, Scene};

    const LISTING: &str = "<h1>Notes</h1><div data-untrusted><p>From the developer</p></div>";

    /// The GPU's quads round by one radius and mask square corners, which
    /// says one circle exactly, or some corners square and the rest one
    /// circle; any other corners go as they are, with the largest radius.
    #[test]
    fn corners_become_a_radius_and_square_corners() {
        use simplehtml::layout::Corners;
        assert_eq!(super::round(&Corners::SQUARE), (0.0, 0, None));
        assert_eq!(super::round(&Corners::each([6.0; 2])), (6.0, 0, None));
        // `0 0 8px 8px`: the top two square.
        let bottom = Corners::new([[0.0; 2], [0.0; 2], [8.0; 2], [8.0; 2]]);
        assert_eq!(super::round(&bottom), (8.0, 0b0011, None));
        // An ellipse, and differing corners: exact, and the largest radius.
        let ellipse = Corners::each([50.0, 20.0]);
        assert_eq!(super::round(&ellipse), (50.0, 0, Some(crate::scene::Radii::new(ellipse.get()))));
        let differing = Corners::new([[4.0; 2], [9.0; 2], [0.0; 2], [9.0; 2]]);
        assert_eq!(super::round(&differing), (9.0, 0b0100, Some(crate::scene::Radii::new(differing.get()))));
    }

    /// A picture cut to its box is drawn as the part of it in the box, so
    /// the image's radius rounds the box's corners.
    #[test]
    fn a_covered_picture_is_cropped_to_its_box_and_rounded() {
        use simplehtml::layout::Corners;

        use super::{Item, Rect, picture};
        let boxed = Rect { x: 10.0, y: 10.0, w: 100.0, h: 100.0 };
        let round = Corners::each([50.0; 2]);
        // Fills its box: round, all of it.
        let Item::Image { rect, radius, uv, .. } = picture(boxed, boxed, &round, "a".into()) else {
            panic!()
        };
        assert_eq!((rect, radius, uv), (boxed, 50.0, Rect::UNIT));
        // Covered: 200 wide, centred, so its middle half shows.
        let wide = Rect { x: -40.0, w: 200.0, ..boxed };
        let Item::Image { rect, radius, uv, .. } = picture(wide, boxed, &round, "a".into()) else { panic!() };
        assert_eq!((rect, radius), (boxed, 50.0));
        assert_eq!(uv, Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 });
        // Contained, smaller than its box: not round (its corners aren't the box's).
        let small = Rect { y: 35.0, h: 50.0, ..boxed };
        let Item::Image { rect, radius, .. } = picture(small, boxed, &round, "a".into()) else { panic!() };
        assert_eq!((rect, radius), (small, 0.0));
        // Some corners square: the image shader can't, so none round.
        let top = Corners::new([[9.0; 2], [9.0; 2], [0.0; 2], [0.0; 2]]);
        let Item::Image { radius, .. } = picture(boxed, boxed, &top, "a".into()) else { panic!() };
        assert_eq!(radius, 0.0);
    }

    /// `box-shadow` as CSS draws it: the box moved and grown by the spread,
    /// then by the blur radius, which its edge fades over either side.
    #[test]
    fn shadows_are_quads_as_the_app_ui_draws_them() {
        use simplehtml::layout::Corners;

        use super::{Item, Rect, Rgba, shadow};
        let b = Rect { x: 10.0, y: 10.0, w: 100.0, h: 40.0 };
        let black = Rgba([0, 0, 0, 128]);
        let r = Corners::each([8.0; 2]);
        let Some(Item::Shadow { rect, radius, blur, inset, .. }) =
            shadow(b, &r, [0.0, 4.0], 12.0, 2.0, black, false)
        else {
            panic!()
        };
        assert_eq!(rect, Rect { x: -4.0, y: 0.0, w: 128.0, h: 68.0 });
        assert_eq!((radius, blur, inset), (10.0, 12.0, None));
        let Some(Item::Shadow { rect, blur, inset, .. }) = shadow(b, &r, [1.0, 2.0], 4.0, 3.0, black, true)
        else {
            panic!()
        };
        assert_eq!((rect, blur), (b, 4.0));
        assert_eq!(inset, Some(super::Inset { dx: 1.0, dy: 2.0, spread: 3.0 }));
        assert!(shadow(b, &r, [0.0; 2], 4.0, 0.0, Rgba::TRANSPARENT, false).is_none());
    }

    /// A border in dashes or dots all round is one quad the shader dashes;
    /// one on some sides only, a quad for each side (a bar, which the
    /// shader dashes along its length): never a quad for each dash, which
    /// a long page's borders would make thousands of.
    #[test]
    fn dashed_and_dotted_borders_become_quads() {
        use super::{Dash, Item};
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let mut laid = |css: &str| {
            let html = format!("<body style='margin:0'><div style='width:100px;height:40px;{css}'></div>");
            let tree = serde_json::to_value(simplehtml::normalize(&html)).unwrap();
            let doc = super::parse(tree).unwrap();
            super::lay_out(&doc, 300.0, &|_| None, &mut fonts, &mut cache, &mut Default::default())
        };
        let borders = |l: &super::Laid| -> Vec<(super::Rect, f32, Dash)> {
            l.items
                .iter()
                .filter_map(|i| match i {
                    Item::Quad { rect, radius, dash, .. } => Some((*rect, *radius, *dash)),
                    _ => None,
                })
                .collect()
        };
        let all = borders(&laid("border:2px dashed #000;border-radius:6px"));
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].2, Dash::Dashed);
        // Dotted along the top, dashed along the bottom: one bar each.
        let mut one = |css: &str| {
            let bars = borders(&laid(css));
            assert_eq!(bars.len(), 1, "{css}: {bars:?}");
            bars[0]
        };
        assert_eq!(
            one("border-top:2px dotted #000"),
            (super::Rect { x: 0.0, y: 0.0, w: 100.0, h: 2.0 }, 0.0, Dash::Dotted)
        );
        assert_eq!(
            one("border-bottom:2px dashed #000"),
            (super::Rect { x: 0.0, y: 40.0, w: 100.0, h: 2.0 }, 0.0, Dash::Dashed)
        );
    }

    /// An outer shadow is drawn around its box, as strips, never under it:
    /// CSS clips it there, and the box hides it anyway. An inset one is
    /// drawn whole.
    #[test]
    fn outer_shadows_leave_their_box_undrawn() {
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let html = "<body style='margin:0'><div style='margin:20px;width:100px;height:40px;\
                    border-radius:8px;box-shadow:0 4px 12px #0008'></div>\
                    <div style='margin:20px;width:100px;height:40px;box-shadow:inset 0 0 6px #000'></div>";
        let tree = serde_json::to_value(simplehtml::normalize_first_party(html)).unwrap();
        let doc = super::parse_as(tree, simplehtml::Profile::FirstParty).unwrap();
        let laid = super::lay_out(&doc, 300.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        let style =
            crate::style::Scope::system(std::sync::Arc::new(crate::style::Sheet::system()), false).root(None);
        let mut layer = crate::scene::Layer::default();
        let view = crate::scene::Rect { x: 0.0, y: 0.0, w: 300.0, h: laid.height };
        super::draw(1, &protocol::Props::default(), Some(&laid), view, view, &style, &mut layer);
        let (outer, inset): (Vec<_>, Vec<_>) =
            layer.quads.iter().filter(|q| q.is_shadow()).partition(|q| q.inset.is_none());
        assert_eq!(outer.len(), 4, "four strips");
        assert_eq!(inset.len(), 1, "an inset shadow whole");
        // The box, in from its sides by its radius, is in none of them.
        let hole = super::Rect { x: 28.0, y: 28.0, w: 84.0, h: 24.0 };
        let shadow = outer[0].rect;
        let mut area = 0.0;
        for q in &outer {
            assert_eq!(q.rect, shadow, "each the whole shadow, clipped");
            assert!(q.clip.intersect(&hole).is_empty(), "{:?} is over the box", q.clip);
            area += q.clip.area();
        }
        assert_eq!(area, shadow.area() - hole.area(), "all of the shadow but the hole");
    }

    /// A gradient keeps CSS's line for its angle: stops put on it where they
    /// fall, as fractions of the box, so the page can be zoomed.
    #[test]
    fn gradients_map_to_the_quads_gradients() {
        use simplehtml::layout::{Corners, GradientShape as Hl};

        use super::{GradientShape, Item, Rect, gradient};
        use crate::scene::{Extent, Geometry, Length};
        let b = Rect { x: 0.0, y: 0.0, w: 200.0, h: 100.0 };
        let red = simplehtml::Rgba([255, 0, 0, 255]);
        let blue = simplehtml::Rgba([0, 0, 255, 255]);
        // `to bottom`, but with its line moved to start a quarter down.
        let line = Hl::Linear { from: [100.0, 25.0], to: [100.0, 75.0] };
        let Some(Item::Gradient { gradient: g, .. }) =
            gradient(b, &Corners::SQUARE, line, &[(0.0, red), (1.0, blue)], false)
        else {
            panic!()
        };
        assert_eq!(g.shape, GradientShape::Linear { angle: 180.0 });
        let at: Vec<f32> = g.stops(100.0).iter().map(|s| s.at).collect();
        assert!((at[0] - 0.25).abs() < 1e-4 && (at[1] - 0.75).abs() < 1e-4, "{at:?}");
        let ring = Hl::Radial { center: [50.0, 50.0], radii: [100.0, 25.0] };
        let Some(Item::Gradient { gradient: g, .. }) =
            gradient(b, &Corners::SQUARE, ring, &[(0.0, red), (1.0, blue)], true)
        else {
            panic!()
        };
        assert!(g.repeating);
        let GradientShape::Radial { center, size: Extent::Lengths(x, y), circle: false } = g.shape else {
            panic!()
        };
        assert_eq!(center, [Length::fraction(0.25), Length::fraction(0.5)]);
        assert_eq!((x, y), (Length::fraction(0.5), Length::fraction(0.25)));
        assert!(matches!(g.geometry(200.0, 100.0), Geometry::Ellipse { radii: [100.0, 25.0], .. }));
    }

    /// A background picture's copies: as many as cover the box, from where
    /// the first goes, and one stretched copy past [`super::MOST_TILES`].
    #[test]
    fn background_copies_cover_the_box() {
        use super::{Item, Rect, background};
        let rects = |clip: Rect, first: Rect, repeat: [bool; 2]| {
            let mut items = Vec::new();
            background(&mut items, (clip, &simplehtml::layout::Corners::SQUARE), first, repeat, "bg");
            assert!(matches!(items.first(), Some(Item::Clip(c)) if *c == clip));
            assert!(matches!(items.last(), Some(Item::EndClip)));
            items
                .iter()
                .filter_map(|i| match i {
                    Item::Image { rect, .. } => Some((rect.x, rect.y, rect.w, rect.h)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let clip = Rect { x: 0.0, y: 0.0, w: 100.0, h: 40.0 };
        let tile = |x: f32, y: f32| Rect { x, y, w: 30.0, h: 20.0 };
        assert_eq!(rects(clip, tile(10.0, 10.0), [false, false]), [(10.0, 10.0, 30.0, 20.0)]);
        // Across from x = 10: one to its left starts at -20, and copies run to 100.
        let row = rects(clip, tile(10.0, 10.0), [true, false]);
        assert_eq!(row.iter().map(|r| r.0).collect::<Vec<_>>(), [-20.0, 10.0, 40.0, 70.0]);
        assert_eq!(rects(clip, tile(10.0, 10.0), [true, true]).len(), 4 * 3);
        // A 1-pixel strip across a wide box: stretched, not 2000 copies.
        let strip = Rect { x: 0.0, y: 0.0, w: 1.0, h: 40.0 };
        let wide = Rect { x: 0.0, y: 0.0, w: 2000.0, h: 40.0 };
        assert_eq!(rects(wide, strip, [true, false]), [(0.0, 0.0, 2000.0, 40.0)]);
        // Nothing for a picture of no size (not fetched yet).
        let mut items = Vec::new();
        let square = simplehtml::layout::Corners::SQUARE;
        background(&mut items, (clip, &square), Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }, [true, true], "bg");
        assert!(items.is_empty());
    }

    /// Dotted and dashed lines: dashes and gaps as long, the last cut to
    /// fit; solid past [`super::MOST_DASHES`].
    #[test]
    fn dashed_lines_are_drawn_in_dashes() {
        use super::{Item, Rect, Rgba, dashes};
        let drawn = |w: f32, dash: f32| {
            let mut items = Vec::new();
            dashes(&mut items, Rect { x: 10.0, y: 5.0, w, h: 1.0 }, Rgba([0, 0, 0, 255]), dash);
            items
                .iter()
                .map(|i| match i {
                    Item::Quad { rect, .. } => (rect.x, rect.w),
                    _ => panic!("a quad"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(drawn(10.0, 3.0), [(10.0, 3.0), (16.0, 3.0)]);
        assert_eq!(drawn(14.0, 3.0), [(10.0, 3.0), (16.0, 3.0), (22.0, 2.0)], "the last cut to fit");
        assert_eq!(drawn(100_000.0, 1.0), [(10.0, 100_000.0)], "too many: solid");
    }

    fn scene_with_html(props: serde_json::Value) -> Scene {
        let mut scene = Scene::new();
        scene.apply_all([
            SceneOp::Create { id: 2, kind: NodeKind::Html, props: props.as_object().unwrap().clone() },
            SceneOp::Insert { parent: ROOT, child: 2, index: usize::MAX },
        ]);
        scene
    }

    /// What made a tree can't make it first-party: only the node can (#707).
    #[test]
    fn a_tree_is_first_party_only_in_a_node_that_asks_for_one() {
        let tree = serde_json::to_value(simplehtml::normalize_first_party(LISTING)).unwrap();
        // Mail's node, say, given a tree that claims to be first-party.
        let doc = super::parse(tree.clone()).unwrap();
        assert_eq!(doc.profile, simplehtml::Profile::Untrusted);
        assert!(!doc.first_party(0));
        let scene = scene_with_html(json!({"doc": tree.clone()}));
        assert_eq!(scene.html_doc(2).unwrap().profile, simplehtml::Profile::Untrusted);
        // The help window's node.
        let scene = scene_with_html(json!({"doc": tree.clone(), "firstParty": true}));
        let doc = scene.html_doc(2).unwrap();
        assert_eq!(doc.profile, simplehtml::Profile::FirstParty);
        assert!(doc.first_party(0));
        // Its untrusted part stays untrusted.
        let from_dev = doc
            .nodes
            .iter()
            .position(|n| matches!(&n.kind, simplehtml::Kind::Text(t) if t == "From the developer"))
            .unwrap();
        assert!(!doc.first_party(from_dev as simplehtml::NodeId));
        // `firstParty` set before the doc (a help page still loading) counts too.
        let mut scene = scene_with_html(json!({"doc": null, "firstParty": true}));
        scene.apply(SceneOp::Set { id: 2, props: json!({"doc": tree}).as_object().unwrap().clone() });
        assert_eq!(scene.html_doc(2).unwrap().profile, simplehtml::Profile::FirstParty);
    }

    /// A tree is a web page (flexbox, grid, positioning) only in a node that
    /// asks for one, and asking for one never makes it first-party.
    #[test]
    fn a_tree_is_a_web_page_only_in_a_node_that_asks_for_one() {
        use serde_json::Value;
        use simplehtml::{Limits, Profile};
        let profile = |tree: &Value, props: Value| {
            let mut all = json!({"doc": tree});
            all.as_object_mut().unwrap().extend(props.as_object().unwrap().clone());
            scene_with_html(all).html_doc(2).unwrap().profile
        };
        let html = "<div style='display: flex'><p>a</p><p>b</p></div>";
        let web = serde_json::to_value(simplehtml::normalize_web(html, None, &Limits::default())).unwrap();
        assert_eq!(profile(&web, json!({})), Profile::Untrusted);
        assert_eq!(profile(&web, json!({"webPage": true})), Profile::Web);
        assert_eq!(profile(&web, json!({"firstParty": true})), Profile::Untrusted);
        let own = serde_json::to_value(simplehtml::normalize_first_party(LISTING)).unwrap();
        assert_eq!(profile(&own, json!({"webPage": true})), Profile::Untrusted);
        // A page from outside the app wins, if a node says both.
        assert_eq!(profile(&own, json!({"webPage": true, "firstParty": true})), Profile::Untrusted);
        // `webPage` set before the doc (a page still loading) counts too.
        let mut scene = scene_with_html(json!({"doc": null, "webPage": true}));
        scene.apply(SceneOp::Set { id: 2, props: json!({"doc": web}).as_object().unwrap().clone() });
        assert_eq!(scene.html_doc(2).unwrap().profile, Profile::Web);
    }

    /// A tree claiming first-party to get first-party limits is held to the
    /// untrusted ones, and refused if it's bigger.
    #[test]
    fn a_big_tree_in_a_node_that_didnt_ask_is_refused() {
        let rows: String = (0..12_000).map(|i| format!("<p>Entry {i}</p>")).collect();
        let tree = serde_json::to_value(simplehtml::normalize_first_party(&rows)).unwrap();
        assert!(super::parse(tree.clone()).is_err());
        assert!(super::parse_as(tree, simplehtml::Profile::FirstParty).is_ok());
    }

    #[test]
    fn runs_of_text_sit_on_the_baselines_layout_gave_them() {
        let doc = super::parse(
            serde_json::to_value(simplehtml::normalize("<p>Hello <b>bold</b> world</p>")).unwrap(),
        )
        .unwrap();
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let laid = super::lay_out(&doc, 400.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        let texts: Vec<_> = laid
            .items
            .iter()
            .filter_map(|i| match i {
                super::Item::Text { rect, text, font, .. } => Some((rect.y, text.as_str(), font.weight)),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts.iter().map(|t| (t.1, t.2)).collect::<Vec<_>>(),
            [("Hello", 400), ("bold", 700), ("world", 400)]
        );
        // One line: about the same top (each face puts its baseline its own
        // way, so the tops differ a little where the baselines don't).
        assert!(texts.iter().all(|t| (t.0 - texts[0].0).abs() < 1.0), "{texts:?}");
        let b = cache.baseline(
            &mut fonts,
            &simplehtml::layout::Font {
                family: simplehtml::style::Family::Sans,
                size: 16.0,
                weight: 400,
                italic: false,
            },
        );
        assert!((12.0..20.0).contains(&b), "{b}");
    }

    #[test]
    fn a_font_weight_is_for_our_own_font_at_normal_weight() {
        use simplehtml::style::Family;
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let mut widths = |cache: &mut super::Cache| {
            [(Family::Sans, 400), (Family::Sans, 700), (Family::Arial, 400), (Family::Mono, 400)].map(
                |(family, weight)| {
                    let f = simplehtml::layout::Font { family, size: 16.0, weight, italic: false };
                    cache.width(&mut fonts, "harbour", &f)
                },
            )
        };
        let usual = widths(&mut cache);
        assert!(!cache.set_regular(400), "no change");
        assert!(cache.set_regular(600));
        let heavy = widths(&mut cache);
        assert!(heavy[0] > usual[0], "{heavy:?} {usual:?}");
        assert_eq!(heavy[1..], usual[1..]);
        assert!(cache.set_regular(400));
        assert_eq!(widths(&mut cache), usual);
    }

    /// A page's words measured ahead on threads (#1038) give the layout the
    /// same widths it would measure itself: the page comes out the same.
    #[test]
    fn a_page_measured_ahead_on_threads_lays_out_the_same() {
        let path =
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/html/corpus/mail/cerberus-fluid.html");
        let doc = std::sync::Arc::new(simplehtml::normalize(&std::fs::read_to_string(path).unwrap()));
        let mut fonts = crate::fonts::ui_only();
        let none = |_: &str| None;
        let usual = super::lay_out(
            &doc,
            600.0,
            &none,
            &mut fonts,
            &mut super::Cache::default(),
            &mut Default::default(),
        );

        let mut pool = None;
        let mut cache = super::Cache::default();
        let measured = cache.measure_ahead(&mut pool, &fonts, &doc, 600.0);
        assert!(measured >= super::AHEAD_LEAST, "{measured} words");
        assert!(pool.is_some(), "the pool is made for the first page that needs it");
        assert_eq!(cache.measure_ahead(&mut pool, &fonts, &doc, 600.0), 0, "measured already");
        let ahead = super::lay_out(&doc, 600.0, &none, &mut fonts, &mut cache, &mut Default::default());
        assert_eq!(ahead.items, usual.items);
        assert_eq!(ahead.height, usual.height);

        // A small page stays on this thread.
        let small = std::sync::Arc::new(simplehtml::normalize(
            "<p>A few words, measured as layout asks for them.</p>",
        ));
        let mut pool = None;
        assert_eq!(super::Cache::default().measure_ahead(&mut pool, &fonts, &small, 600.0), 0);
        assert!(pool.is_none());
    }

    #[test]
    fn words_measure_the_same_as_in_a_buffer() {
        // Words from the corpus, and some awkward ones: other scripts,
        // emoji, combining marks, tabs, spaces of other kinds, nothing.
        let mut words: Vec<String> = Vec::new();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/html/corpus/mail");
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "html")).take(12) {
            let html = std::fs::read_to_string(f).unwrap();
            let text: String =
                html.split('<').map(|t| t.split_once('>').map_or(t, |(_, after)| after)).collect();
            words.extend(text.split_whitespace().take(60).map(str::to_owned));
        }
        for w in [
            "",
            "a",
            "Hello,",
            "naïve",
            "e\u{301}",
            "שלום",
            "مرحبا",
            "日本語の文",
            "👍🏽",
            "a\tb",
            "x\u{a0}y",
            "co\u{ad}operate",
            "ﬁne",
            "WWWWWWWWWW",
            "1,234.56",
        ] {
            words.push(w.to_owned());
        }
        let mut fonts = crate::fonts::ui_only();
        assert!(words.len() > 300, "{} words", words.len());
        let mut shaper = super::Shaper::default();
        let mut cache = super::Cache::default();
        use simplehtml::style::Family;
        for family in [
            Family::Sans,
            Family::Serif,
            Family::Mono,
            Family::Arial,
            Family::Times,
            Family::Courier,
            Family::Georgia,
            Family::Calibri,
            Family::Cambria,
        ] {
            for (size, weight, italic) in
                [(9.0, 400, false), (16.0, 700, false), (13.5, 400, true), (31.0, 400, false)]
            {
                let f = simplehtml::layout::Font { family, size, weight, italic };
                let font = cache.font(&f);
                for w in &words {
                    let buffer = super::line(&mut fonts, w, &font);
                    let want = buffer.layout_runs().map(|r| r.line_w).fold(0.0, f32::max);
                    let got = shaper.width(&mut fonts, w, &font);
                    assert_eq!(got.to_bits(), want.to_bits(), "{w:?} in {f:?}: {got} vs {want}");
                }
            }
        }
    }

    #[test]
    fn a_resize_measures_no_text_it_hasnt_seen() {
        // Lines' words change with the width, so measuring each run of text
        // as a whole shaped every line again on every frame (#593). Runs are
        // as wide as layout measured them, and no narrower than drawn.
        let html = "<body style='margin:0'><p>The quick brown fox jumps over the lazy dog, again and \
                    again, until the line wraps somewhere new at every width it is given.</p>\
                    <p style='letter-spacing:-2px'>Tight letters that layout sets closer than drawn.</p>\
                    <p style='letter-spacing:3px'>Loose letters set wider apart.</p></body>";
        let doc = super::parse(serde_json::to_value(simplehtml::normalize(html)).unwrap()).unwrap();
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let mut kept = Default::default();
        let first = super::lay_out(&doc, 600.0, &|_| None, &mut fonts, &mut cache, &mut kept);
        let measured = cache.words;
        let mut frames = vec![first];
        for w in (300..600).rev().step_by(7) {
            frames.push(super::lay_out(&doc, w as f32, &|_| None, &mut fonts, &mut cache, &mut kept));
        }
        assert_eq!(cache.words, measured, "the resize measured nothing new");
        for laid in &frames {
            for i in &laid.items {
                let super::Item::Text { rect, text, font, .. } = i else { continue };
                let drawn =
                    super::line(&mut fonts, text, font).layout_runs().map(|r| r.line_w).fold(0.0, f32::max);
                assert!(rect.w >= drawn, "{text:?} drawn {drawn} wide in {rect:?}");
            }
        }
    }

    /// What `html` draws, 400 wide.
    fn items(html: &str) -> Vec<super::Item> {
        let doc = super::parse(serde_json::to_value(simplehtml::normalize(html)).unwrap()).unwrap();
        let (mut fonts, mut cache) = (crate::fonts::ui_only(), super::Cache::default());
        super::lay_out(&doc, 400.0, &|_| None, &mut fonts, &mut cache, &mut Default::default()).items
    }

    #[test]
    fn a_button_padded_by_its_border_has_round_corners() {
        // Its sides aren't as wide as each other, and square bars for them
        // covered the round fill (#534).
        let button = |fill: &str| {
            items(&format!(
                "<body style='margin:0'><a style='display:inline-block;border-radius:6px;background:{fill};\
                 border:solid #3869d4;border-width:10px 18px'>Go</a></body>"
            ))
        };
        let quads =
            |items: &[super::Item]| items.iter().filter(|i| matches!(i, super::Item::Quad { .. })).count();
        let one = button("#3869d4");
        assert_eq!(quads(&one), 1, "{one:?}");
        assert!(matches!(one[0], super::Item::Quad { radius: 6.0, square: 0, .. }));
        assert_eq!(quads(&button("#ffffff")), 5, "its border shows on another colour");
    }

    #[test]
    fn a_missing_picture_draws_a_box_unless_its_a_spacer() {
        // Hacker News indents replies with pictures 1 px high.
        // Both one that names no picture and one whose picture hasn't come.
        let style =
            crate::style::Scope::system(std::sync::Arc::new(crate::style::Sheet::system()), false).root(None);
        let boxes = |img: &str| {
            let doc = super::parse(serde_json::to_value(simplehtml::normalize(img)).unwrap()).unwrap();
            let (mut fonts, mut cache) = (crate::fonts::ui_only(), super::Cache::default());
            let laid =
                super::lay_out(&doc, 400.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
            let mut layer = crate::scene::Layer::default();
            let view = crate::scene::Rect { x: 0.0, y: 0.0, w: 400.0, h: 400.0 };
            super::draw(1, &protocol::Props::default(), Some(&laid), view, view, &style, &mut layer);
            layer.quads.len()
        };
        for src in ["", "src='https://a.example/s.gif'"] {
            assert_eq!(boxes(&format!("<img {src} width=40 height=30>")), 1, "{src}");
            assert_eq!(boxes(&format!("<img {src} width=40 height=1>")), 0, "{src}");
        }
    }

    #[test]
    fn a_box_over_two_lines_is_round_at_its_two_ends() {
        let items = items(
            "<body style='margin:0;width:200px'><span style='border:2px solid #d0342c;border-radius:8px'>\
             a marked part that goes on over the end of the line</span></body>",
        );
        let parts: Vec<_> = items
            .windows(3)
            .filter_map(|w| match w {
                [
                    super::Item::Clip(c),
                    super::Item::Quad { rect, border_width, square, .. },
                    super::Item::EndClip,
                ] => Some((*c, *rect, *border_width, *square)),
                _ => None,
            })
            .collect();
        assert!(parts.len() >= 2, "{items:?}");
        let (first, last) = (parts[0], parts[parts.len() - 1]);
        // Its open side is past the cut, and the other isn't.
        assert!(first.1.x == first.0.x && first.1.x + first.1.w > first.0.x + first.0.w + first.2);
        assert!(last.1.x < last.0.x - last.2 && last.1.x + last.1.w == last.0.x + last.0.w);
        assert_eq!((first.3, last.3), (0b0110, 0b1001), "square where it goes on");
    }

    #[test]
    fn a_summarys_marker_is_a_triangle_a_font_has() {
        let html = "<body style='margin:0;font:20px/30px Arial'><details open><summary>A</summary>▸</details>\
                    <details><summary>B</summary></details></body>";
        let mut fonts = crate::fonts::ui_only();
        let texts: Vec<_> = items(html)
            .into_iter()
            .filter_map(|i| match i {
                super::Item::Text { rect, text, font, .. } => Some((rect, text, font)),
                _ => None,
            })
            .collect();
        let names: Vec<_> = texts.iter().map(|t| t.1.as_str()).collect();
        assert_eq!(names, ["▼", "A", "▸", "▶", "B"], "one in the page's text is left as it is");
        for (rect, text, font) in [&texts[0], &texts[3]] {
            let line = super::line(&mut fonts, text, font);
            let run = line.layout_runs().next().unwrap();
            let glyph = run.glyphs[0].physical((0.0, 0.0), 1.0).cache_key;
            let at = glyphon::SwashCache::new().get_image_uncached(&mut fonts, glyph).unwrap().placement;
            assert_ne!(glyph.glyph_id, 0, "{text} is in the font");
            // Within a pixel of 0.66 em (13 px), from the left, its middle on
            // the line's: a third of an em above the baseline, near 15.
            assert!((rect.x + at.left as f32).abs() <= 1.0, "{text} starts at {}", rect.x + at.left as f32);
            assert!((11..=14).contains(&at.width), "{text} is {} wide", at.width);
            let middle = rect.y + run.line_y - at.top as f32 + at.height as f32 / 2.0;
            let line_top = if *text == "▼" { 0.0 } else { 60.0 };
            assert!((middle - line_top - 15.0).abs() <= 2.0, "{text}'s middle is at {middle}");
        }
    }

    #[test]
    fn letter_spacing_is_drawn_as_wide_as_layout_measured_it() {
        // Layout left room for it, and the renderer drew the letters close
        // together at the room's start (#534).
        let html = "<body style='margin:0'><p style='letter-spacing:3px'>Loose letters</p>\
                    <p style='letter-spacing:-1px'>Tight letters</p><p>Letters</p>\
                    <table width='600'><tr><td>Wide</td></tr></table></body>";
        let doc = super::parse(serde_json::to_value(simplehtml::normalize(html)).unwrap()).unwrap();
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        for (view, zoom) in [(600.0, 1.0), (450.0, 0.75)] {
            let laid = super::lay_out(&doc, view, &|_| None, &mut fonts, &mut cache, &mut Default::default());
            let spacing: Vec<f32> = laid
                .items
                .iter()
                .filter_map(|i| {
                    let super::Item::Text { rect, text, font, .. } = i else { return None };
                    let drawn =
                        super::line(&mut fonts, text, font).layout_runs().map(|r| r.line_w).sum::<f32>();
                    let room = rect.w - font.size;
                    assert!((drawn - room).abs() < 0.5, "{text:?} drawn {drawn} wide, laid out {room}");
                    Some(font.letter_spacing)
                })
                .collect();
            assert_eq!(spacing, [3.0 * zoom, -zoom, 0.0, 0.0], "in a view {view} wide");
        }
    }

    #[test]
    fn a_links_words_make_its_lines_and_lines_over_each_other_meet() {
        let word = |x, y, w| simplehtml::layout::Rect { x, y, w, h: 16.0 };
        // Two lines of two words, 4 px between them, then a line that's off to the side.
        let boxes = [
            word(50.0, 0.0, 40.0),
            word(95.0, 0.0, 40.0),
            word(0.0, 20.0, 30.0),
            word(35.0, 20.0, 60.0),
            word(300.0, 40.0, 20.0),
        ];
        let lines = super::link_lines(&boxes);
        assert_eq!(lines.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        let (over, under) = (lines[0][0], lines[0][1]);
        assert_eq!((over.x, over.y, over.w), (48.0, -2.0, 89.0));
        assert_eq!((under.x, under.w, under.y + under.h), (-2.0, 99.0, 38.0));
        assert_eq!((over.y + over.h, under.y), (18.0, 18.0), "they meet halfway");
        assert!(super::link_lines(&[]).is_empty());
    }

    /// A clicked link's ring, on one line and wrapped, as a PNG in `$HTML_SHOTS`.
    #[test]
    #[ignore = "writes a picture to $HTML_SHOTS"]
    fn link_ring_shots() {
        let html = "<body style='margin:20px;font:16px sans-serif;line-height:1.5'><p>Read \
            <a href='https://a.example/'>all of the news from the river</a> today.</p><p>Trams are back, and \
            <a href='https://b.example/'>the whole timetable for the riverside line, with the new night \
            service on Fridays and Saturdays, is on the operator's own page</a> now.</p>\
            <p>It is a good day to <a href='https://c.example/'>take a tram</a>.</p></body>";
        let doc = super::parse(serde_json::to_value(simplehtml::normalize(html)).unwrap()).unwrap();
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let laid = super::lay_out(&doc, 380.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        for i in 0..laid.links.len() {
            let props = serde_json::json!({"_focus": true, "_link": i});
            picture_with(
                &laid,
                props.as_object().unwrap(),
                380.0,
                laid.height,
                false,
                &format!("ring-{i}.png"),
            );
        }
    }

    #[test]
    fn a_page_wider_than_its_view_is_shown_smaller_to_fit() {
        let html = "<body style='margin:0'><table width='600' cellpadding='0' cellspacing='0'><tr>\
                    <td><a href='https://x.example'>A link</a> in a wide email</td></tr></table></body>";
        let doc = super::parse(serde_json::to_value(simplehtml::normalize(html)).unwrap()).unwrap();
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let wide = super::lay_out(&doc, 800.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        let narrow = super::lay_out(&doc, 400.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        let size = |l: &super::Laid| {
            l.items.iter().find_map(|i| match i {
                super::Item::Text { font, .. } => Some(font.size),
                _ => None,
            })
        };
        assert_eq!(size(&wide), Some(16.0), "where it fits, its own size");
        let s = size(&narrow).unwrap() / 16.0;
        assert!(s <= 400.0 / 600.0 && s > 400.0 / 600.0 - 1.0 / 32.0, "about two thirds: {s}");
        assert!((narrow.height - wide.height * s).abs() < 0.5);
        let link = narrow.links[0].rects[0];
        assert!(link.x + link.w <= 400.0, "and its links where they're drawn: {link:?}");
        // A little narrower, it's shown at the same size: zoom goes in steps, so
        // frames of a resize share their text's sizes.
        let near = super::lay_out(&doc, 398.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        assert_eq!(size(&near), size(&narrow));
        // Never smaller than half.
        let tiny = super::lay_out(&doc, 200.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        assert_eq!(size(&tiny), Some(16.0 * super::MIN_ZOOM));
    }

    #[test]
    fn right_to_left_runs_start_where_layout_put_them() {
        // #526: each run's rectangle is wider than its text, and text drawn
        // at its natural alignment sat at that rectangle's right edge when
        // right-to-left, past where layout put it and off the page.
        let doc = serde_json::to_value(simplehtml::normalize("<p dir='rtl'>مرحبا بكم</p>")).unwrap();
        let mut scene = Scene::new();
        let props = |v: serde_json::Value| v.as_object().unwrap().clone();
        scene.apply_all([
            SceneOp::Create {
                id: 1,
                kind: NodeKind::Vstack,
                props: props(json!({"x": 0, "y": 0, "w": 300, "h": 200})),
            },
            SceneOp::Insert { parent: ROOT, child: 1, index: usize::MAX },
            SceneOp::Create { id: 2, kind: NodeKind::Html, props: props(json!({"doc": doc})) },
            SceneOp::Insert { parent: 1, child: 2, index: usize::MAX },
        ]);
        crate::layout::Layout::new(crate::fonts::ui_only()).run(&mut scene);
        let list = scene.draw_list();
        let texts: Vec<_> = list.layers.iter().flat_map(|l| l.texts.iter()).collect();
        assert!(!texts.is_empty());
        assert!(texts.iter().all(|t| t.align == crate::scene::Align::FlushLeft), "{texts:?}");
    }

    #[test]
    fn a_page_has_an_accessibility_tree_where_its_drawn() {
        let html = "<body style='margin:0'><table width='600'><tr><td><h1>Hi</h1>\
                    <a href='https://x.example'>Read more</a></td></tr></table></body>";
        let doc = super::parse(serde_json::to_value(simplehtml::normalize(html)).unwrap()).unwrap();
        let mut fonts = crate::fonts::ui_only();
        let laid = super::lay_out(
            &doc,
            300.0,
            &|_| None,
            &mut fonts,
            &mut super::Cache::default(),
            &mut Default::default(),
        );
        let tree = laid.accessibility();
        let link = tree.iter().find(|n| n.role == simplehtml::Role::Link).expect("the link");
        assert_eq!(
            (link.name.as_deref(), link.href.as_deref()),
            (Some("Read more"), Some("https://x.example"))
        );
        // Shown at half size to fit, and its bounds with it.
        let b = link.bounds.unwrap();
        assert!(b.x + b.w <= 300.0, "{b:?}");
        assert!(tree.iter().any(|n| n.role == simplehtml::Role::Heading(1)));
        assert!(
            !tree.iter().any(|n| n.role == simplehtml::Role::LayoutTable),
            "the layout table reads as what it holds"
        );
    }

    /// A tree that makes layout run away: each div lists the next one twice,
    /// so 41 nodes are 2^40 paragraphs. `parse` refuses a tree whose nodes
    /// share children, so it's laid out as built.
    fn runaway() -> std::sync::Arc<simplehtml::Doc> {
        let mut doc = simplehtml::normalize("<div><p>A paragraph of a page that never ends.</p></div>");
        let div = doc.nodes.iter().skip(1).position(|n| n.children.len() == 1).unwrap() + 1;
        let p = doc.nodes[div].children[0] as usize;
        let (div_node, p_node, text) = (
            doc.nodes[div].clone(),
            doc.nodes[p].clone(),
            doc.nodes[doc.nodes[p].children[0] as usize].clone(),
        );
        doc.nodes.truncate(1);
        doc.nodes[0].children = vec![1];
        for i in 1..=40u32 {
            doc.nodes.push(simplehtml::Node { children: vec![i + 1, i + 1], ..div_node.clone() });
        }
        doc.nodes.push(simplehtml::Node { children: vec![42], ..p_node });
        doc.nodes.push(text);
        std::sync::Arc::new(doc)
    }

    #[test]
    fn a_page_cut_short_says_so_under_what_it_shows() {
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let laid =
            super::lay_out(&runaway(), 600.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        let note = laid.items.iter().rev().find_map(|i| match i {
            super::Item::Text { rect, text, .. } if text == super::CUT_SHORT => Some(*rect),
            _ => None,
        });
        let note = note.expect("the note");
        assert!(note.y + note.h <= laid.height, "inside the page: {note:?} in {}", laid.height);
        let last_text = laid.items.iter().rev().find_map(|i| match i {
            super::Item::Text { rect, text, .. } if text != super::CUT_SHORT => Some(*rect),
            _ => None,
        });
        assert!(last_text.unwrap().y < note.y, "under what it shows");
        let narrow =
            super::lay_out(&runaway(), 360.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        assert!(narrow.wide <= 360.0, "the note fits a narrow view: {}", narrow.wide);
        // A page that isn't cut short has no note.
        let doc = super::parse(serde_json::to_value(simplehtml::normalize("<p>Hi</p>")).unwrap()).unwrap();
        let laid = super::lay_out(&doc, 600.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        assert!(
            !laid
                .items
                .iter()
                .any(|i| matches!(i, super::Item::Text { text, .. } if text == super::CUT_SHORT))
        );
    }

    /// `laid` drawn `w` by `h` on white, its top or its bottom, to a PNG
    /// `name` in `$HTML_SHOTS`.
    fn picture(laid: &super::Laid, w: f32, h: f32, bottom: bool, name: &str) {
        picture_with(laid, &protocol::Props::default(), w, h, bottom, name);
    }

    /// `picture`, of a node with props `p`.
    fn picture_with(laid: &super::Laid, p: &protocol::Props, w: f32, h: f32, bottom: bool, name: &str) {
        let out = std::path::PathBuf::from(std::env::var("HTML_SHOTS").expect("HTML_SHOTS"));
        std::fs::create_dir_all(&out).unwrap();
        let style =
            crate::style::Scope::system(std::sync::Arc::new(crate::style::Sheet::system()), false).root(None);
        let mut layer = crate::scene::Layer::default();
        let view = crate::scene::Rect { x: 0.0, y: 0.0, w, h };
        layer.quads.push(super::plain(view, crate::scene::Rgba([255, 255, 255, 255]), view));
        let y = if bottom { h - laid.height } else { 0.0 };
        let at = crate::scene::Rect { x: 0.0, y, w, h: laid.height };
        super::draw(1, p, Some(laid), at, view, &style, &mut layer);
        let list = crate::scene::DrawList { layers: vec![layer], ..Default::default() };
        let img = crate::headless::render(&list, w as u32, h as u32, 2.0).unwrap();
        img.save_png(&out.join(name)).unwrap();
    }

    /// The end of a page cut short, and a page shown as text, as PNGs in
    /// `$HTML_SHOTS`: `HTML_SHOTS=/tmp/shots cargo test -p compositor html::tests -- --ignored`.
    #[test]
    #[ignore = "writes pictures to look at"]
    fn safety_net_pictures() {
        let mut fonts = crate::fonts::ui_only();
        let mut cache = super::Cache::default();
        let laid =
            super::lay_out(&runaway(), 480.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        picture(&laid, 480.0, 240.0, true, "cut-short.png");
        let doc = simplehtml::normalize(
            "<h1>Winter sale</h1><p>Everything in the shop is <b>half price</b> this week.<br>Ends Sunday.</p>\
             <table><tr><td>Boots</td><td>$40</td></tr><tr><td>Scarves</td><td>$12</td></tr></table>\
             <p><a href='https://shop.example'>Shop now</a></p>",
        );
        let text = std::sync::Arc::new(super::plain_page(&doc));
        let laid = super::lay_out(&text, 480.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
        picture(&laid, 480.0, 300.0, false, "as-text.png");
    }

    /// Draws the simplehtml corpus's pages to PNGs in `$HTML_SHOTS`, to look at:
    /// `HTML_SHOTS=/tmp/shots cargo test -p compositor html::tests -- --ignored`.
    #[test]
    #[ignore = "writes pictures to look at"]
    fn corpus_pictures() {
        let out = std::path::PathBuf::from(std::env::var("HTML_SHOTS").expect("HTML_SHOTS"));
        std::fs::create_dir_all(&out).unwrap();
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/html/corpus");
        for name in ["mail/newsletter", "mail/reply", "help/sample"] {
            let html = std::fs::read_to_string(corpus.join(format!("{name}.html"))).unwrap();
            for width in [360u32, 640] {
                let doc = serde_json::to_value(simplehtml::normalize(&html)).unwrap();
                let mut scene = Scene::new();
                let props = |v: serde_json::Value| v.as_object().unwrap().clone();
                scene.apply_all([
                    SceneOp::Create {
                        id: 1,
                        kind: NodeKind::Vstack,
                        props: props(json!({"x": 0, "y": 0, "w": width, "h": 1400})),
                    },
                    SceneOp::Insert { parent: ROOT, child: 1, index: usize::MAX },
                    SceneOp::Create { id: 2, kind: NodeKind::Html, props: props(json!({"doc": doc})) },
                    SceneOp::Insert { parent: 1, child: 2, index: usize::MAX },
                ]);
                let mut layout = crate::layout::Layout::new(crate::fonts::ui_only());
                layout.run(&mut scene);
                let img = crate::headless::render(&scene.draw_list(), width, 1400, 1.0).unwrap();
                img.save_png(&out.join(format!("{}-{width}.png", name.replace('/', "-")))).unwrap();
            }
        }
    }
}
