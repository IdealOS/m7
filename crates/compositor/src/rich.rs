//! Rich text: a label whose text comes in runs, each with its own font, size,
//! weight, slant and colour, laid out together as one paragraph.
//!
//! A label's `runs` prop is a list of `{text, font, size, weight, italic,
//! color}`, every key but `text` optional and taken from the label where left
//! out. The label's text is the runs' texts end to end, so wrapping, measuring
//! and drawing see one piece of text; [`apply`] gives each run its attributes
//! wherever the paragraphs split it. Rows are as tall as their largest run.

use std::sync::Arc;

use glyphon::cosmic_text::{Attrs, AttrsList, Buffer};
use glyphon::fontdb::Database;
use glyphon::{Color, Metrics, Style};
use serde_json::Value;

use crate::scene::Rgba;
use crate::style::Font;

/// Most runs a label takes; past it, the rest are dropped.
pub const MAX_RUNS: usize = 512;

/// A run's own style, over `len` bytes of the label's text. What's `None` is
/// the label's.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub len: usize,
    pub family: Option<Arc<str>>,
    pub size: Option<f32>,
    pub weight: Option<u16>,
    pub italic: Option<bool>,
    pub color: Option<Rgba>,
    /// How tall its rows are, over what its size needs.
    pub line: Option<f32>,
}

pub type Runs = Arc<[Run]>;

/// A `runs` prop's text, end to end, and its runs, colours resolved by `ink`
/// (`#rrggbb`, `$accent`...). `None` unless it's a list.
pub fn parse(v: &Value, ink: impl Fn(&str) -> Option<Rgba>) -> Option<(String, Runs)> {
    let list = v.as_array()?;
    let mut text = String::new();
    let mut runs = Vec::with_capacity(list.len().min(MAX_RUNS));
    for r in list.iter().take(MAX_RUNS) {
        let s = r.get("text").and_then(Value::as_str).unwrap_or_default();
        if s.is_empty() {
            continue;
        }
        text.push_str(s);
        let weight = match r.get("weight") {
            Some(Value::String(w)) if w == "bold" => Some(700),
            Some(Value::String(w)) if w == "normal" => Some(400),
            Some(w) => w.as_f64().map(|w| w.clamp(100.0, 900.0) as u16),
            None => None,
        };
        runs.push(Run {
            len: s.len(),
            family: r.get("font").and_then(Value::as_str).filter(|f| !f.is_empty()).map(Arc::from),
            size: r.get("size").and_then(Value::as_f64).map(|s| crate::theme::size::clamp(s as f32)),
            weight,
            italic: r.get("italic").and_then(Value::as_bool),
            color: r.get("color").and_then(Value::as_str).and_then(&ink),
            line: r.get("line").and_then(Value::as_f64).map(|l| (l as f32).clamp(0.5, 5.0)),
        });
    }
    Some((text, runs.into()))
}

/// The largest size any of `runs` is drawn at, the label's `font` included.
pub fn largest(font: &Font, runs: Option<&Runs>) -> f32 {
    runs.into_iter().flat_map(|r| r.iter()).filter_map(|r| r.size).fold(font.size, f32::max)
}

/// Run `r`'s font, the label's `font` filling in what it leaves out.
fn font_of(font: &Font, r: &Run) -> Font {
    Font {
        families: r.family.as_ref().map_or_else(|| font.families.clone(), |f| Arc::from(vec![f.to_string()])),
        size: r.size.unwrap_or(font.size),
        weight: r.weight.unwrap_or(font.weight),
        regular: font.regular,
        italic: r.italic.unwrap_or(font.italic),
        icon_gap: font.icon_gap,
        letter_spacing: font.letter_spacing,
    }
}

/// The attributes of the paragraph covering bytes `start..end` of the label's
/// text: the label's, and each run's over its part of it.
fn paragraph(db: &Database, font: &Font, runs: &[Run], start: usize, end: usize) -> AttrsList {
    // Every span says its size, the label's own included: a row's height is
    // its spans' largest only where each span has one.
    let metrics = |size: f32, line: f32| Metrics::new(size, size * 1.3 * line);
    let mut list = AttrsList::new(&crate::fonts::attrs(db, font).metrics(metrics(font.size, 1.0)));
    let mut at = 0;
    for r in runs {
        let (from, to) = (at.max(start), (at + r.len).min(end));
        at += r.len;
        if from >= to {
            if at >= end {
                break;
            }
            continue;
        }
        let f = font_of(font, r);
        let mut a: Attrs = crate::fonts::attrs(db, &f).metrics(metrics(f.size, r.line.unwrap_or(1.0)));
        if let Some(c) = r.color {
            a = a.color(Color::rgba(c.0[0], c.0[1], c.0[2], c.0[3]));
        }
        if f.italic {
            a = a.style(Style::Italic);
        }
        list.add_span(from - start..to - start, &a);
    }
    list
}

