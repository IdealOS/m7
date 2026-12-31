//! Long text, shaped and laid out a paragraph at a time.
//!
//! cosmic-text keeps each paragraph's shaping and layout cached in its `Buffer`
//! (a paragraph is a `\n`-separated line, which may wrap onto several rows). But
//! giving a buffer new text throws every cache away, and `shape_until_scroll`
//! lays out every paragraph, so a text area used to redo the whole document for
//! each keystroke and each caret move.
//!
//! [`Paragraphs`] keeps one buffer per text instead. New text replaces only the
//! paragraphs that differ, so typing reshapes one. Paragraphs are laid out only as
//! far down as something needs: the caret, a click, the bottom of what's shown. A
//! paragraph's position needs the heights of those above it, so everything above
//! the place asked about is laid out too, once; the rest waits until it's
//! scrolled to.
//!
//! The desktop (carets, selections, clicks) and the renderer (drawing) each keep
//! their own, with the same fonts and metrics, so they agree on where text is.
//!
//! With a [`Highlight`], each paragraph is styled as its syntax says (see
//! `syntax.rs`). Each keeps the state it leaves for the next, so new text
//! restyles from the first changed paragraph until one ends as it did before.

use glyphon::cosmic_text::{Align, Attrs, AttrsList, BufferLine, Family, LineEnding, Scroll};
use glyphon::{Buffer, Color, Cursor, FontSystem, LayoutRun, Metrics, Shaping, Style, Weight};

use crate::scene::Rgba;
use crate::style::Font;
use crate::syntax::{self, Highlight, Role, State, Syntax};

pub struct Paragraphs {
    buffer: Buffer,
    font: Font,
    width: Option<f32>,
    align: Option<Align>,
    highlight: Option<Highlight>,
    /// With a highlight: the state each paragraph leaves for the next.
    states: Vec<State>,
    /// A label's icon and truncation (see [`Paragraphs::label`]).
    icon: Option<char>,
    truncate: bool,
    /// Rich text's runs, each styled its own way (see `rich.rs`).
    runs: Option<crate::rich::Runs>,
}

impl Paragraphs {
    /// `text` in `font`, wrapped at `width` if given (`None` is one long row per
    /// paragraph), each row aligned by `align`. Nothing is shaped yet.
    pub fn new(
        fonts: &mut FontSystem,
        text: &str,
        font: &Font,
        width: Option<f32>,
        align: Option<Align>,
    ) -> Self {
        Self::styled(fonts, text, font, width, align, None)
    }

    /// Like [`Paragraphs::new`], styled by `highlight` if given.
    pub fn styled(
        fonts: &mut FontSystem,
        text: &str,
        font: &Font,
        width: Option<f32>,
        align: Option<Align>,
        highlight: Option<Highlight>,
    ) -> Self {
        let mut buffer = Buffer::new(fonts, Metrics::new(font.size, font.size * 1.3));
        buffer.set_size(width, None);
        let attrs = crate::fonts::attrs(fonts.db(), font);
        crate::fonts::set_text(&mut buffer, text, &attrs, align);
        let mut p = Paragraphs {
            buffer,
            font: font.clone(),
            width,
            align,
            highlight,
            states: Vec::new(),
            icon: None,
            truncate: false,
            runs: None,
        };
        if highlight.is_some() {
            p.states = vec![State::Normal; p.len()];
            p.restyle(fonts, 0, p.len(), State::Normal);
        }
        p
    }

    /// A label: `text` after an optional `icon`, as [`crate::fonts::set_label`]
    /// shapes them, one line ending in "…" with `truncate`.
    pub fn label(
        fonts: &mut FontSystem,
        icon: Option<char>,
        text: &str,
        font: &Font,
        width: Option<f32>,
        align: Option<Align>,
        truncate: bool,
    ) -> Self {
        let mut buffer = Buffer::new(fonts, Metrics::new(font.size, font.size * 1.3));
        buffer.set_size(width, None);
        crate::fonts::set_label(&mut buffer, fonts.db(), icon, text, font, align, truncate);
        Paragraphs {
            buffer,
            font: font.clone(),
            width,
            align,
            highlight: None,
            states: Vec::new(),
            icon,
            truncate,
            runs: None,
        }
    }

