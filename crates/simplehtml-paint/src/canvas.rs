//! Drawing one layout's paints into a pixmap.

use cosmic_text::FontSystem;
use simplehtml::Rgba;
use simplehtml::layout::{Paint, Rect};
use simplehtml::style::BorderStyle;
use tiny_skia::{
    Color, FillRule, FilterQuality, LineCap, Mask, Paint as Brush, Path, PathBuilder, Pattern, PixmapMut,
    SpreadMode, Stroke, StrokeDash, Transform,
};

use crate::text::Text;
use crate::{Images, View};

/// What an image with no picture draws: a faint box, with a faint edge.
const IMAGE_FILL: Rgba = Rgba([128, 128, 128, 24]);
const IMAGE_EDGE: Rgba = Rgba([128, 128, 128, 64]);
/// Most dashes one line or border side is cut into; past that it's solid.
const MOST_DASHES: f32 = 4096.0;

/// A clip in whole device pixels: the pixels whose centres it covers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Clip {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// A rectangle in device pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Area {
    fn cut(self, o: Area) -> Option<Area> {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = ((self.x + self.w).min(o.x + o.w), (self.y + self.h).min(o.y + o.h));
        (r > x && b > y).then_some(Area { x, y, w: r - x, h: b - y })
    }

    fn skia(self) -> Option<tiny_skia::Rect> {
        tiny_skia::Rect::from_xywh(self.x, self.y, self.w, self.h)
    }
}

pub(crate) struct Canvas<'a, 'b> {
    pixmap: &'a mut PixmapMut<'b>,
    scale: f32,
    scroll: f32,
    /// The clips in force, each already cut to the one before.
    clips: Vec<Area>,
    /// The innermost clip as a mask, for shapes a rectangle can't be cut
    /// to: made when first needed.
    mask: Option<(Area, Mask)>,
}

fn color(c: Rgba) -> Color {
    Color::from_rgba8(c.0[0], c.0[1], c.0[2], c.0[3])
}

fn brush(c: Rgba) -> Brush<'static> {
    let mut b = Brush::default();
    b.set_color(color(c));
    b.anti_alias = true;
    b
}