/// Style `buffer`'s paragraphs (its text the label's, in `font`) by `runs`.
pub fn apply(buffer: &mut Buffer, db: &Database, font: &Font, runs: &[Run]) {
    let mut start = 0;
    for line in &mut buffer.lines {
        let end = start + line.text().len();
        let mut attrs = paragraph(db, font, runs, start, end);
        crate::fonts::style_emoji(line.text(), &mut attrs);
        if *line.attrs_list() != attrs {
            line.set_attrs_list(attrs);
        }
        // The line break between paragraphs.
        start = end + 1;
    }
}

/// How tall `buffer`'s laid out rows are, all told: each as tall as its
/// largest run.
pub fn height(buffer: &Buffer) -> f32 {
    buffer.layout_runs().map(|r| r.line_height).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glyphon::Shaping;
    use serde_json::json;

    fn runs(v: Value) -> (String, Runs) {
        parse(&v, Rgba::parse).unwrap()
    }

    #[test]
    fn runs_join_into_one_text_each_with_its_own_style() {
        let (text, r) = runs(json!([
            {"text": "Big ", "size": 40, "weight": "bold"},
            {"text": "", "size": 99},
            {"text": "red", "color": "#ff0000", "italic": true, "font": "Space Grotesk"}
        ]));
        assert_eq!(text, "Big red");
        assert_eq!(r.len(), 2, "empty runs go");
        assert_eq!((r[0].len, r[0].size, r[0].weight), (4, Some(40.0), Some(700)));
        assert_eq!(r[1].color, Some(Rgba([255, 0, 0, 255])));
        assert_eq!(r[1].family.as_deref(), Some("Space Grotesk"));
        assert_eq!(largest(&Font::default(), Some(&r)), 40.0);
        assert!(parse(&json!("not a list"), |_| None).is_none());
    }

    #[test]
    fn each_run_shapes_in_its_own_size_and_colour_and_rows_fit_the_largest() {
        let mut fonts = crate::fonts::ui_only();
        let font = Font { size: 16.0, ..Font::default() };
        let (text, r) = runs(json!([
            {"text": "small "},
            {"text": "BIG", "size": 48, "color": "#ff0000"},
            {"text": "\nnext"}
        ]));
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(16.0, 16.0 * 1.3));
        buffer.set_text(&text, &crate::fonts::attrs(fonts.db(), &font), Shaping::Advanced, None);
        apply(&mut buffer, fonts.db(), &font, &r);
        buffer.shape_until_scroll(&mut fonts, false);
        let rows: Vec<_> = buffer.layout_runs().collect();
        assert_eq!(rows.len(), 2);
        let sizes: Vec<f32> = rows[0].glyphs.iter().map(|g| g.font_size).collect();
        assert_eq!(sizes.first(), Some(&16.0));
        assert_eq!(sizes.last(), Some(&48.0));
        let red = rows[0].glyphs.last().unwrap().color_opt.unwrap();
        assert_eq!((red.r(), red.g(), red.b()), (255, 0, 0));
        assert!(rows[1].glyphs.iter().all(|g| g.font_size == 16.0 && g.color_opt.is_none()));
        // The first row is as tall as its 48 px run; the second, its own size.
        assert!((rows[0].line_height - 48.0 * 1.3).abs() < 0.01, "{}", rows[0].line_height);
        assert!((rows[1].line_height - 16.0 * 1.3).abs() < 0.01);
        assert!((height(&buffer) - (48.0 + 16.0) * 1.3).abs() < 0.01);
    }

    #[test]
    fn a_wrapped_row_with_only_small_runs_past_its_start_keeps_the_labels_height() {
        let mut fonts = crate::fonts::ui_only();
        let font = Font { size: 22.0, ..Font::default() };
        let (text, r) = runs(json!([
            {"text": "Draws "},
            {"text": "rich text", "size": 40},
            {"text": " in one label, wrapping together, each row as tall as its largest run, on and on. "},
            {"text": "Small print.", "size": 12}
        ]));
        let mut p = crate::paragraphs::Paragraphs::rich(&mut fonts, &text, &font, Some(400.0), None, r);
        let rows: Vec<f32> = p.show(&mut fonts, 0.0, 1000.0).layout_runs().map(|r| r.line_height).collect();
        assert!(rows.len() >= 3, "{rows:?}");
        assert!((rows[0] - 52.0).abs() < 0.01, "{rows:?}");
        // The last row holds the small print and the label's own size: its own size wins.
        assert!(rows[1..].iter().all(|h| (h - 22.0 * 1.3).abs() < 0.01), "{rows:?}");
    }
}
