//! Text: measured for layout and drawn, both with cosmic-text, as the IdealOS
//! compositor does, so a page's lines come out as they do there.

use cosmic_text::fontdb::Database;
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Weight};
use rustc_hash::FxHashMap;
use simplehtml::Rgba;
use simplehtml::layout::Font;
use simplehtml::style::Family as HtmlFamily;

use crate::canvas::Clip;

/// Most words kept measured, before the cache starts again.
const WIDTHS_MAX: usize = 50_000;

/// A font as a cache key: family, size, weight, italic.
type FontKey = (u8, u32, u16, bool);

fn key(f: &Font) -> FontKey {
    (f.family as u8, f.size.to_bits(), f.weight, f.italic)
}

/// What text keeps between paints: words' widths, baselines, glyph images.
#[derive(Default)]
pub(crate) struct Text {
    widths: FxHashMap<FontKey, FxHashMap<String, f32>>,
    words: usize,
    baselines: FxHashMap<FontKey, f32>,
    glyphs: Option<SwashCache>,
}

/// The family names to try for `family`, in order.
#[cfg(feature = "fonts")]
fn names(family: HtmlFamily) -> &'static [&'static str] {
    simplehtml_fonts::families(family)
}

/// The family names to try for `family`, in order: the face a page names as
/// the system may have it, then its generic family.
#[cfg(not(feature = "fonts"))]
fn names(family: HtmlFamily) -> &'static [&'static str] {
    match family {
        HtmlFamily::Sans => &["sans-serif"],
        HtmlFamily::Serif => &["serif", "sans-serif"],
        HtmlFamily::Mono => &["monospace"],
        HtmlFamily::Arial => &["Arial", "sans-serif"],
        HtmlFamily::Times => &["Times New Roman", "serif"],
        HtmlFamily::Courier => &["Courier New", "monospace"],
        HtmlFamily::Georgia => &["Georgia", "serif"],
        HtmlFamily::Calibri => &["Calibri", "sans-serif"],
        HtmlFamily::Cambria => &["Cambria", "serif"],
    }
}

/// The first of `names` that `db` has (a generic name always counts), or
/// sans-serif.
fn family(db: &Database, names: &'static [&'static str]) -> Family<'static> {
    for &name in names {
        match name {
            "sans-serif" => return Family::SansSerif,
            "serif" => return Family::Serif,
            "monospace" => return Family::Monospace,
            name if db.faces().any(|f| f.families.iter().any(|(n, _)| n == name)) => {
                return Family::Name(name);
            }
            _ => {}
        }
    }
    Family::SansSerif
}

fn attrs(db: &Database, font: &Font) -> Attrs<'static> {
    let attrs = Attrs::new().family(family(db, names(font.family))).weight(Weight(font.weight));
    if font.italic { attrs.style(cosmic_text::Style::Italic) } else { attrs }
}

/// `text` shaped on one line, with a line 1.3 times the font size high.
fn line(fonts: &mut FontSystem, text: &str, attrs: &Attrs, size: f32) -> Buffer {
    let mut buffer = Buffer::new(fonts, Metrics::new(size, size * 1.3));
    buffer.set_text(text, attrs, Shaping::Advanced, None);
    buffer.set_size(None, None);
    buffer.shape_until_scroll(fonts, false);
    buffer
}

impl Text {
    /// `text`'s advance set on one line in `font`.
    pub(crate) fn width(&mut self, fonts: &mut FontSystem, text: &str, font: &Font) -> f32 {
        if let Some(&w) = self.widths.get(&key(font)).and_then(|m| m.get(text)) {
            return w;
        }
        let attrs = attrs(fonts.db(), font);
        let buffer = line(fonts, text, &attrs, font.size);
        let w = buffer.layout_runs().map(|r| r.line_w).fold(0.0, f32::max);
        if self.words >= WIDTHS_MAX {
            self.widths.clear();
            self.words = 0;
        }
        self.widths.entry(key(font)).or_default().insert(text.to_owned(), w);
        self.words += 1;
        w
    }