    /// Rich text: `text` (its runs' texts end to end) with each of `runs`
    /// styled its own way, `font` filling in what they leave out.
    pub fn rich(
        fonts: &mut FontSystem,
        text: &str,
        font: &Font,
        width: Option<f32>,
        align: Option<Align>,
        runs: crate::rich::Runs,
    ) -> Self {
        let mut p = Self::new(fonts, text, font, width, align);
        crate::rich::apply(&mut p.buffer, fonts.db(), font, &runs);
        p.runs = Some(runs);
        p
    }

    /// Where a label's icon sits in what [`Paragraphs::show`] last showed: its
    /// left edge, and the top of its row (both from the text's top left).
    pub fn icon_x(&self) -> Option<(f32, f32)> {
        self.icon?;
        let run = self.buffer.layout_runs().next()?;
        run.glyphs.iter().find(|g| g.start == 0).map(|g| (g.x, run.line_top))
    }

    /// Whether these were made by [`Paragraphs::label`] with this icon and truncation.
    pub fn is_label(&self, icon: Option<char>, truncate: bool) -> bool {
        self.icon == icon && self.truncate == truncate
    }

    /// Whether these can be used for `font`, `align` and `highlight`: made for
    /// the same font, alignment and highlight. Any width can be taken with
    /// [`Paragraphs::set_width`], and plain text takes any size of its font
    /// with [`Paragraphs::set_font_size`]. Anything else needs new ones.
    pub fn fits(
        &self,
        font: &Font,
        align: Option<Align>,
        highlight: Option<&Highlight>,
        runs: Option<&crate::rich::Runs>,
    ) -> bool {
        let same_font = self.font == *font
            || (self.resizes() && self.font == Font { size: self.font.size, ..font.clone() });
        same_font && self.align == align && self.highlight.as_ref() == highlight && self.runs.as_ref() == runs
    }

    /// Whether a new size of the font keeps the shaping: plain text, whose
    /// glyphs' advances are kept in ems and only scaled as it's laid out. A
    /// highlight or rich text's runs size their spans themselves, and a
    /// label's icon is shaped at its size.
    fn resizes(&self) -> bool {
        self.highlight.is_none() && self.runs.is_none() && self.icon.is_none() && !self.truncate
    }

    /// Show the text `size` from now on, keeping each paragraph's shaping: it
    /// is laid out again, at the new size, as it's next shown. An email shown
    /// smaller to fit a narrowing pane changes size this way, a step at a
    /// time, and every run of its text would otherwise be shaped again.
    /// Only for paragraphs that [`Paragraphs::fits`] the font at another size.
    pub fn set_font_size(&mut self, size: f32) {
        if self.font.size != size {
            debug_assert!(self.resizes());
            self.font.size = size;
            self.buffer.set_metrics(Metrics::new(size, size * 1.3));
            for line in &mut self.buffer.lines {
                line.reset_layout();
            }
        }
    }

    /// Wrap at `width` from now on. Each paragraph keeps its shaping (the costly
    /// part: fonts, glyphs and their advances) and is only wrapped again, as it's
    /// next laid out, so a window being resized doesn't reshape its text every
    /// frame. A truncated label is cut short with its ellipsis then too: cosmic-text
    /// ellipsizes as it lays a line out, from the line's shaping.
    pub fn set_width(&mut self, width: Option<f32>) {
        if self.width != width {
            self.width = width;
            self.buffer.set_size(width, None);
            // set_size only marks the width as changed, and line_layout (which
            // Paragraphs lays out with) returns a line's cached layout regardless:
            // drop the layouts here, keeping the shaping.
            for line in &mut self.buffer.lines {
                line.reset_layout();
            }
        }
    }

