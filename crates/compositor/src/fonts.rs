//! Fonts: the UI font, built into the binary, and the system's own.
//!
//! Inter (variable, so every weight from one file) is the sans-serif face on every
//! target, so text looks the same hosted on the Mac, in QEMU and on the Pi, and the
//! compositor doesn't depend on the image's font packages. System fonts are loaded
//! too: other families a style names (`font-family`), and fallbacks for scripts
//! Inter doesn't cover. On the device those are the image's DejaVu families, which
//! also stand for `serif` and `monospace`. Only fonts on the device are used:
//! nothing is downloaded, and apps can't bring their own yet.
//!
//! Icons come from Lucide's icon font, also built in: each icon is one character
//! in it (see [`icon`]), so icons are shaped, sized and coloured like text.
//!
//! Inter is under the SIL Open Font License 1.1: `fonts/Inter-LICENSE.txt`.
//! Lucide (1.84.0, from `lucide-static`) is under the ISC License:
//! `fonts/Lucide-LICENSE.txt`.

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
    let rest = if text.is_empty() { String::new() } else { format!(" {text}") };
    buffer.set_rich_text(
        [(glyph.as_str(), icon_attrs), (rest.as_str(), attrs.clone())],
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
    Font { families: Arc::from(vec![ICON_FAMILY.to_owned()]), size, weight: 400, italic: false }
}

/// A font system with the system fonts plus Inter as the sans-serif family.
pub fn system() -> FontSystem {
    let mut fonts = FontSystem::new();
    add_ui_font(fonts.db_mut());
    // The image's families, for the generic names, where they're installed.
    for (family, set) in [
        ("DejaVu Serif", Database::set_serif_family as fn(&mut Database, String)),
        ("DejaVu Sans Mono", Database::set_monospace_family),
    ] {
        if has_family(fonts.db(), family) {
            set(fonts.db_mut(), family.to_owned());
        }
    }
    fonts
}

/// Whether a font of `family` is installed.
pub fn has_family(db: &Database, family: &str) -> bool {
    db.faces().any(|f| f.families.iter().any(|(name, _)| name == family))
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
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

/// Load Inter into `db` and make it what `Family::SansSerif` resolves to, and
/// load the icon font.
fn add_ui_font(db: &mut Database) {
    // Borrowed static slices, so the fonts (880 KB and 1 MB) aren't copied.
    db.load_font_source(Source::Binary(Arc::new(INTER)));
    db.load_font_source(Source::Binary(Arc::new(LUCIDE)));
    db.set_sans_serif_family(UI_FAMILY);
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
