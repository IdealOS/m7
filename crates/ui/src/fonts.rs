//! Fonts as the compositor sets text in them: attributes for shaping, and icons, which
//! are characters of Lucide's icon font (see [`icon`]), shaped, sized and coloured like
//! text. The fonts themselves are in the `osfonts` crate.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use glyphon::cosmic_text::{Align, Ellipsize, EllipsizeHeightLimit, Wrap};
use glyphon::fontdb::Database;
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight};
pub use osfonts::*;

use crate::style::Font;

/// Each icon's character in the icon font, by its Lucide name (`play`).
const CODEPOINTS: &str = include_str!("../../osfonts/fonts/lucide-codepoints.json");

/// Icon `name`'s character in the icon font (`ICON_FAMILY`), if Lucide has an
/// icon by that name.
pub fn icon(name: &str) -> Option<char> {
    icons().get(name).copied().and_then(char::from_u32)
}

/// Every icon's name, in order.
pub fn icon_names() -> Vec<String> {
    let mut names: Vec<String> = icons().keys().cloned().collect();
    names.sort_unstable();
    names
}

fn icons() -> &'static HashMap<String, u32> {
    static ICONS: OnceLock<HashMap<String, u32>> = OnceLock::new();
    ICONS.get_or_init(|| serde_json::from_str(CODEPOINTS).expect("the codepoints are JSON"))
}

/// How much bigger an icon is than the text beside it.
pub const ICON_SCALE: f32 = 1.15;

/// Give `buffer` an icon followed by `text` (both optional), as one line of
/// rich text: the icon in the icon font, a little bigger than the text and an
/// en space before it. With `truncate`, the line ends in "…" where it doesn't
/// fit the buffer's width. Text measured this way and drawn this way agree.
///
/// The icon here only holds its place, drawn clear: on the text's baseline it
/// would sit too high, since Lucide's icons stand on the baseline while letters'
/// middles are lower. The renderer draws it again on its own at the same x,
/// centred in the line by the icon font's own metrics (see
/// [`crate::paragraphs::Paragraphs::icon_x`]).
pub fn set_label(
    buffer: &mut Buffer,
    db: &Database,
    icon: Option<char>,
    text: &str,
    font: &Font,
    align: Option<Align>,
    truncate: bool,
) {
    let attrs = attrs(db, font);
    if truncate {
        buffer.set_wrap(Wrap::None);
        buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
    }
    let Some(icon) = icon else {
        set_text(buffer, text, &attrs, align);
        return;
    };
    let glyph = icon.to_string();
    let icon_attrs = Attrs::new()
        .family(Family::Name(ICON_FAMILY))
        .metrics(Metrics::new(font.size * ICON_SCALE, font.size * 1.3))
        .color(glyphon::Color::rgba(0, 0, 0, 0));
    // An en space (half the font size) between the icon and the text, stretched
    // or shrunk to the widget's `gap` where it sets one (letter spacing is in
    // the span's ems).
    let space = if text.is_empty() { "" } else { " " };
    let space_attrs = match font.icon_gap {
        Some(gap) if font.size > 0.0 => attrs.clone().letter_spacing(gap / font.size - 0.5),
        _ => attrs.clone(),
    };
    buffer.set_rich_text(
        [(glyph.as_str(), icon_attrs), (space, space_attrs), (text, attrs.clone())],
        &attrs,
        Shaping::Advanced,
        align,
    );
    style_buffer(buffer);
}