    /// Take `text`, replacing only the paragraphs that differ: those between the
    /// longest run of equal paragraphs at the start and the one at the end.
    pub fn set_text(&mut self, fonts: &mut FontSystem, text: &str) {
        if self.icon.is_some() {
            // An icon and a short label: shaped again whole, if it changed.
            let shown: String = self.buffer.lines.iter().map(|l| l.text()).collect();
            let wanted = if text.is_empty() { String::new() } else { format!("\u{2002}{text}") };
            let icon = self.icon.map(String::from).unwrap_or_default();
            if shown != format!("{icon}{wanted}") {
                let (icon, font, align, truncate) = (self.icon, self.font.clone(), self.align, self.truncate);
                crate::fonts::set_label(&mut self.buffer, fonts.db(), icon, text, &font, align, truncate);
            }
            return;
        }
        let new: Vec<&str> = text.split('\n').collect();
        let lines = &mut self.buffer.lines;
        let old_len = lines.len();
        let prefix = lines.iter().zip(&new).take_while(|(l, t)| l.text() == **t).count();
        if prefix == old_len && prefix == new.len() {
            return;
        }
        let room = old_len.min(new.len()) - prefix;
        let suffix =
            lines.iter().rev().zip(new.iter().rev()).take(room).take_while(|(l, t)| l.text() == **t).count();
        let attrs = crate::fonts::attrs(fonts.db(), &self.font);
        let inserted = new.len() - suffix - prefix;
        lines.splice(
            prefix..old_len - suffix,
            new[prefix..prefix + inserted].iter().map(|t| {
                let mut line = BufferLine::new(
                    *t,
                    LineEnding::Lf,
                    crate::fonts::attrs_list(t, &attrs),
                    Shaping::Advanced,
                );
                line.set_align(self.align);
                line
            }),
        );
        // Every paragraph but the last ends in a line break. Only those next to
        // the change can have become, or stopped being, the last.
        let last = lines.len() - 1;
        for (i, line) in
            lines.iter_mut().enumerate().take(prefix + inserted + 1).skip(prefix.saturating_sub(1))
        {
            line.set_ending(if i == last { LineEnding::None } else { LineEnding::Lf });
        }
        if let Some(runs) = &self.runs {
            // Where each run falls may have moved: restyled, where it did.
            crate::rich::apply(&mut self.buffer, fonts.db(), &self.font, runs);
        }
        if self.highlight.is_some() {
            // What the first unchanged paragraph after the change started in.
            let entry = (old_len - suffix).checked_sub(1).map_or(State::Normal, |i| self.states[i]);
            self.states.splice(prefix..old_len - suffix, std::iter::repeat_n(State::Normal, inserted));
            self.restyle(fonts, prefix, prefix + inserted, entry);
        }
    }

    /// Style paragraphs from `from`: those before `through` (the ones that
    /// changed), and on while each leaves the next a state other than the one it
    /// started in before; `entry` is the one paragraph `through` started in.
    fn restyle(&mut self, fonts: &mut FontSystem, from: usize, through: usize, entry: State) {
        let Some(highlight) = self.highlight else { return };
        let base = crate::fonts::attrs(fonts.db(), &self.font);
        let mut state = if from == 0 { State::Normal } else { self.states[from - 1] };
        let mut i = from;
        while i < self.buffer.lines.len() {
            let line = &mut self.buffer.lines[i];
            let (spans, after) = syntax::line(highlight.syntax, line.text(), state);
            let mut list = styled_attrs(&base, &self.font, &highlight, &spans);
            crate::fonts::style_emoji(line.text(), &mut list);
            line.set_attrs_list(list);
            let before = std::mem::replace(&mut self.states[i], after);
            state = after;
            i += 1;
            // Paragraph i starts in `after` now; past the change, the same as
            // before means it, and all after it, are styled as they were.
            if i >= through && after == if i == through { entry } else { before } {
                break;
            }
        }
    }

    /// The buffer, its rows pointed at what [`Paragraphs::show`] last showed.
    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn len(&self) -> usize {
        self.buffer.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.lines.is_empty()
    }

    /// Paragraph `line`'s height, laying it out if it isn't yet.
    fn height_of(&mut self, fonts: &mut FontSystem, line: usize) -> f32 {
        let row = self.buffer.metrics().line_height;
        self.buffer
            .line_layout(fonts, line)
            .map_or(0.0, |rows| rows.iter().map(|r| r.line_height_opt.unwrap_or(row)).sum())
    }