/// A rectangle with corners rounded by `radius` (at most half a side).
fn rounded(a: Area, radius: f32) -> Option<Path> {
    let r = radius.min(a.w / 2.0).min(a.h / 2.0);
    if r <= 0.0 || !r.is_finite() {
        return Some(PathBuilder::from_rect(a.skia()?));
    }
    // How far a cubic's handles reach to look like a quarter circle.
    let k = r * 0.552_284_8;
    let (x, y, right, bottom) = (a.x, a.y, a.x + a.w, a.y + a.h);
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(right - r, y);
    p.cubic_to(right - r + k, y, right, y + r - k, right, y + r);
    p.line_to(right, bottom - r);
    p.cubic_to(right, bottom - r + k, right - r + k, bottom, right - r, bottom);
    p.line_to(x + r, bottom);
    p.cubic_to(x + r - k, bottom, x, bottom - r + k, x, bottom - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}

fn shown(widths: [f32; 4], colors: [Rgba; 4], styles: [BorderStyle; 4], i: usize) -> bool {
    widths[i] > 0.0 && styles[i] != BorderStyle::None && colors[i].0[3] > 0
}

/// The dash pattern for a `style` line `width` thick, or None for solid.
fn dash(style: BorderStyle, width: f32) -> Option<(StrokeDash, LineCap)> {
    match style {
        // Round dots a line wide, with a gap as wide between them.
        BorderStyle::Dotted => Some((StrokeDash::new(vec![0.0, width * 2.0], 0.0)?, LineCap::Round)),
        BorderStyle::Dashed => Some((StrokeDash::new(vec![width * 3.0, width * 3.0], 0.0)?, LineCap::Butt)),
        _ => None,
    }
}

impl<'a, 'b> Canvas<'a, 'b> {
    pub(crate) fn new(pixmap: &'a mut PixmapMut<'b>, view: View) -> Canvas<'a, 'b> {
        let whole = Area { x: 0.0, y: 0.0, w: pixmap.width() as f32, h: pixmap.height() as f32 };
        Canvas { pixmap, scale: view.scale, scroll: view.scroll, clips: vec![whole], mask: None }
    }

    /// `r`, in CSS pixels on the page, in device pixels.
    fn area(&self, r: Rect) -> Area {
        let s = self.scale;
        Area { x: r.x * s, y: (r.y - self.scroll) * s, w: r.w * s, h: r.h * s }
    }

    fn clip(&self) -> Area {
        *self.clips.last().expect("the whole pixmap is always a clip")
    }

    fn is_cut(&self) -> bool {
        self.clips.len() > 1
    }

    /// Make `mask` the innermost clip's, if there is a clip but the
    /// pixmap's edge. False when that clip is empty, so nothing shows.
    fn masked(&mut self) -> bool {
        let clip = self.clip();
        if clip.w <= 0.0 || clip.h <= 0.0 {
            return false;
        }
        if self.is_cut() && self.mask.as_ref().is_none_or(|(a, _)| *a != clip) {
            let (Some(mut mask), Some(r)) =
                (Mask::new(self.pixmap.width(), self.pixmap.height()), clip.skia())
            else {
                return false;
            };
            mask.fill_path(&PathBuilder::from_rect(r), FillRule::Winding, true, Transform::identity());
            self.mask = Some((clip, mask));
        }
        true
    }

    /// Fill the whole pixmap with `c`, over what's there.
    pub(crate) fn background(&mut self, c: Rgba) {
        if c.0[3] == 0 {
            return;
        }
        let whole = self.clips[0];
        self.fill_area(whole, &brush(c));
    }

    /// Fill `a`, cut to the clip. As a path, not with `fill_rect`: in a
    /// debug build, tiny-skia 0.11's anti-aliased `fill_rect` asserts on a
    /// rectangle that covers parts of only two pixels across.
    fn fill_area(&mut self, a: Area, b: &Brush) {
        if let Some(r) = a.cut(self.clip()).and_then(Area::skia) {
            self.pixmap.fill_path(
                &PathBuilder::from_rect(r),
                b,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    fn fill_path(&mut self, path: &Path, rule: FillRule, b: &Brush) {
        if self.masked() {
            let mask = self.mask.as_ref().filter(|_| self.clips.len() > 1).map(|(_, m)| m);
            self.pixmap.fill_path(path, b, rule, Transform::identity(), mask);
        }
    }

    fn stroke_path(&mut self, path: &Path, stroke: &Stroke, b: &Brush) {
        if self.masked() {
            let mask = self.mask.as_ref().filter(|_| self.clips.len() > 1).map(|(_, m)| m);
            self.pixmap.stroke_path(path, b, stroke, Transform::identity(), mask);
        }
    }

    fn fill(&mut self, a: Area, c: Rgba, radius: f32) {
        if c.0[3] == 0 {
            return;
        }
        let b = brush(c);
        if radius * self.scale > 0.0 {
            if let Some(path) = rounded(a, radius * self.scale) {
                self.fill_path(&path, FillRule::Winding, &b);
            }
        } else {
            self.fill_area(a, &b);
        }
    }

    /// A line `w` thick along the middle of `a`, the long way, in `style`.
    fn styled_bar(&mut self, a: Area, c: Rgba, style: BorderStyle) {
        let across = a.w >= a.h;
        let w = if across { a.h } else { a.w };
        let Some((dash, cap)) = dash(style, w) else {
            return self.fill(a, c, 0.0);
        };
        if (if across { a.w } else { a.h }) / (w * 2.0) > MOST_DASHES {
            return self.fill(a, c, 0.0);
        }
        let mut p = PathBuilder::new();
        if across {
            // Round caps reach past the ends: start and end half a dot in.
            let inset = if cap == LineCap::Round { w / 2.0 } else { 0.0 };
            p.move_to(a.x + inset, a.y + w / 2.0);
            p.line_to(a.x + a.w - inset, a.y + w / 2.0);
        } else {
            let inset = if cap == LineCap::Round { w / 2.0 } else { 0.0 };
            p.move_to(a.x + w / 2.0, a.y + inset);
            p.line_to(a.x + w / 2.0, a.y + a.h - inset);
        }
        if let Some(path) = p.finish() {
            let stroke = Stroke { width: w, line_cap: cap, dash: Some(dash), ..Stroke::default() };
            self.stroke_path(&path, &stroke, &brush(c));
        }
    }

    fn border(
        &mut self,
        a: Area,
        widths: [f32; 4],
        colors: [Rgba; 4],
        styles: [BorderStyle; 4],
        radius: f32,
    ) {
        let s = self.scale;
        let shown: [bool; 4] = std::array::from_fn(|i| shown(widths, colors, styles, i));
        let even = shown.iter().all(|&s| s)
            && widths.iter().all(|&w| w == widths[0])
            && colors.iter().all(|&c| c == colors[0]);
        if even {
            let (w, c, style) = (widths[0] * s, colors[0], styles[0]);
            let same_style = styles.iter().all(|&st| st == style);
            match dash(style, w).filter(|_| same_style) {
                Some((dash, cap)) => {
                    let mid = Area { x: a.x + w / 2.0, y: a.y + w / 2.0, w: a.w - w, h: a.h - w };
                    if let Some(path) = rounded(mid, radius * s - w / 2.0) {
                        let stroke =
                            Stroke { width: w, line_cap: cap, dash: Some(dash), ..Stroke::default() };
                        self.stroke_path(&path, &stroke, &brush(c));
                    }
                }
                None => {
                    // The outer edge, and the inner one cut out of it.
                    let inner = Area { x: a.x + w, y: a.y + w, w: a.w - 2.0 * w, h: a.h - 2.0 * w };
                    let mut p = PathBuilder::new();
                    if let Some(outer) = rounded(a, radius * s) {
                        p.push_path(&outer);
                    }
                    if inner.w > 0.0
                        && inner.h > 0.0
                        && let Some(inner) = rounded(inner, radius * s - w)
                    {
                        p.push_path(&inner);
                    }
                    if let Some(ring) = p.finish() {
                        self.fill_path(&ring, FillRule::EvenOdd, &brush(c));
                    }
                }
            }
            return;
        }
        // Uneven sides: a bar along each edge.
        let [t, r, b, l] = widths.map(|w| w * s);
        let sides = [
            Area { h: t, ..a },
            Area { x: a.x + a.w - r, w: r, ..a },
            Area { y: a.y + a.h - b, h: b, ..a },
            Area { w: l, ..a },
        ];
        for i in 0..4 {
            if shown[i] {
                self.styled_bar(sides[i], colors[i], styles[i]);
            }
        }
    }

    /// `a` filled in dashes `dash` long with gaps as long, from its left.
    fn dashes(&mut self, a: Area, c: Rgba, dash: f32) {
        if dash.is_nan() || dash <= 0.0 || a.w / (dash * 2.0) > MOST_DASHES {
            return self.fill(a, c, 0.0);
        }
        let mut x = a.x;
        while x < a.x + a.w {
            self.fill(Area { x, w: dash.min(a.x + a.w - x), ..a }, c, 0.0);
            x += dash * 2.0;
        }
    }

    /// A picture's first copy at `first`, repeated across and down as
    /// `repeat` says, cut to `clip`.
    fn picture(
        &mut self,
        picture: tiny_skia::PixmapRef,
        first: Area,
        clip: Area,
        repeat: [bool; 2],
        opacity: f32,
    ) {
        let (pw, ph) = (picture.width() as f32, picture.height() as f32);
        if first.w <= 0.0 || first.h <= 0.0 || opacity <= 0.0 {
            return;
        }
        // Along an axis it doesn't repeat, only the first copy's span.
        let area = Area {
            x: if repeat[0] { clip.x } else { first.x },
            y: if repeat[1] { clip.y } else { first.y },
            w: if repeat[0] { clip.w } else { first.w },
            h: if repeat[1] { clip.h } else { first.h },
        };
        let Some(area) = area.cut(clip) else { return };
        let spread = if repeat[0] || repeat[1] { SpreadMode::Repeat } else { SpreadMode::Pad };
        let transform = Transform::from_row(first.w / pw, 0.0, 0.0, first.h / ph, first.x, first.y);
        let shader =
            Pattern::new(picture, spread, FilterQuality::Bilinear, opacity.clamp(0.0, 1.0), transform);
        let b = Brush { shader, anti_alias: true, ..Brush::default() };
        self.fill_area(area, &b);
    }

    fn placeholder(&mut self, a: Area) {
        let edge = self.scale;
        let inner = Area { x: a.x + edge, y: a.y + edge, w: a.w - 2.0 * edge, h: a.h - 2.0 * edge };
        if inner.w > 0.0 && inner.h > 0.0 {
            self.fill(inner, IMAGE_FILL, 0.0);
        }
        let c = [IMAGE_EDGE; 4];
        self.border(a, [1.0; 4], c, [BorderStyle::Solid; 4], 0.0);
    }

    pub(crate) fn paint(
        &mut self,
        paint: &Paint,
        images: &dyn Images,
        fonts: &mut FontSystem,
        text: &mut Text,
    ) {
        match paint {
            Paint::Fill { rect, color, radius } => self.fill(self.area(*rect), *color, *radius),
            Paint::Line { rect, color, dash } => self.dashes(self.area(*rect), *color, dash * self.scale),
            Paint::Border { rect, widths, colors, styles, radius } => {
                self.border(self.area(*rect), *widths, *colors, *styles, *radius)
            }
            Paint::Text { x, y, w, text: run, font, color, letter_spacing, .. } => {
                // Off the pixmap, or cut away: not shaped at all. A line's
                // glyphs reach at most its height above the baseline, and
                // half below.
                let around = Rect {
                    x: x - font.size,
                    y: y - font.size * 1.5,
                    w: w + font.size * 2.0,
                    h: font.size * 2.5,
                };
                if self.area(around).cut(self.clip()).is_none() {
                    return;
                }
                let clip = self.clip();
                let clip = Clip {
                    x0: clip.x.round() as i32,
                    y0: clip.y.round() as i32,
                    x1: (clip.x + clip.w).round() as i32,
                    y1: (clip.y + clip.h).round() as i32,
                };
                let width = self.pixmap.width();
                text.draw(
                    fonts,
                    (*x, *y, run),
                    font,
                    *color,
                    *letter_spacing,
                    (self.scale, self.scroll),
                    (self.pixmap.data_mut(), width, clip),
                );
            }
            Paint::Image { rect, node, opacity } => {
                let a = self.area(*rect);
                match images.picture(*node) {
                    Some(p) => self.picture(p, a, a, [false; 2], *opacity),
                    None => self.placeholder(a),
                }
            }
            Paint::Background { clip, rect, repeat, node, opacity } => {
                if let Some(p) = images.picture(*node) {
                    let clip = self.area(*clip);
                    self.picture(p, self.area(*rect), clip, *repeat, *opacity);
                }
            }
            Paint::Clip { rect } => {
                let cut = self.area(*rect).cut(self.clip()).unwrap_or(Area { w: 0.0, h: 0.0, ..self.clip() });
                self.clips.push(cut);
            }
            Paint::EndClip => {
                if self.clips.len() > 1 {
                    self.clips.pop();
                }
            }
        }
    }
}
