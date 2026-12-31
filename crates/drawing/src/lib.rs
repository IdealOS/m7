//! Vector pages and their writers: [`svg`], [`pdf`], [`jpeg`] and [`png`].
//!
//! A [`Page`] is shapes, text and pictures in the order they're drawn, in units
//! from its top left with y down. The compositor makes one from what it draws of a
//! canvas (`compositor::export`), so this knows nothing of nodes or styles.
//!
//! Both writers take what the other can't do and make it from what it can: SVG has
//! no conic gradients, PDF no blur, neither a repeating radial gradient that starts
//! away from its middle.

mod bitmap;
pub mod gradient;
mod pdf;
mod raster;
mod svg;

use std::sync::Arc;

use kurbo::{Affine, BezPath, Rect, Shape as _};

pub use crate::bitmap::{jpeg, png};
pub use crate::gradient::{Along, Gradient, Stop};
pub use crate::pdf::pdf;
pub use crate::svg::svg;

/// A colour in sRGB, and its alpha.
pub type Rgba = [u8; 4];

#[derive(Debug, Clone, Default)]
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Shape(Shape),
    Text(Text),
    Picture(Picture),
    Group(Group),
    /// It draws nothing: in a PDF, a click there opens `address`. An SVG leaves it out.
    Link {
        rect: Rect,
        address: String,
    },
}

/// What a shape or its line is drawn in.
#[derive(Debug, Clone, PartialEq)]
pub enum Ink {
    Solid(Rgba),
    Gradient(Arc<Gradient>),
}

/// A path filled, or drawn along.
#[derive(Debug, Clone)]
pub struct Shape {
    pub path: BezPath,
    pub ink: Ink,
    pub how: How,
    /// Its edge fades over this far each way, as CSS's blur radius.
    pub blur: f64,
}

#[derive(Debug, Clone)]
pub enum How {
    Fill { even_odd: bool },
    Stroke(kurbo::Stroke),
}

impl Shape {
    pub fn fill(path: BezPath, ink: Ink) -> Shape {
        Shape { path, ink, how: How::Fill { even_odd: false }, blur: 0.0 }
    }
}

/// A font: its file, which of the fonts in it, and how heavy, if that varies.
#[derive(Clone)]
pub struct Font {
    pub file: Arc<dyn AsRef<[u8]> + Send + Sync>,
    pub index: u32,
    pub weight: u16,
    /// Two of the same key are the same font.
    pub key: u64,
}

impl std::fmt::Debug for Font {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Font({}, {})", self.key, self.weight)
    }
}

/// A run of text in one font, on one line. A PDF has it as text; an SVG as its
/// glyphs' outlines, so it looks the same without the font.
#[derive(Debug, Clone)]
pub struct Text {
    pub text: String,
    pub font: Font,
    pub size: f64,
    pub ink: Ink,
    /// Slanted, for a font with no italic.
    pub slanted: bool,
    /// Where its baseline starts.
    pub at: (f64, f64),
    pub glyphs: Vec<Glyph>,
    /// Drawn elsewhere, as shapes: only to select and search (a PDF's text whose
    /// letters have outlines or a stroke). An SVG leaves it out.
    pub unseen: bool,
}

#[derive(Debug, Clone)]
pub struct Glyph {
    pub id: u32,
    /// From the text's start to this one's, and to the next's.
    pub x: f64,
    pub advance: f64,
    pub offset: (f64, f64),
    /// The bytes of the text it's for.
    pub range: std::ops::Range<usize>,
    /// Its outline, 1 to the em, y up. `None` for one that shows nothing.
    pub outline: Option<Arc<BezPath>>,
}

/// A picture, stretched over a rectangle.
#[derive(Debug, Clone)]
pub struct Picture {
    pub file: Arc<File>,
    pub rect: Rect,
    /// Quarter turns clockwise.
    pub turn: u8,
}

/// A picture's own file, or its pixels.
#[derive(Debug, PartialEq)]
pub enum File {
    Pixels(Pixels),
    /// A JPEG that's the right way up as it is.
    Jpeg {
        bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
}

/// RGBA, 8 bits each, not premultiplied.
#[derive(Debug, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
}

/// Which of a mask shows what's masked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskBy {
    Alpha,
    Luminance,
}

/// Things drawn as one.
#[derive(Debug, Clone)]
pub struct Group {
    pub transform: Affine,
    /// Shows only inside this (in its own units), by the even-odd rule or not.
    pub clip: Option<(BezPath, bool)>,
    pub mask: Option<(MaskBy, Vec<Item>)>,
    pub opacity: f64,
    pub blend: Blend,
    /// What's in it blends with nothing under it.
    pub isolated: bool,
    pub items: Vec<Item>,
}

