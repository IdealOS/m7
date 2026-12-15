//! Fonts: the UI font and a few others, built into the binary, and the system's own.
//!
//! Inter (variable, so every weight from one file) is the sans-serif face on every
//! target, so text looks the same hosted on the Mac, in QEMU and on the Pi, and the
//! compositor doesn't depend on the image's font packages. System fonts are loaded
//! too: other families a style names (`font-family`), and fallbacks for scripts
//! Inter doesn't cover. On the device those are the image's DejaVu families, and
//! DejaVu Serif stands for `serif`. Only fonts on the device are used: nothing is
//! downloaded, and apps can't bring their own yet.
//!
//! Also built in, by name: Space Grotesk (variable) and Space Mono (regular, bold
//! and their italics). Space Mono is `monospace` everywhere, the terminal's too.
//!
//! Icons come from Lucide's icon font, also built in: each icon is one character
//! in it (see [`icon`]), so icons are shaped, sized and coloured like text.
//!
//! Inter is under the SIL Open Font License 1.1: `fonts/Inter-LICENSE.txt`.
//! Lucide (1.84.0, from `lucide-static`) is under the ISC License:
//! `fonts/Lucide-LICENSE.txt`. Space Grotesk and Space Mono are under the SIL Open
//! Font License 1.1: `fonts/SpaceGrotesk-LICENSE.txt` and `fonts/SpaceMono-LICENSE.txt`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use glyphon::cosmic_text::{Align, Ellipsize, EllipsizeHeightLimit, Wrap};
use glyphon::fontdb::{Database, Source};
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight};

use crate::style::Font;

const INTER: &[u8] = include_bytes!("../fonts/InterVariable.ttf");
/// The family name inside the font file.
pub const UI_FAMILY: &str = "Inter Variable";
const LUCIDE: &[u8] = include_bytes!("../fonts/Lucide.ttf");
/// The icon font's family name inside its file.
pub const ICON_FAMILY: &str = "lucide";
/// Other built-in fonts, available by family name.
const EXTRA: [&[u8]; 5] = [
    include_bytes!("../fonts/SpaceGrotesk.ttf"),
    include_bytes!("../fonts/SpaceMono-Regular.ttf"),
    include_bytes!("../fonts/SpaceMono-Bold.ttf"),
    include_bytes!("../fonts/SpaceMono-Italic.ttf"),
    include_bytes!("../fonts/SpaceMono-BoldItalic.ttf"),
];
/// Fonts for HTML (#802) whose glyphs are as wide as the faces email names
/// most, so lines break and columns fit as the sender saw them: Liberation
/// Sans, Serif and Mono for Arial, Times and Courier, Carlito for Calibri,
/// Caladea for Cambria and Gelasio for Georgia, as their makers ship them
/// (each under the SIL Open Font License 1.1; see fonts/html/). About 7.5 MB,
/// mapped in place like the others: a face costs memory only once drawn.
const HTML: [&[u8]; 22] = [
    include_bytes!("../fonts/html/LiberationSans-Regular.ttf"),
    include_bytes!("../fonts/html/LiberationSans-Bold.ttf"),
    include_bytes!("../fonts/html/LiberationSans-Italic.ttf"),
    include_bytes!("../fonts/html/LiberationSans-BoldItalic.ttf"),
    include_bytes!("../fonts/html/LiberationSerif-Regular.ttf"),
    include_bytes!("../fonts/html/LiberationSerif-Bold.ttf"),
    include_bytes!("../fonts/html/LiberationSerif-Italic.ttf"),
    include_bytes!("../fonts/html/LiberationSerif-BoldItalic.ttf"),
    include_bytes!("../fonts/html/LiberationMono-Regular.ttf"),
    include_bytes!("../fonts/html/LiberationMono-Bold.ttf"),
    include_bytes!("../fonts/html/LiberationMono-Italic.ttf"),
    include_bytes!("../fonts/html/LiberationMono-BoldItalic.ttf"),
    include_bytes!("../fonts/html/Carlito-Regular.ttf"),
    include_bytes!("../fonts/html/Carlito-Bold.ttf"),
    include_bytes!("../fonts/html/Carlito-Italic.ttf"),
    include_bytes!("../fonts/html/Carlito-BoldItalic.ttf"),
    include_bytes!("../fonts/html/Caladea-Regular.ttf"),
    include_bytes!("../fonts/html/Caladea-Bold.ttf"),
    include_bytes!("../fonts/html/Caladea-Italic.ttf"),
    include_bytes!("../fonts/html/Caladea-BoldItalic.ttf"),
    include_bytes!("../fonts/html/Gelasio-Variable.ttf"),
    include_bytes!("../fonts/html/Gelasio-Italic-Variable.ttf"),
];
/// The family names inside the HTML fonts' files.
pub const ARIAL_FAMILY: &str = "Liberation Sans";
pub const TIMES_FAMILY: &str = "Liberation Serif";
pub const COURIER_FAMILY: &str = "Liberation Mono";
pub const CALIBRI_FAMILY: &str = "Carlito";
pub const CAMBRIA_FAMILY: &str = "Caladea";
pub const GEORGIA_FAMILY: &str = "Gelasio";
const HTML_FAMILIES: [&str; 6] =
    [ARIAL_FAMILY, TIMES_FAMILY, COURIER_FAMILY, CALIBRI_FAMILY, CAMBRIA_FAMILY, GEORGIA_FAMILY];