    /// How far below a line's top its baseline is, in `font`.
    fn baseline(&mut self, fonts: &mut FontSystem, font: &Font) -> f32 {
        if let Some(&b) = self.baselines.get(&key(font)) {
            return b;
        }
        let attrs = attrs(fonts.db(), font);
        let b = line(fonts, "x", &attrs, font.size).layout_runs().next().map_or(font.size, |r| r.line_y);
        self.baselines.insert(key(font), b);
        b
    }

    /// Draw a run of text with its baseline at `y`, from `x` (CSS pixels),
    /// into `pixels` (premultiplied RGBA, `width` wide), `scale` device
    /// pixels to the CSS pixel, `scroll` CSS pixels down the page, and only
    /// inside `clip`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        fonts: &mut FontSystem,
        run: (f32, f32, &str),
        font: &Font,
        color: Rgba,
        letter_spacing: f32,
        (scale, scroll): (f32, f32),
        canvas: (&mut [u8], u32, Clip),
    ) {
        let (x, y, text) = run;
        let (pixels, width, clip) = canvas;
        if color.0[3] == 0 || font.size <= 0.0 {
            return;
        }
        let top = y - self.baseline(fonts, font);
        let mut attrs = attrs(fonts.db(), font);
        if letter_spacing != 0.0 {
            attrs = attrs.letter_spacing(letter_spacing / font.size);
        }
        let buffer = line(fonts, text, &attrs, font.size);
        let glyphs = self.glyphs.get_or_insert_with(SwashCache::new);
        let origin = (x * scale, (top - scroll) * scale);
        for run in buffer.layout_runs() {
            let line_y = (run.line_y * scale).round() as i32;
            for glyph in run.glyphs {
                let physical = glyph.physical(origin, scale);
                let Some(image) = glyphs.get_image(fonts, physical.cache_key) else { continue };
                let p = image.placement;
                let (gx, gy) = (physical.x + p.left, line_y + physical.y - p.top);
                let ink = glyph.color_opt.map_or(color, |c| Rgba([c.r(), c.g(), c.b(), c.a()]));
                for row in 0..p.height as i32 {
                    let py = gy + row;
                    if py < clip.y0 || py >= clip.y1 {
                        continue;
                    }
                    for col in 0..p.width as i32 {
                        let px = gx + col;
                        if px < clip.x0 || px >= clip.x1 {
                            continue;
                        }
                        let i = (row as u32 * p.width + col as u32) as usize;
                        let src = match image.content {
                            SwashContent::Mask => {
                                let a = image.data[i] as u32 * ink.0[3] as u32 / 255;
                                [ink.0[0], ink.0[1], ink.0[2], a as u8]
                            }
                            SwashContent::Color => {
                                let c = &image.data[i * 4..i * 4 + 4];
                                [c[0], c[1], c[2], c[3]]
                            }
                            SwashContent::SubpixelMask => continue,
                        };
                        blend(&mut pixels[(py as u32 * width + px as u32) as usize * 4..][..4], src);
                    }
                }
            }
        }
    }
}

/// `src` (not premultiplied) over `dst` (premultiplied), source-over.
fn blend(dst: &mut [u8], src: [u8; 4]) {
    let a = src[3] as u32;
    if a == 0 {
        return;
    }
    let keep = 255 - a;
    for c in 0..3 {
        dst[c] = ((src[c] as u32 * a + dst[c] as u32 * keep + 127) / 255) as u8;
    }
    dst[3] = (a + (dst[3] as u32 * keep + 127) / 255) as u8;
}

#[cfg(test)]
mod tests {
    use super::blend;

    #[test]
    fn blending_is_source_over_in_premultiplied_pixels() {
        let mut white = [255, 255, 255, 255];
        blend(&mut white, [0, 0, 0, 255]);
        assert_eq!(white, [0, 0, 0, 255]);
        let mut white = [255, 255, 255, 255];
        blend(&mut white, [0, 0, 0, 128]);
        assert_eq!(white, [127, 127, 127, 255]);
        let mut clear = [0, 0, 0, 0];
        blend(&mut clear, [255, 0, 0, 128]);
        assert_eq!(clear, [128, 0, 0, 128]);
    }
}
