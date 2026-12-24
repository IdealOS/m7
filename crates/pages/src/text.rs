//! Text measured and shaped as the compositor does it, with the same fonts, so that
//! lines break where they did on screen.

use cosmic_text::{Attrs, AttrsList, Buffer, FontSystem, Metrics, ShapeLine, Shaping, Style, Weight};
use rustc_hash::FxHashMap;
use simplehtml::layout::{Font, Measure};

pub struct Measurer<'a> {
    pub fonts: &'a mut FontSystem,
    widths: FxHashMap<(u8, u32, u16, bool), FxHashMap<String, f32>>,
}

impl<'a> Measurer<'a> {
    pub fn new(fonts: &'a mut FontSystem) -> Measurer<'a> {
        Measurer { fonts, widths: FxHashMap::default() }
    }

    fn attrs(&self, font: &Font) -> Attrs<'static> {
        let family = osfonts::family(self.fonts.db(), osfonts::html_families(font.family));
        let attrs = Attrs::new().family(family).weight(Weight(osfonts::html_weight(font)));
        if font.italic { attrs.style(Style::Italic) } else { attrs }
    }

    /// `text` on one line.
    pub fn shape(&mut self, text: &str, font: &Font) -> Buffer {
        let size = font.size.max(0.1);
        let mut buffer = Buffer::new(self.fonts, Metrics::new(size, size * 1.3));
        let attrs = self.attrs(font);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.set_size(None, None);
        buffer.shape_until_scroll(self.fonts, false);
        buffer
    }
}

impl Measure for Measurer<'_> {
    fn width(&mut self, text: &str, font: &Font) -> f32 {
        let key = (font.family as u8, font.size.to_bits(), font.weight, font.italic);
        if let Some(&w) = self.widths.get(&key).and_then(|m| m.get(text)) {
            return w;
        }
        let list = AttrsList::new(&self.attrs(font));
        let line = ShapeLine::new(self.fonts, text, &list, Shaping::Advanced, 8);
        let lines = line.layout(
            font.size,
            None,
            cosmic_text::Wrap::None,
            None,
            None,
            cosmic_text::Hinting::default(),
        );
        let w = lines.iter().map(|l| l.w).fold(0.0, f32::max);
        self.widths.entry(key).or_default().insert(text.to_owned(), w);
        w
    }

    fn normal_line_height(&mut self, font: &Font) -> f32 {
        osfonts::html_line_height(self.fonts, font)
    }
}