    /// The top of paragraph `line`, from the text's top.
    pub fn top_of(&mut self, fonts: &mut FontSystem, line: usize) -> f32 {
        (0..line.min(self.len())).map(|i| self.height_of(fonts, i)).sum()
    }

    /// The paragraph at `y` from the text's top, and that paragraph's top; the
    /// last one if `y` is past the end.
    pub fn line_at(&mut self, fonts: &mut FontSystem, y: f32) -> (usize, f32) {
        let mut top = 0.0;
        for i in 0..self.len() {
            let h = self.height_of(fonts, i);
            if y < top + h || i + 1 == self.len() {
                return (i, top);
            }
            top += h;
        }
        (0, 0.0)
    }

    /// The paragraphs that show between `from` and `to` (from the text's top),
    /// each as its index and top. Everything above `to` is laid out.
    pub fn tops_between(&mut self, fonts: &mut FontSystem, from: f32, to: f32) -> Vec<(usize, f32)> {
        let mut top = 0.0;
        let mut shown = Vec::new();
        for i in 0..self.len() {
            if top >= to {
                break;
            }
            let h = self.height_of(fonts, i);
            if top + h > from {
                shown.push((i, top));
            }
            top += h;
        }
        shown
    }

    /// The tasks (Markdown's `- [ ]`) that show between `from` and `to` (from the
    /// text's top): each one's paragraph, the byte its box is at there, and whether
    /// it's checked. A code block has none.
    pub fn tasks_between(&mut self, fonts: &mut FontSystem, from: f32, to: f32) -> Vec<(usize, usize, bool)> {
        if self.highlight.is_none_or(|h| h.syntax != Syntax::Markdown) {
            return Vec::new();
        }
        let shown = self.tops_between(fonts, from, to);
        shown
            .into_iter()
            .filter(|&(i, _)| i == 0 || self.states[i - 1] == State::Normal)
            .filter_map(|(i, _)| {
                syntax::task(self.buffer.lines[i].text()).map(|(at, checked)| (i, at, checked))
            })
            .collect()
    }

    /// The whole text's height: exact as far down as `through` (laying out the
    /// paragraphs to there) and for paragraphs already laid out, estimated for the
    /// rest from their length and the average character width so far. Scrolling
    /// asks only as far as it shows, so the estimate settles as the text is
    /// scrolled through, without laying all of it out to scroll at all.
    pub fn height_through(&mut self, fonts: &mut FontSystem, through: f32) -> f32 {
        let row = self.buffer.metrics().line_height;
        let (mut h, mut chars, mut width) = (0.0, 0_usize, 0.0_f32);
        let mut i = 0;
        while i < self.len() && h < through {
            for r in self.buffer.line_layout(fonts, i).unwrap_or_default() {
                h += r.line_height_opt.unwrap_or(row);
                width += r.w;
            }
            chars += self.buffer.lines[i].text().chars().count();
            i += 1;
        }
        let per_char = if chars > 0 && width > 0.0 { width / chars as f32 } else { self.font.size * 0.5 };
        for line in &self.buffer.lines[i..] {
            h += match line.layout_opt() {
                Some(rows) => rows.iter().map(|r| r.line_height_opt.unwrap_or(row)).sum(),
                None => {
                    let w = line.text().chars().count() as f32 * per_char;
                    let rows = match self.width {
                        Some(wrap) if wrap > 0.0 => (w / wrap).ceil().max(1.0),
                        _ => 1.0,
                    };
                    rows * row
                }
            };
        }
        h
    }

    /// Lay out paragraphs `first..=last` and point the buffer's rows at them.
    /// Returns `first`'s top: the rows' `line_top`s are measured from it.
    fn reach(&mut self, fonts: &mut FontSystem, first: usize, last: usize) -> f32 {
        let top = self.top_of(fonts, first);
        for i in first..=last.min(self.len().saturating_sub(1)) {
            self.buffer.line_layout(fonts, i);
        }
        self.buffer.set_scroll(Scroll::new(first, 0.0, 0.0));
        self.buffer.set_size(self.width, None);
        top
    }