/// Space Grotesk's family name inside its file.
pub const GROTESK_FAMILY: &str = "Space Grotesk";
/// The built-in monospace family, what `monospace` means.
pub const MONO_FAMILY: &str = "Space Mono";
/// Each icon's character in the icon font, by its Lucide name (`play`).
const CODEPOINTS: &str = include_str!("../fonts/lucide-codepoints.json");

/// Icon `name`'s character in the icon font (`ICON_FAMILY`), if Lucide has an
/// icon by that name.
pub fn icon(name: &str) -> Option<char> {
    static ICONS: OnceLock<HashMap<String, u32>> = OnceLock::new();
    let icons = ICONS.get_or_init(|| serde_json::from_str(CODEPOINTS).expect("the codepoints are JSON"));
    icons.get(name).copied().and_then(char::from_u32)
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
        buffer.set_text(text, &attrs, Shaping::Advanced, align);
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
        italic: false,
        icon_gap: None,
    }
}

/// A font system with the system fonts plus the built-in ones: Inter as
/// sans-serif, Space Mono as monospace.
pub fn system() -> FontSystem {
    let mut fonts = FontSystem::new();
    add_ui_font(fonts.db_mut());
    // The image's serif family, where it's installed.
    if has_family(fonts.db(), "DejaVu Serif") {
        fonts.db_mut().set_serif_family("DejaVu Serif");
    }
    let (locale, db) = fonts.into_locale_and_db();
    FontSystem::new_with_locale_and_db_and_fallback(locale, db, Fallbacks)
}

/// The platform's font fallback, but never to the HTML fonts. They cover only
/// what Inter covers (Latin, Greek and Cyrillic), so they're never the font a
/// missing character is found in; and when no font has it (Arabic or CJK with
/// only the built-in fonts), cosmic-text's last resort shapes the text with
/// every face in turn, which 22 more faces made 3 ms slower per page (#802).
struct Fallbacks;

impl glyphon::cosmic_text::Fallback for Fallbacks {
    fn common_fallback(&self) -> &[&'static str] {
        glyphon::cosmic_text::PlatformFallback.common_fallback()
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        static FORBIDDEN: OnceLock<Vec<&'static str>> = OnceLock::new();
        FORBIDDEN.get_or_init(|| {
            let platform = glyphon::cosmic_text::PlatformFallback.forbidden_fallback().iter().copied();
            platform.chain(HTML_FAMILIES).collect()
        })
    }

    fn script_fallback(&self, script: unicode_script::Script, locale: &str) -> &[&'static str] {
        glyphon::cosmic_text::PlatformFallback.script_fallback(script, locale)
    }
}

/// Whether a font of `family` is installed.
pub fn has_family(db: &Database, family: &str) -> bool {
    db.faces().any(|f| f.families.iter().any(|(name, _)| name == family))
}

/// The families installed, by name and in order, to choose one from: not the
/// icon font, nor a Mac's hidden ones (`.SF NS`).
pub fn installed(db: &Database) -> Vec<String> {
    let names: std::collections::BTreeSet<&String> =
        db.faces().filter_map(|f| f.families.first().map(|(name, _)| name)).collect();
    names.into_iter().filter(|n| *n != ICON_FAMILY && !n.starts_with('.')).cloned().collect()
}

/// The first of `families` that's installed (a generic name always is), or
/// sans-serif if none is.
pub fn family<'a>(db: &Database, families: &'a [String]) -> Family<'a> {
    for f in families {
        match f.as_str() {
            "sans-serif" | "system-ui" => return Family::SansSerif,
            "serif" => return Family::Serif,
            "monospace" => return Family::Monospace,
            name if has_family(db, name) => return Family::Name(name),
            _ => {}
        }
    }
    Family::SansSerif
}

/// Shaping attributes for `font`.
pub fn attrs<'a>(db: &Database, font: &'a Font) -> Attrs<'a> {
    let attrs = Attrs::new().family(family(db, &font.families)).weight(Weight(font.weight));
    if font.italic { attrs.style(glyphon::Style::Italic) } else { attrs }
}

/// A font system with only the bundled UI font: what tests use, since loading every
/// system font takes a while.
pub fn ui_only() -> FontSystem {
    let mut db = Database::new();
    add_ui_font(&mut db);
    FontSystem::new_with_locale_and_db_and_fallback("en-US".into(), db, Fallbacks)
}

/// Load the built-in fonts into `db`: Inter as what `Family::SansSerif`
/// resolves to, Space Mono as `Family::Monospace`, the icon font, Space Grotesk,
/// and the HTML fonts.
fn add_ui_font(db: &mut Database) {
    // Borrowed static slices, so the fonts (about 10 MB in all) aren't copied.
    for font in [INTER, LUCIDE].into_iter().chain(EXTRA).chain(HTML) {
        db.load_font_source(Source::Binary(Arc::new(font)));
    }
    db.set_sans_serif_family(UI_FAMILY);
    db.set_monospace_family(MONO_FAMILY);
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let font =
            Font { families: Arc::from(vec![family.to_owned()]), size: 16.0, weight, italic, icon_gap: None };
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
            icon_gap: None,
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
