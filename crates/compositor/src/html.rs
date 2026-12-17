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
use glyphon::{AttrsList, Buffer, FontSystem, LayoutLine, Metrics, ShapeLine, Shaping, Wrap};
use protocol::{NodeId, Props};
use rustc_hash::FxHashMap;
use serde_json::Value;
use simplehtml::layout::{self as hl, Measure, Paint};
use simplehtml::style::{BorderStyle, Family};
use simplehtml::{Doc, Limits};

use crate::scene::{Align, ImageItem, Layer, QuadItem, Rect, Rgba, TextItem};
use crate::style::{Font, Style};

/// A node's `doc` prop as a tree, if it is one and within the limits, taken
/// as untrusted whatever it says ([`parse_as`]).
pub fn parse(value: Value) -> Result<Arc<Doc>, String> {
    parse_as(value, false)
}

/// [`parse`], keeping a first-party tree first-party only if `first_party`:
/// the node asked for one (its `firstParty` prop). What made the tree can't
/// choose: a mail worker's tree that says it's first-party, in Mail's node,
/// is taken as untrusted, and held to the untrusted limits.
pub fn parse_as(value: Value, first_party: bool) -> Result<Arc<Doc>, String> {
    let mut doc: Doc = serde_json::from_value(value).map_err(|e| format!("html: {e}"))?;
    if doc.version != simplehtml::VERSION {
        return Err(format!("html: version {} (this compositor reads {})", doc.version, simplehtml::VERSION));
    }
    if !first_party {
        doc.demote();
    }
    doc.validate(&Limits::of(doc.profile)).map_err(|e| format!("html: {e}"))?;
    Ok(Arc::new(doc))
}

/// How big an html node's text is, as a share of its own size (`textScale`).
pub fn text_scale(p: &Props) -> f32 {
    p.get("textScale").and_then(Value::as_f64).map_or(1.0, |s| s.clamp(0.5, 3.0) as f32)
}

/// `doc` with its text `scale` times its size, boxes and pictures as they
/// are: unlike a zoom, it works in an email of a fixed width, which is
/// already shown as big as fits.
pub fn with_text_scale(doc: &Doc, scale: f32) -> Doc {
    let mut doc = doc.clone();
    for s in &mut doc.styles {
        s.font_size *= scale;
        if let simplehtml::style::LineHeight::Px(h) = &mut s.line_height {
            *h *= scale;
        }
    }
    doc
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
    },
    /// What follows, to the matching `EndClip`, is cut to `rect`.
    Clip(Rect),
    EndClip,
}

/// A link's boxes, in the node's coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkBox {
    /// Its index in the document's `links`, or `simplehtml::layout::TOGGLE`
    /// for a `<details>`'s summary, or `simplehtml::layout::COMMAND` for a
    /// button with a command.
    pub link: u32,
    /// The node that's the link (or the summary).
    pub node: simplehtml::NodeId,
    pub rects: Vec<Rect>,
}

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
    /// The page in a dark theme's colours, made the first time it's drawn
    /// in one (a first-party page: see [`Laid::for_theme`]).
    pub dark: std::sync::OnceLock<Box<Laid>>,
}

