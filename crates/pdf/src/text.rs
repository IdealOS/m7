//! A page's text with where it sits: a hayro `Device` that draws nothing and keeps
//! each glyph's Unicode, baseline origin and size, then joins them into lines in the
//! order the page draws them (which is reading order for most PDFs). Coordinates
//! are PDF points from the top left of the page as it's stored, before its
//! `/Rotate` turns it, so a page turned for landscape still reads as lines; boxes
//! scale to any render size, and a renderer turns them with the page.
//!
//! From Spike H, where it found 98–100% of the words poppler's `pdftotext` finds.
//! Not yet: text drawn at an angle on the page (the joiner assumes horizontal
//! lines) and NFKC.

use hayro::hayro_interpret::font::Glyph;
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::hayro_syntax::Pdf;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, Paint,
    PathDrawMode, SoftMask, interpret_page,
};
use kurbo::{Affine, BezPath, Point};

/// One line of text and its box.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    /// Where each character of `text` starts across the page, in order (one
    /// for each `char`): with `x1`, where each ends, for selecting part of a line.
    pub xs: Vec<f64>,
}

struct Char {
    text: String,
    origin: Point,
    end: Point,
    size: f64,
}

#[derive(Default)]
struct Collect {
    chars: Vec<Char>,
}

impl<'a> Device<'a> for Collect {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'a>, _: &PathDrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: Affine) {}
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph(
        &mut self,
        glyph: &Glyph<'a>,
        transform: Affine,
        glyph_transform: Affine,
        _: &Paint<'a>,
        mode: &GlyphDrawMode,
    ) {
        // Fill-and-stroke text arrives twice; keep the fill.
        if matches!(mode, GlyphDrawMode::Stroke(_)) && !self.chars.is_empty() {
            return;
        }
        let text = match glyph.as_unicode() {
            Some(BfString::Char(c)) => unligature(c),
            Some(BfString::String(s)) => s.chars().map(unligature).collect(),
            None => return,
        };
        // Glyph space is 1000 units to the em.
        let m = transform * glyph_transform;
        let advance = match glyph {
            Glyph::Outline(g) => g.advance_width().unwrap_or(500.0) as f64,
            Glyph::Type3(_) => 500.0,
        };
        let origin = m * Point::ORIGIN;
        let end = m * Point::new(advance, 0.0);
        let size = (m * Point::new(0.0, 1000.0) - origin).hypot();
        if size.is_finite() && size > 0.1 {
            self.chars.push(Char { text, origin, end, size });
        }
    }
}

/// Typesetters' ligatures as the letters they join, so "ﬁnd" is found by "find".
fn unligature(c: char) -> String {
    match c {
        'ﬀ' => "ff".into(),
        'ﬁ' => "fi".into(),
        'ﬂ' => "fl".into(),
        'ﬃ' => "ffi".into(),
        'ﬄ' => "ffl".into(),
        'ﬅ' | 'ﬆ' => "st".into(),
        c => c.into(),
    }
}

/// The text of page `index`, joined into lines.
pub fn page_lines(pdf: &Pdf, index: usize) -> Option<Vec<Line>> {
    let page = pdf.pages().get(index)?;
    let cache = InterpreterCache::new();
    // The page's own space with y down from its crop box's top: hayro's initial
    // transform without the rotation, which would stand turned text on end.
    let crop = page.intersected_crop_box();
    let (w, h) = page.base_dimensions();
    let transform = Affine::new([1.0, 0.0, 0.0, -1.0, -crop.x0, f64::from(h) + crop.y0]);
    let mut ctx = Context::new(
        transform,
        kurbo::Rect::new(0.0, 0.0, w as f64, h as f64),
        &cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut dev = Collect::default();
    interpret_page(page, &mut ctx, &mut dev);
    Some(join(dev.chars))
}

fn join(chars: Vec<Char>) -> Vec<Line> {
    // Each line's characters with where each starts, before spaces are tidied.
    let mut lines: Vec<(Line, Vec<(char, f64)>)> = Vec::new();
    let mut last: Option<&Char> = None;
    for c in &chars {
        let new_line = match last {
            None => true,
            Some(p) => {
                (c.origin.y - p.origin.y).abs() > 0.5 * p.size.min(c.size)
                    || c.origin.x < p.origin.x - 0.5 * c.size
            }
        };
        let (top, bottom) = (c.origin.y - 0.8 * c.size, c.origin.y + 0.2 * c.size);
        if new_line {
            let line = Line {
                text: String::new(),
                x0: c.origin.x,
                y0: top,
                x1: c.end.x,
                y1: bottom,
                xs: Vec::new(),
            };
            lines.push((line, Vec::new()));
        } else if let Some(p) = last {
            let gap = c.origin.x - p.end.x;
            let (_, raw) = lines.last_mut().expect("a line");
            if gap > 0.15 * c.size && raw.last().is_some_and(|&(ch, _)| ch != ' ') && c.text != " " {
                raw.push((' ', p.end.x));
            }
        }
        let (line, raw) = lines.last_mut().expect("a line");
        // A glyph for several letters (a ligature) shares its width among them.
        let n = c.text.chars().count().max(1) as f64;
        let step = (c.end.x - c.origin.x) / n;
        raw.extend(c.text.chars().enumerate().map(|(i, ch)| (ch, c.origin.x + step * i as f64)));
        line.x0 = line.x0.min(c.origin.x);
        line.x1 = line.x1.max(c.end.x);
        line.y0 = line.y0.min(top);
        line.y1 = line.y1.max(bottom);
        last = Some(c);
    }
    lines
        .into_iter()
        .filter_map(|(mut line, raw)| {
            // Runs of white space as one space, none at either end.
            for (ch, x) in raw {
                if ch.is_whitespace() {
                    if !line.text.is_empty() && !line.text.ends_with(' ') {
                        line.text.push(' ');
                        line.xs.push(x);
                    }
                } else {
                    line.text.push(ch);
                    line.xs.push(x);
                }
            }
            if line.text.ends_with(' ') {
                line.text.pop();
                line.xs.pop();
            }
            (!line.text.is_empty()).then_some(line)
        })
        .collect()
}