impl Default for Group {
    fn default() -> Self {
        Group {
            transform: Affine::IDENTITY,
            clip: None,
            mask: None,
            opacity: 1.0,
            blend: Blend::Normal,
            isolated: false,
            items: Vec::new(),
        }
    }
}

/// How far a slanted letter leans: up one, over this.
const SLANT: f64 = 0.249_328;

impl Text {
    /// Leaning over from its baseline.
    pub(crate) fn slant(&self) -> Affine {
        Affine::new([1.0, 0.0, -SLANT, 1.0, SLANT * self.at.1, 0.0])
    }

    /// From `g`'s outline's units to the page's.
    pub fn place(&self, g: &Glyph) -> Affine {
        let (x, y) = (self.at.0 + g.x + g.offset.0, self.at.1 - g.offset.1);
        let t = Affine::new([self.size, 0.0, 0.0, -self.size, x, y]);
        if self.slanted { self.slant() * t } else { t }
    }
}

impl Picture {
    /// The transform it's drawn through, and the box it fills there.
    pub(crate) fn placed(&self) -> (Affine, Rect) {
        let r = self.rect;
        if self.turn.is_multiple_of(4) {
            return (Affine::IDENTITY, r);
        }
        let c = r.center();
        let (w, h) = if self.turn % 2 == 1 { (r.height(), r.width()) } else { (r.width(), r.height()) };
        let turn = Affine::rotate_about(f64::from(self.turn) * std::f64::consts::FRAC_PI_2, c);
        (turn, Rect::from_center_size(c, (w, h)))
    }
}

impl Item {
    /// The box round what it draws, in the units it's in.
    pub fn bounds(&self) -> Option<Rect> {
        let r = match self {
            Item::Shape(s) => {
                let line = match &s.how {
                    How::Fill { .. } => 0.0,
                    How::Stroke(k) => k.width / 2.0 * k.miter_limit.max(std::f64::consts::SQRT_2),
                };
                s.path.bounding_box().inflate(line + s.blur, line + s.blur)
            }
            Item::Text(t) => {
                let w = t.glyphs.last().map_or(0.0, |g| g.x + g.advance);
                Rect::new(t.at.0, t.at.1 - t.size, t.at.0 + w, t.at.1 + t.size * 0.3)
            }
            Item::Picture(p) => p.rect,
            Item::Link { rect, .. } => *rect,
            Item::Group(g) => {
                let all = bounds(&g.items)?;
                let shown = g.clip.as_ref().map_or(all, |(c, _)| c.bounding_box().intersect(all));
                g.transform.transform_rect_bbox(shown)
            }
        };
        (r.is_finite() && r.width() >= 0.0 && r.height() >= 0.0).then_some(r)
    }
}

/// The box round all of `items`.
pub fn bounds(items: &[Item]) -> Option<Rect> {
    items.iter().filter_map(Item::bounds).reduce(|a, b| a.union(b))
}

/// A rounded rectangle's corners' radii, across and down: top left, top right,
/// bottom right, bottom left. Too big for its sides, they shrink together until
/// they fit.
pub fn rounded(r: Rect, corners: [[f64; 2]; 4]) -> BezPath {
    if corners.iter().all(|c| c[0] <= 0.0 || c[1] <= 0.0) {
        return r.to_path(0.1);
    }
    let [a, b, c, d] = corners;
    let fits = |side: f64, sum: f64| if sum > side { side / sum } else { 1.0 };
    let k = fits(r.width(), a[0] + b[0])
        .min(fits(r.width(), c[0] + d[0]))
        .min(fits(r.height(), a[1] + d[1]))
        .min(fits(r.height(), b[1] + c[1]));
    let [tl, tr, br, bl] = corners.map(|c| [c[0] * k, c[1] * k]);
    // How far a quarter ellipse's handles are from the corner.
    const K: f64 = 1.0 - 0.552_284_8;
    let (x0, y0, x1, y1) = (r.x0, r.y0, r.x1, r.y1);
    let mut p = BezPath::new();
    p.move_to((x0 + tl[0], y0));
    p.line_to((x1 - tr[0], y0));
    p.curve_to((x1 - tr[0] * K, y0), (x1, y0 + tr[1] * K), (x1, y0 + tr[1]));
    p.line_to((x1, y1 - br[1]));
    p.curve_to((x1, y1 - br[1] * K), (x1 - br[0] * K, y1), (x1 - br[0], y1));
    p.line_to((x0 + bl[0], y1));
    p.curve_to((x0 + bl[0] * K, y1), (x0, y1 - bl[1] * K), (x0, y1 - bl[1]));
    p.line_to((x0, y0 + tl[1]));
    p.curve_to((x0, y0 + tl[1] * K), (x0 + tl[0] * K, y0), (x0 + tl[0], y0));
    p.close_path();
    p
}