/// A buffer holding just `icon`, as a label's icon is drawn: at `size` times
/// [`ICON_SCALE`], in a line as tall as the label's.
pub fn icon_buffer(fonts: &mut FontSystem, icon: char, size: f32) -> Buffer {
    let mut buffer = Buffer::new(fonts, Metrics::new(size * ICON_SCALE, size * 1.3));
    buffer.set_size(None, None);
    let font = icon_font(size * ICON_SCALE);
    let attrs = attrs(fonts.db(), &font);
    buffer.set_text(&icon.to_string(), &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    buffer
}

/// The font an icon is drawn in at `size`.
pub fn icon_font(size: f32) -> Font {
    Font {
        families: Arc::from(vec![ICON_FAMILY.to_owned()]),
        size,
        weight: 400,
        regular: 400,
        italic: false,
        icon_gap: None,
        letter_spacing: 0.0,
    }
}

/// The font weight setting's range, and its steps: few, as each is a face of its own to
/// shape and draw.
pub const FONT_WEIGHTS: std::ops::RangeInclusive<u16> = 300..=700;
pub const FONT_WEIGHT_STEP: u16 = 25;

/// The weight that text of `weight` is drawn at in `family`, where text of weight 400 is
/// drawn at `regular`: as much heavier or lighter, as far as the family goes. Only the
/// UI's two variable fonts move: a family is matched at its faces' exact weights, so in
/// Space Mono (regular and bold alone) anything between would come out in another font.
pub fn drawn_weight(family: Family, weight: u16, regular: u16) -> u16 {
    let (least, most) = match family {
        _ if regular == 400 => return weight,
        Family::SansSerif | Family::Name(UI_FAMILY) => (100, 900),
        Family::Name(GROTESK_FAMILY) => (300, 700),
        _ => return weight,
    };
    (weight + regular).saturating_sub(400).clamp(least, most)
}

/// Shaping attributes for `font`.
pub fn attrs<'a>(db: &Database, font: &'a Font) -> Attrs<'a> {
    let family = family(db, &font.families);
    let attrs = Attrs::new().family(family).weight(Weight(drawn_weight(family, font.weight, font.regular)));
    let attrs = if font.italic { attrs.style(glyphon::Style::Italic) } else { attrs };
    // (In ems.)
    if font.letter_spacing != 0.0 && font.size > 0.0 {
        attrs.letter_spacing(font.letter_spacing / font.size)
    } else {
        attrs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_font_weight_is_drawn_in_the_font_itself() {
        let mut fonts = system();
        let mut look = |family: &str, weight: u16, regular: u16| {
            let font = Font {
                families: Arc::from([family.to_owned()]),
                weight,
                regular,
                size: 13.0,
                ..Font::default()
            };
            let mut buffer = Buffer::new(&mut fonts, Metrics::new(13.0, 17.0));
            let attrs = attrs(fonts.db(), &font);
            buffer.set_text("Mail, 3 unread", &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(&mut fonts, false);
            let run = buffer.layout_runs().next().unwrap();
            for g in run.glyphs {
                assert_eq!(
                    fonts.db().face(g.font_id).unwrap().families[0].0,
                    family,
                    "{weight} at {regular}"
                );
            }
            (run.glyphs[0].font_weight.0, run.line_w)
        };
        for family in [GROTESK_FAMILY, UI_FAMILY] {
            let mut last = 0.0;
            for regular in FONT_WEIGHTS.step_by(FONT_WEIGHT_STEP.into()) {
                let (drawn, width) = look(family, 400, regular);
                assert_eq!(drawn, regular);
                assert!(width > last, "{family} {regular}: {width} after {last}");
                last = width;
            }
        }
        // Bold keeps its distance until the font runs out.
        assert_eq!(look(GROTESK_FAMILY, 600, 475).0, 675);
        assert_eq!(look(GROTESK_FAMILY, 600, 600).0, 700);
        assert_eq!(look(UI_FAMILY, 600, 600).0, 800);
        // Space Mono has two weights, and keeps them.
        assert_eq!(look(MONO_FAMILY, 400, 575), look(MONO_FAMILY, 400, 400));
        assert_eq!(look(MONO_FAMILY, 700, 575), look(MONO_FAMILY, 700, 400));
    }

    /// The family of every glyph in `text`, shaped as sans-serif at `weight`.
    fn families(fonts: &mut FontSystem, text: &str, weight: Weight) -> Vec<String> {
        let mut buffer = Buffer::new(fonts, Metrics::new(16.0, 20.0));
        buffer.set_size(Some(400.0), None);
        let attrs = Attrs::new().family(Family::SansSerif).weight(weight);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let ids: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|g| g.font_id)).collect();
        ids.iter().map(|id| fonts.db().face(*id).map_or("?".into(), |f| f.families[0].0.clone())).collect()
    }

    /// Each HTML face is built in, in all four styles (Gelasio's weights are a
    /// variable axis), and is what its text is shaped with: not a fallback.
    #[test]
    fn the_html_fonts_shape_in_every_style() {
        let mut fonts = ui_only();
        for family in
            [ARIAL_FAMILY, TIMES_FAMILY, COURIER_FAMILY, CALIBRI_FAMILY, CAMBRIA_FAMILY, GEORGIA_FAMILY]
        {
            let mut faces = std::collections::BTreeSet::new();
            for (weight, italic) in [(400, false), (700, false), (400, true), (700, true)] {
                let mut buffer = Buffer::new(&mut fonts, Metrics::new(16.0, 20.0));
                let attrs = Attrs::new().family(Family::Name(family)).weight(Weight(weight));
                let attrs = if italic { attrs.style(glyphon::Style::Italic) } else { attrs };
                buffer.set_text("Hamburgefonstiv", &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut fonts, false);
                let glyphs: Vec<_> = buffer.layout_runs().flat_map(|r| r.glyphs.to_vec()).collect();
                assert!(glyphs.len() >= 13, "{family}: {} glyphs (some faces join letters)", glyphs.len());
                for g in &glyphs {
                    let face = fonts.db().face(g.font_id).unwrap();
                    assert_eq!(face.families[0].0, family, "{weight} {italic}");
                    assert_eq!(
                        face.style == glyphon::fontdb::Style::Italic,
                        italic,
                        "{family} {weight} italic {italic}"
                    );
                }
                faces.insert((glyphs[0].font_id, (glyphs.iter().map(|g| g.w).sum::<f32>() * 100.0) as i32));
            }
            assert_eq!(faces.len(), 4, "{family}: four different styles");
        }
    }

    /// Liberation Sans and Mono are as wide as Arial and Courier New, glyph by
    /// glyph: at 2048 px (their units per em), Arial's advance widths.
    #[test]
    fn liberation_has_arial_and_courier_widths() {
        let mut fonts = ui_only();
        let widths = |fonts: &mut FontSystem, family: &str, text: &str| -> Vec<f32> {
            let mut buffer = Buffer::new(fonts, Metrics::new(2048.0, 2400.0));
            buffer.set_text(text, &Attrs::new().family(Family::Name(family)), Shaping::Advanced, None);
            buffer.shape_until_scroll(fonts, false);
            buffer.layout_runs().flat_map(|r| r.glyphs.iter().map(|g| g.w.round())).collect()
        };
        assert_eq!(widths(&mut fonts, ARIAL_FAMILY, "Hamr"), [1479.0, 1139.0, 1706.0, 682.0]);
        assert_eq!(widths(&mut fonts, COURIER_FAMILY, "iW."), [1229.0; 3]);
    }

    /// A soft hyphen (`&shy;`) takes no room where a line doesn't break at
    /// it, as simplehtml's layout assumes (#803).
    #[test]
    fn a_soft_hyphen_is_drawn_only_where_a_line_breaks() {
        let mut fonts = ui_only();
        let width = |fonts: &mut FontSystem, text: &str| {
            let mut buffer = Buffer::new(fonts, Metrics::new(16.0, 20.0));
            buffer.set_text(text, &Attrs::new(), Shaping::Advanced, None);
            buffer.shape_until_scroll(fonts, false);
            buffer.layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
        };
        let plain = width(&mut fonts, "hyphenation");
        assert!(plain > 0.0);
        assert!((width(&mut fonts, "hy\u{ad}phen\u{ad}ation") - plain).abs() < 0.01);
    }

    #[test]
    fn icons_are_characters_of_the_built_in_icon_font() {
        let mut fonts = ui_only();
        assert!(has_family(fonts.db(), ICON_FAMILY), "the icon font is loaded under its family name");
        let play = icon("play").expect("Lucide has a play icon");
        assert_eq!(icon("no-such-icon"), None);
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(16.0, 20.0));
        buffer.set_size(None, None);
        let font = icon_font(16.0);
        let attrs = attrs(fonts.db(), &font);
        buffer.set_text(&play.to_string(), &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let glyphs: Vec<_> = buffer
            .layout_runs()
            .flat_map(|r| r.glyphs.iter().map(|g| (g.font_id, g.glyph_id, g.w)))
            .collect();
        assert_eq!(glyphs.len(), 1);
        let (id, glyph, w) = glyphs[0];
        assert_eq!(fonts.db().face(id).unwrap().families[0].0, ICON_FAMILY);
        assert!(glyph != 0 && w > 10.0, "a real glyph, about a square: {glyph} {w}");
    }

    #[test]
    fn a_font_list_picks_the_first_installed_family() {
        let fonts = ui_only();
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let pick = |names: &[&str]| format!("{:?}", family(fonts.db(), &list(names)));
        assert_eq!(
            pick(&["Not A Font", "Inter Variable", "serif"]),
            format!("{:?}", Family::Name("Inter Variable"))
        );
        assert_eq!(pick(&["Not A Font", "monospace"]), format!("{:?}", Family::Monospace));
        assert_eq!(pick(&["Not A Font"]), format!("{:?}", Family::SansSerif));
    }

    #[test]
    fn sans_serif_is_inter_at_the_weights_the_renderer_uses() {
        let mut fonts = system();
        for weight in [Weight::NORMAL, Weight::SEMIBOLD] {
            let found = families(&mut fonts, "Mail · 3 unread", weight);
            assert!(!found.is_empty());
            assert!(found.iter().all(|f| f == UI_FAMILY), "weight {}: {found:?}", weight.0);
        }
    }

    /// Shape `text` in `family` (a CSS name), and the family and whether the face is
    /// italic and its weight, for every glyph.
    fn faces(
        fonts: &mut FontSystem,
        text: &str,
        family: &str,
        weight: u16,
        italic: bool,
    ) -> Vec<(String, bool, u16)> {
        let font = Font {
            families: Arc::from(vec![family.to_owned()]),
            size: 16.0,
            weight,
            italic,
            ..Font::default()
        };
        let mut buffer = Buffer::new(fonts, Metrics::new(16.0, 20.0));
        buffer.set_size(Some(400.0), None);
        let attrs = attrs(fonts.db(), &font);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let ids: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|g| g.font_id)).collect();
        ids.iter()
            .map(|id| {
                let f = fonts.db().face(*id).unwrap();
                (f.families[0].0.clone(), f.style != glyphon::fontdb::Style::Normal, f.weight.0)
            })
            .collect()
    }

    #[test]
    fn space_grotesk_and_space_mono_are_built_in_and_monospace_is_space_mono() {
        let mut fonts = ui_only();
        let all = |found: &[(String, bool, u16)], family: &str| found.iter().all(|f| f.0 == family);
        let mono = faces(&mut fonts, "ls -la", "monospace", 400, false);
        assert!(!mono.is_empty() && all(&mono, MONO_FAMILY), "{mono:?}");
        let grotesk = faces(&mut fonts, "Heading", GROTESK_FAMILY, 700, false);
        assert!(all(&grotesk, GROTESK_FAMILY), "{grotesk:?}");
        // Space Mono's four faces are each picked by weight and style.
        for (weight, italic) in [(400, false), (700, false), (400, true), (700, true)] {
            let found = faces(&mut fonts, "code", MONO_FAMILY, weight, italic);
            assert!(
                found.iter().all(|f| *f == (MONO_FAMILY.to_owned(), italic, weight)),
                "{weight} {italic}: {found:?}"
            );
        }
        // Monospace: every letter as wide as every other.
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(16.0, 20.0));
        buffer.set_size(None, None);
        let font = Font {
            families: Arc::from(vec!["monospace".to_owned()]),
            size: 16.0,
            weight: 400,
            italic: false,
            ..Font::default()
        };
        let a = attrs(fonts.db(), &font);
        buffer.set_text("iiWW", &a, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let widths: Vec<f32> = buffer.layout_runs().flat_map(|r| r.glyphs.iter().map(|g| g.w)).collect();
        assert!(widths.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01), "{widths:?}");
    }

    /// Regression: with no fonts installed (a bare image), text used to have nothing
    /// to shape with. The bundled font alone must be enough.
    #[test]
    fn text_shapes_with_no_system_fonts() {
        let mut db = Database::new();
        add_ui_font(&mut db);
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let found = families(&mut fonts, "Settings", Weight::NORMAL);
        assert_eq!(found.len(), "Settings".len());
        assert!(found.iter().all(|f| f == UI_FAMILY), "{found:?}");
    }
}