impl Laid {
    /// What to draw for a page in a theme whose text is `style`'s: a
    /// first-party page (an app's help) follows the theme, so in a dark one
    /// its colours are turned dark ([`Laid::dark`]), as it was written for a
    /// light one. Pictures and anything from outside the app (mail, feed
    /// items) stay as they are. Chosen before [`draw`], which is the same for
    /// either.
    pub fn for_theme(&self, style: &Style) -> &Laid {
        if self.doc.profile == simplehtml::Profile::FirstParty && is_light(style.color) {
            self.dark()
        } else {
            self
        }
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
                    Item::Quad { rect, color, border_color, border_width, radius } => Item::Quad {
                        rect: *rect,
                        color: dark_fill(*color),
                        border_color: dark_fill(*border_color),
                        border_width: *border_width,
                        radius: *radius,
                    },
                    Item::Text { rect, text, font, color } => Item::Text {
                        rect: *rect,
                        text: text.clone(),
                        font: font.clone(),
                        color: dark_text(*color),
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
        self.links.iter().rposition(|l| l.rects.iter().any(|r| r.contains(x, y)))
    }

    /// Link `i`'s address.
    pub fn href(&self, i: usize) -> Option<&str> {
        let l = self.links.get(i)?;
        self.doc.links.get(l.link as usize).map(String::as_str)
    }

    /// Where `#name` starts.
    pub fn anchor(&self, name: &str) -> Option<f32> {
        self.anchors.iter().find(|(n, _)| n == name).map(|(_, y)| *y)
    }

    /// The box round all of link `i`'s rectangles.
    pub fn link_bounds(&self, i: usize) -> Option<Rect> {
        let l = self.links.get(i)?;
        let mut rects = l.rects.iter();
        let first = *rects.next()?;
        Some(rects.fold(first, |a, r| a.union(r)))
    }
}

/// Most measured words kept; past it they're all let go.
const WIDTHS_MAX: usize = 32 * 1024;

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
        let list = AttrsList::new(&attrs);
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
    fn font(&mut self, f: &hl::Font) -> Font {
        let families = self
            .families
            .entry(f.family as u8)
            .or_insert_with(|| {
                let names = crate::fonts::html_families(f.family);
                names.iter().map(|n| n.to_string()).collect::<Vec<_>>().into()
            })
            .clone();
        Font { families, size: f.size, weight: f.weight, italic: f.italic, icon_gap: None }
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
        if self.words >= WIDTHS_MAX {
            self.widths.clear();
            self.words = 0;
        }
        self.widths.entry(key(f)).or_default().insert(text.to_owned(), w);
        self.words += 1;
        w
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
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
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
            Item::Image { rect, cid } if image_blob(p, cid).is_none() => {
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
    let quad = |rect: Rect, color: Rgba| Item::Quad {
        rect,
        color,
        border_color: Rgba::TRANSPARENT,
        border_width: 0.0,
        radius: 0.0,
    };
    for p in laid.paints {
        match p {
            Paint::Fill { rect: r, color, radius } => items.push(Item::Quad {
                rect: rect(r),
                color: rgba(color),
                border_color: Rgba::TRANSPARENT,
                border_width: 0.0,
                radius,
            }),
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
                    items.push(Item::Quad {
                        rect: r,
                        color: Rgba::TRANSPARENT,
                        border_color: rgba(colors[0]),
                        border_width: widths[0],
                        radius,
                    });
                    continue;
                }
                // Uneven sides: a bar for each.
                let [t, rt, b, l] = widths;
                let sides = [
                    Rect { h: t, ..r },
                    Rect { x: r.x + r.w - rt, w: rt, ..r },
                    Rect { y: r.y + r.h - b, h: b, ..r },
                    Rect { w: l, ..r },
                ];
                for i in 0..4 {
                    if shown[i] {
                        items.push(quad(sides[i], rgba(colors[i])));
                    }
                }
            }
            Paint::Text { x, y, w, text, font, color, letter_spacing, node } => {
                // Layout measured the run word by word, which is what it needs:
                // shaping the whole run again cost every line of the page on
                // every frame of a resize, as each line's words change (#593).
                // Its width has letter spacing after every character, which
                // the renderer doesn't draw.
                let w = (w - letter_spacing * text.chars().count() as f32).max(0.0);
                let top = y - cache.baseline(fonts, &font);
                let f = cache.font(&font);
                // Room to spare, so the renderer never wraps what was measured
                // to fit on one line.
                let rect = Rect { x, y: top, w: w + f.size, h: (f.size * 1.3).ceil() };
                sources.push((items.len() as u32, node));
                items.push(Item::Text { rect, text, font: f, color: rgba(color) });
            }
            Paint::Image { rect: r, node, .. } => items.push(match cid(node) {
                Some(cid) => Item::Image { rect: rect(r), cid },
                None => Item::Quad {
                    rect: rect(r),
                    color: IMAGE_FILL,
                    border_color: IMAGE_EDGE,
                    border_width: 1.0,
                    radius: 0.0,
                },
            }),
            Paint::Background { clip, rect: r, repeat, node, .. } => {
                if let Some(cid) = cid(node) {
                    background(&mut items, rect(clip), rect(r), repeat, &cid);
                }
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
            .map(|l| LinkBox { link: l.link, node: l.node, rects: l.rects.into_iter().map(rect).collect() })
            .collect(),
        anchors: laid.anchors,
        boxes,
        wide: 0.0,
        truncated: laid.truncated,
        cut_offs: laid.cut_offs,
        partial: laid.partial,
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
        Item::Quad { rect, .. } | Item::Image { rect, .. } => {
            r.max(clips.last().map_or(rect.x + rect.w, |&c| c.min(rect.x + rect.w)))
        }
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
/// across and down as `repeat` says, all cut to `clip`.
fn background(items: &mut Vec<Item>, clip: Rect, first: Rect, repeat: [bool; 2], cid: &str) {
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
    items.push(Item::Clip(clip));
    if nx.saturating_mul(ny) > MOST_TILES {
        let rect = Rect {
            x: if repeat[0] { clip.x } else { first.x },
            y: if repeat[1] { clip.y } else { first.y },
            w: if repeat[0] { clip.w } else { first.w },
            h: if repeat[1] { clip.h } else { first.h },
        };
        items.push(Item::Image { rect, cid: cid.to_string() });
    } else {
        for j in 0..ny {
            for i in 0..nx {
                let rect =
                    Rect { x: x0 + i as f32 * first.w, y: y0 + j as f32 * first.h, w: first.w, h: first.h };
                items.push(Item::Image { rect, cid: cid.to_string() });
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
    let quad =
        |rect| Item::Quad { rect, color, border_color: Rgba::TRANSPARENT, border_width: 0.0, radius: 0.0 };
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
    Some(tidy(&text_under(doc, node as simplehtml::NodeId), str::trim_end))
}

/// The text under node `root`, untidied (see [`plain_text`]).
fn text_under(doc: &Doc, root: simplehtml::NodeId) -> String {
    use simplehtml::Kind;
    use simplehtml::style::Display;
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
    block: Vec<simplehtml::NodeId>,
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
        use simplehtml::Kind;
        use simplehtml::style::Display;
        let n = doc.nodes.len();
        let mut flow = TextFlow { block: (0..n as u32).collect(), order: vec![0; n], breaks: Vec::new() };
        let mut seen = vec![false; n];
        let mut next = 0;
        // (node, the block it's in), each node once, as the tree may not be one.
        let mut stack = vec![(0 as simplehtml::NodeId, 0 as simplehtml::NodeId)];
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
    pub fn join(&self, a: simplehtml::NodeId, b: simplehtml::NodeId, same_line: bool) -> Join {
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
                Item::Quad { rect, border_width, radius, .. } => {
                    r(rect);
                    *border_width *= s;
                    *radius *= s;
                }
                Item::Text { rect, font, .. } => {
                    r(rect);
                    font.size *= s;
                }
                Item::Image { rect, .. } | Item::Clip(rect) => r(rect),
                Item::EndClip => {}
            }
        }
        for l in &mut self.links {
            l.rects.iter_mut().for_each(r);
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
    // theme they're given one, as a browser does.
    if laid.doc.profile != simplehtml::Profile::FirstParty
        && is_light(style.color)
        && laid.background.0[3] < 255
    {
        layer.quads.push(plain(rect, Rgba([255, 255, 255, 255]), shown));
    }
    if laid.background.0[3] > 0 {
        layer.quads.push(plain(rect, laid.background, shown));
    }
    let mut clips = vec![shown];
    for (slot, item) in laid.items.iter().enumerate() {
        let clip = *clips.last().expect("never empty");
        match item {
            Item::Quad { rect: r, color, border_color, border_width, radius } => {
                let r = at(r);
                if r.intersect(&clip).is_empty() {
                    continue;
                }
                layer.quads.push(QuadItem {
                    border_color: *border_color,
                    border_width: *border_width,
                    radius: *radius,
                    ..plain(r, *color, clip)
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
            Item::Image { rect: r, cid } => {
                let r = at(r);
                if r.intersect(&clip).is_empty() {
                    continue;
                }
                match image_blob(p, cid) {
                    Some(blob) => layer.images.push(ImageItem {
                        node: id,
                        blob: blob.to_owned(),
                        pixels: None,
                        shared: None,
                        rect: r,
                        clip,
                        radius: 0.0,
                        uv: Rect::UNIT,
                        shader: None,
                    }),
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
        for r in &l.rects {
            let ring = at(r).expand(2.0);
            layer.quads.push(QuadItem {
                border_color: style.accent,
                border_width: 2.0,
                radius: 3.0,
                ..plain(ring, Rgba::TRANSPARENT, shown)
            });
        }
    }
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
/// its pixels are ready: the desktop lists those in `_sizes`.
fn image_blob<'a>(p: &'a Props, cid: &str) -> Option<&'a str> {
    p.get("_sizes")?.as_object()?.get(cid)?;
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
    }
}

/// Whether `c` is a light colour (its relative luminance over a half): the
/// theme's text colour is, in a dark theme.
fn is_light(c: Rgba) -> bool {
    let [r, g, b, _] = c.0.map(|v| f32::from(v) / 255.0);
    0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5
}

/// A fill or border for a dark theme: a light one (a page's background, a
/// callout's, a rule) turned dark, keeping its hue; darker ones, such as a
/// code block's or a button's, stay.
fn dark_fill(c: Rgba) -> Rgba {
    let (h, s, l) = hsl(c);
    if l > 0.6 { from_hsl(h, s, 0.1 + 0.8 * (1.0 - l), c.0[3]) } else { c }
}

/// Text for a dark theme: dark text (the page's, a link's) turned light
/// enough to read on the dark fills, keeping its hue; light text (on a
/// button, in a code block) stays.
fn dark_text(c: Rgba) -> Rgba {
    let (h, s, l) = hsl(c);
    if l < 0.5 { from_hsl(h, s, (0.1 + 0.8 * (1.0 - l)).max(0.75), c.0[3]) } else { c }
}

/// `c`'s hue (degrees), saturation and lightness.
fn hsl(c: Rgba) -> (f32, f32, f32) {
    let [r, g, b] = [c.0[0], c.0[1], c.0[2]].map(|v| f32::from(v) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn from_hsl(h: f32, s: f32, l: f32, a: u8) -> Rgba {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let v = |f: f32| ((f + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgba([v(r), v(g), v(b), a])
}

#[cfg(test)]
mod tests {
    use protocol::{NodeKind, SceneOp};
    use serde_json::json;

    use crate::scene::{ROOT, Scene};

    const LISTING: &str = "<h1>Notes</h1><div data-untrusted><p>From the developer</p></div>";

    /// A background picture's copies: as many as cover the box, from where
    /// the first goes, and one stretched copy past [`super::MOST_TILES`].
    #[test]
    fn background_copies_cover_the_box() {
        use super::{Item, Rect, background};
        let rects = |clip: Rect, first: Rect, repeat: [bool; 2]| {
            let mut items = Vec::new();
            background(&mut items, clip, first, repeat, "bg");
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
        background(&mut items, clip, Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }, [true, true], "bg");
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

    /// Help pages (#741): written for a light theme, turned dark in a dark one.
    #[test]
    fn dark_colours_for_a_dark_theme_keep_their_hue() {
        use super::{Rgba, dark_fill, dark_text, is_light};
        let white = Rgba([255, 255, 255, 255]);
        assert_eq!(dark_fill(white), Rgba([26, 26, 26, 255]), "a white background is near black");
        assert_eq!(dark_text(Rgba([34, 34, 34, 128])), Rgba([202, 202, 202, 128]), "dark text is light");
        // A link stays blue, and light enough to read.
        let link = dark_text(Rgba([0, 0, 238, 255]));
        assert!(link.0[2] > link.0[0] && is_light(link), "{link:?}");
        // A button's: its blue and its white text stay as they are.
        let button = Rgba([59, 111, 216, 255]);
        assert_eq!((dark_fill(button), dark_text(white)), (button, white));
        // A light callout turns dark, still blue.
        let callout = dark_fill(Rgba([238, 244, 255, 255]));
        assert!(!is_light(callout) && callout.0[2] > callout.0[0], "{callout:?}");
        assert!(is_light(white) && !is_light(Rgba([34, 34, 34, 255])));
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

    /// A tree claiming first-party to get first-party limits is held to the
    /// untrusted ones, and refused if it's bigger.
    #[test]
    fn a_big_tree_in_a_node_that_didnt_ask_is_refused() {
        let rows: String = (0..12_000).map(|i| format!("<p>Entry {i}</p>")).collect();
        let tree = serde_json::to_value(simplehtml::normalize_first_party(&rows)).unwrap();
        assert!(super::parse(tree.clone()).is_err());
        assert!(super::parse_as(tree, true).is_ok());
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
    fn words_measure_the_same_as_in_a_buffer() {
        // Words from the corpus, and some awkward ones: other scripts,
        // emoji, combining marks, tabs, spaces of other kinds, nothing.
        let mut words: Vec<String> = Vec::new();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../simplehtml/tests/corpus/mail");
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
    fn a_pages_text_has_its_blocks_on_lines_of_their_own() {
        let doc = simplehtml::normalize(
            "<h1>Sale</h1><p>Everything <b>must</b> go.<br>Today only.</p>\
             <table><tr><td>Shoes</td><td>$5</td></tr></table><p style='display: none'>hidden</p>",
        );
        assert_eq!(super::plain_text(&doc), "Sale\n\nEverything must go.\nToday only.\n\nShoes $5");
        // A tree that isn't sound gives what it can, without panicking.
        let mut bad = doc.clone();
        bad.nodes[0].children.extend([0, 9999]);
        assert!(super::plain_text(&bad).starts_with("Sale"));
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
        let out = std::path::PathBuf::from(std::env::var("HTML_SHOTS").expect("HTML_SHOTS"));
        std::fs::create_dir_all(&out).unwrap();
        let style =
            crate::style::Scope::system(std::sync::Arc::new(crate::style::Sheet::system()), false).root(None);
        let mut layer = crate::scene::Layer::default();
        let view = crate::scene::Rect { x: 0.0, y: 0.0, w, h };
        layer.quads.push(super::plain(view, crate::scene::Rgba([255, 255, 255, 255]), view));
        let y = if bottom { h - laid.height } else { 0.0 };
        let at = crate::scene::Rect { x: 0.0, y, w, h: laid.height };
        super::draw(1, &protocol::Props::default(), Some(laid), at, view, &style, &mut layer);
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
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../simplehtml/tests/corpus");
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