    /// The rows of paragraphs `first..=last`, with the top they're measured from.
    pub fn rows(
        &mut self,
        fonts: &mut FontSystem,
        first: usize,
        last: usize,
    ) -> (f32, impl Iterator<Item = LayoutRun<'_>>) {
        let top = self.reach(fonts, first, last);
        (top, self.buffer.layout_runs().take_while(move |r| r.line_i <= last))
    }

    /// The paragraph and byte under (`x`, `y`), from the text's top left; `None`
    /// past the end.
    pub fn hit(&mut self, fonts: &mut FontSystem, x: f32, y: f32) -> Option<Cursor> {
        let (line, _) = self.line_at(fonts, y);
        let top = self.reach(fonts, line, line);
        self.buffer.hit(x, y - top)
    }

    /// Lay out what shows from `from` to `from + height` (measured from the text's
    /// top) and point the buffer's rows at it, for drawing: its first row is
    /// drawn at `from`.
    pub fn show(&mut self, fonts: &mut FontSystem, from: f32, height: f32) -> &Buffer {
        let (first, top) = self.line_at(fonts, from);
        let (mut i, mut bottom) = (first, top);
        while i < self.len() && bottom < from + height {
            bottom += self.height_of(fonts, i);
            i += 1;
        }
        self.buffer.set_scroll(Scroll::new(first, from - top, 0.0));
        self.buffer.set_size(self.width, Some(height));
        &self.buffer
    }
}

/// A cosmic-text colour.
fn color(c: Rgba) -> Color {
    Color::rgba(c.0[0], c.0[1], c.0[2], c.0[3])
}

/// A paragraph's attributes for `spans`: `base`, each span as its role looks,
/// and a heading's line, markup and all, at the heading's size.
fn styled_attrs(base: &Attrs, font: &Font, highlight: &Highlight, spans: &[syntax::Span]) -> AttrsList {
    let (markdown, size) = (highlight.syntax == Syntax::Markdown, font.size);
    let scale = spans
        .iter()
        .find_map(|s| if let Role::Heading(n) = s.role { Some(syntax::heading_scale(n)) } else { None })
        .unwrap_or(1.0);
    let line = if scale != 1.0 {
        base.clone().metrics(Metrics::new(size * scale, size * scale * 1.3))
    } else {
        base.clone()
    };
    let mut list = AttrsList::new(&line);
    for s in spans {
        let look = syntax::look(s.role, &highlight.palette, markdown);
        let mut a = line.clone().color(color(look.color));
        if look.italic {
            a = a.style(Style::Italic);
        }
        if look.monospace {
            a = a.family(Family::Monospace);
        }
        // After the family, which says how far its weights go.
        let weight = if look.bold { 700 } else { font.weight };
        let weight = crate::fonts::drawn_weight(a.family, weight, font.regular);
        a = a.weight(Weight(weight));
        list.add_span(s.range.clone(), &a);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font() -> Font {
        Font { size: 14.0, ..Font::default() }
    }

    fn texts(p: &Paragraphs) -> Vec<&str> {
        p.buffer.lines.iter().map(|l| l.text()).collect()
    }

    /// Each row of the paragraphs shown from the top, as (paragraph, text, width).
    fn wrapped(p: &mut Paragraphs, fonts: &mut FontSystem) -> Vec<(usize, String, u32)> {
        let last = p.len() - 1;
        let (_, rows) = p.rows(fonts, 0, last);
        rows.map(|r| {
            (r.line_i, r.text[r.glyphs[0].start..r.glyphs.last().unwrap().end].to_owned(), r.line_w as u32)
        })
        .collect()
    }

    #[test]
    fn bold_is_heavier_than_a_heavier_regular_and_code_keeps_its_font() {
        let mut fonts = crate::fonts::ui_only();
        let highlight = Highlight { syntax: Syntax::Markdown, palette: Default::default() };
        let font = Font { regular: 550, ..font() };
        let text = "plain **bold** `code`";
        let mut p = Paragraphs::styled(&mut fonts, text, &font, None, None, Some(highlight));
        let (_, rows) = p.rows(&mut fonts, 0, 0);
        let glyphs: Vec<_> = rows.flat_map(|r| r.glyphs.to_vec()).collect();
        let look = |at: usize| {
            let g = glyphs.iter().find(|g| g.start == at).unwrap();
            (fonts.db().face(g.font_id).unwrap().families[0].0.clone(), g.font_weight.0)
        };
        assert_eq!(look(0), (crate::fonts::UI_FAMILY.to_owned(), 550));
        assert_eq!(look(8), (crate::fonts::UI_FAMILY.to_owned(), 850));
        assert_eq!(look(16), (crate::fonts::MONO_FAMILY.to_owned(), 400));
    }

    #[test]
    fn a_new_width_wraps_again_as_if_shaped_for_it_keeping_the_shaping() {
        let mut fonts = crate::fonts::ui_only();
        let text = "the light over the harbour was thin and grey when she walked down to the boats\n\
                    a gull cried somewhere beyond the breakwater and nobody answered";
        let mut p = Paragraphs::new(&mut fonts, text, &font(), Some(400.0), None);
        let wide = wrapped(&mut p, &mut fonts);
        assert!(p.fits(&font(), None, None, None), "a width alone needs no new paragraphs");
        p.set_width(Some(180.0));
        assert!(p.buffer.lines.iter().all(|l| l.shape_opt().is_some()), "the shaping is kept");
        let narrow = wrapped(&mut p, &mut fonts);
        let mut fresh = Paragraphs::new(&mut fonts, text, &font(), Some(180.0), None);
        assert_eq!(narrow, wrapped(&mut fresh, &mut fonts));
        assert!(
            narrow.len() > wide.len(),
            "narrower wraps onto more rows: {} vs {}",
            narrow.len(),
            wide.len()
        );
        assert!(p.top_of(&mut fonts, 1) > fresh.top_of(&mut fonts, 0), "heights follow the new width");
        // And back.
        p.set_width(Some(400.0));
        assert_eq!(wrapped(&mut p, &mut fonts), wide);
    }

    #[test]
    fn a_new_size_lays_out_as_if_shaped_for_it_keeping_the_shaping() {
        let mut fonts = crate::fonts::ui_only();
        let text = "the light over the harbour was thin and grey when she walked down to the boats\n\
                    a gull cried somewhere beyond the breakwater and nobody answered";
        let mut p = Paragraphs::new(&mut fonts, text, &font(), Some(300.0), None);
        wrapped(&mut p, &mut fonts);
        let small = Font { size: 11.5, ..font() };
        assert!(p.fits(&small, None, None, None), "plain text takes another size of its font");
        p.set_font_size(small.size);
        assert!(p.buffer.lines.iter().all(|l| l.shape_opt().is_some()), "the shaping is kept");
        let mut fresh = Paragraphs::new(&mut fonts, text, &small, Some(300.0), None);
        assert_eq!(wrapped(&mut p, &mut fonts), wrapped(&mut fresh, &mut fonts));
        assert_eq!(p.top_of(&mut fonts, 1), fresh.top_of(&mut fonts, 1));
        let xs = |p: &mut Paragraphs, fonts: &mut FontSystem| -> Vec<(f32, f32)> {
            let (_, rows) = p.rows(fonts, 0, 1);
            rows.flat_map(|r| r.glyphs.iter().map(|g| (g.x, g.w)).collect::<Vec<_>>()).collect()
        };
        assert_eq!(
            xs(&mut p, &mut fonts),
            xs(&mut fresh, &mut fonts),
            "glyphs go where fresh shaping puts them"
        );
        // A highlight sizes its spans itself, so it isn't resized in place.
        let markdown = Highlight { syntax: Syntax::Markdown, palette: Default::default() };
        let styled = Paragraphs::styled(&mut fonts, text, &font(), None, None, Some(markdown));
        assert!(!styled.fits(&small, None, Some(&markdown), None));
    }

    #[test]
    fn a_truncated_label_takes_a_new_width_without_shaping_again() {
        let mut fonts = crate::fonts::ui_only();
        let text = "A long title that will not fit";
        let shown = |p: &mut Paragraphs, fonts: &mut FontSystem| {
            p.show(fonts, 0.0, 100.0);
            let run = p.buffer.layout_runs().next().expect("a line");
            (run.glyphs.len(), run.line_w.round())
        };
        for icon in [None, Some('\u{e000}')] {
            let mut p = Paragraphs::label(&mut fonts, icon, text, &font(), Some(200.0), None, true);
            let wide = shown(&mut p, &mut fonts);
            assert!(p.fits(&font(), None, None, None));
            p.set_width(Some(90.0));
            assert!(p.buffer.lines.iter().all(|l| l.shape_opt().is_some()), "the shaping is kept");
            let narrow = shown(&mut p, &mut fonts);
            let mut fresh = Paragraphs::label(&mut fonts, icon, text, &font(), Some(90.0), None, true);
            assert_eq!(narrow, shown(&mut fresh, &mut fonts), "cut short as a new one is");
            assert!(narrow.1 <= 90.0 && narrow.0 < wide.0, "{narrow:?} vs {wide:?}");
            assert_eq!(p.icon_x().is_some(), icon.is_some());
        }
    }

    #[test]
    fn new_text_replaces_only_the_paragraphs_that_differ() {
        let mut fonts = crate::fonts::ui_only();
        let mut p = Paragraphs::new(&mut fonts, "one\ntwo\nthree", &font(), Some(200.0), None);
        p.height_through(&mut fonts, f32::INFINITY);
        assert!(p.buffer.lines.iter().all(|l| l.layout_opt().is_some()));
        // Typing in the middle paragraph: only it loses its layout.
        p.set_text(&mut fonts, "one\ntwos\nthree");
        assert_eq!(texts(&p), ["one", "twos", "three"]);
        let laid: Vec<bool> = p.buffer.lines.iter().map(|l| l.layout_opt().is_some()).collect();
        assert_eq!(laid, [true, false, true]);
        // Splitting and joining paragraphs, at the start, middle and end.
        for text in
            ["one\ntw\nos\nthree", "x\none\ntwos\nthree", "one\nthree", "one\ntwo\nthree\n", "", "\n\n"]
        {
            p.set_text(&mut fonts, text);
            assert_eq!(texts(&p), text.split('\n').collect::<Vec<_>>(), "{text:?}");
            let endings: Vec<LineEnding> = p.buffer.lines.iter().map(|l| l.ending()).collect();
            let mut want = vec![LineEnding::Lf; endings.len()];
            *want.last_mut().unwrap() = LineEnding::None;
            assert_eq!(endings, want, "only the last paragraph has no line break: {text:?}");
        }
    }

    #[test]
    fn styled_text_restyles_from_a_change_until_its_state_settles() {
        let mut fonts = crate::fonts::ui_only();
        let markdown = Highlight { syntax: Syntax::Markdown, palette: Default::default() };
        let text = "# Title\nplain\nmore\nend";
        let mut p = Paragraphs::styled(&mut fonts, text, &font(), Some(400.0), None, Some(markdown));
        assert!(p.states.iter().all(|s| *s == State::Normal));
        assert!(p.height_of(&mut fonts, 0) > p.height_of(&mut fonts, 1) * 1.4, "a level-1 heading is taller");
        let laid = |p: &Paragraphs, i: usize| p.buffer.lines[i].layout_opt().is_some();
        for i in 0..4 {
            p.height_of(&mut fonts, i);
        }

        // Opening a fence makes every line after it code...
        p.set_text(&mut fonts, "# Title\n```\nplain\nmore\nend");
        assert!(p.states[1..].iter().all(|s| matches!(s, State::Fence { .. })), "{:?}", p.states);
        assert!(laid(&p, 0), "the heading above wasn't touched");
        assert!(!laid(&p, 3), "the lines after were restyled");
        // ...and closing it puts the rest back.
        p.set_text(&mut fonts, "# Title\n```\nplain\n```\nmore\nend");
        assert_eq!(&p.states[3..], &[State::Normal, State::Normal, State::Normal]);

        // Typing in a paragraph that leaves the same state restyles only it.
        for i in 0..p.len() {
            p.height_of(&mut fonts, i);
        }
        p.set_text(&mut fonts, "# Title\n```\nplain!\n```\nmore\nend");
        assert_eq!(
            (0..p.len()).map(|i| laid(&p, i)).collect::<Vec<_>>(),
            [true, true, false, true, true, true]
        );
        // Without a highlight, nothing is styled or kept.
        let plain = Paragraphs::new(&mut fonts, text, &font(), Some(400.0), None);
        assert!(plain.states.is_empty());
    }

    #[test]
    fn edits_restyle_to_what_styling_from_scratch_gives() {
        // Seeded edits that insert, delete and replace lines among fences, block
        // comments and headings; after each, the states kept match a fresh styling.
        let mut fonts = crate::fonts::ui_only();
        let pieces = ["```rust", "```", "/* open", "close */", "# Head", "text", "", "~~~", "let x = 1;"];
        let mut seed = 0x2545_f491_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for syntax in [Syntax::Markdown, Syntax::Code(crate::syntax::Lang::Rust)] {
            let h = Highlight { syntax, palette: Default::default() };
            let mut lines: Vec<String> = (0..12).map(|i| pieces[i % pieces.len()].to_owned()).collect();
            let mut p =
                Paragraphs::styled(&mut fonts, &lines.join("\n"), &font(), Some(400.0), None, Some(h));
            for _ in 0..300 {
                let at = next(lines.len() + 1);
                match next(3) {
                    0 => lines.insert(at, pieces[next(pieces.len())].to_owned()),
                    1 if lines.len() > 1 => {
                        lines.remove(at.min(lines.len() - 1));
                    }
                    _ => {
                        let i = at.min(lines.len() - 1);
                        lines[i] = pieces[next(pieces.len())].to_owned();
                    }
                }
                let text = lines.join("\n");
                p.set_text(&mut fonts, &text);
                let fresh = Paragraphs::styled(&mut fonts, &text, &font(), Some(400.0), None, Some(h));
                assert_eq!(p.states, fresh.states, "{syntax:?} after editing to {lines:?}");
            }
        }
    }

    #[test]
    fn only_what_is_asked_for_is_laid_out() {
        let mut fonts = crate::fonts::ui_only();
        let text = (0..1000).map(|i| format!("paragraph {i}")).collect::<Vec<_>>().join("\n");
        let mut p = Paragraphs::new(&mut fonts, &text, &font(), Some(400.0), None);
        let laid = |p: &Paragraphs| p.buffer.lines.iter().filter(|l| l.layout_opt().is_some()).count();
        let row = (14.0_f32 * 1.3).ceil();
        // Drawing the top 200 pixels lays out about that many rows' worth.
        let shown: Vec<usize> = p.show(&mut fonts, 0.0, 200.0).layout_runs().map(|r| r.line_i).collect();
        assert_eq!(shown.first(), Some(&0));
        assert!(laid(&p) < 20, "{}", laid(&p));
        // Rows further down are where the heights above put them.
        let top = p.top_of(&mut fonts, 500);
        assert!((top - 500.0 * 14.0 * 1.3).abs() < 1.0, "{top}");
        let (line, at) = p.line_at(&mut fonts, top + 1.0);
        assert_eq!((line, at), (500, top));
        let shown: Vec<(usize, f32)> =
            p.show(&mut fonts, top, 3.0 * row).layout_runs().map(|r| (r.line_i, r.line_top)).collect();
        assert_eq!(shown[0], (500, 0.0), "drawn from the top of what's shown");
        assert!(laid(&p) < 520, "{}", laid(&p));
        let hit = p.hit(&mut fonts, 0.0, top + 2.0).unwrap();
        assert_eq!((hit.line, hit.index), (500, 0));
        // The height is exact through what's asked about and estimated below it,
        // laying out nothing more; asked through the end, it's exact.
        let row = 14.0_f32 * 1.3;
        let guess = p.height_through(&mut fonts, top);
        assert!(laid(&p) < 520, "{}", laid(&p));
        assert!((guess - 1000.0 * row).abs() < 10.0 * row, "{guess}");
        let h = p.height_through(&mut fonts, f32::INFINITY);
        assert_eq!(laid(&p), 1000);
        assert!((h - 1000.0 * row).abs() < 2.0, "{h}");
    }
}
