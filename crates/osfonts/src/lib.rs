//! Fonts: the UI font and a few others, built into the binary, and the system's own.
//! The compositor draws with them, and `page-worker` prints with them, so what's
//! printed has the lines it had on screen.
//!
//! Inter (variable, so every weight from one file) is the sans-serif face on every
//! target, so text looks the same hosted on the Mac, in QEMU and on the Pi, and the
//! system doesn't depend on the image's font packages. System fonts are loaded
//! too: other families a style names (`font-family`), and fallbacks for scripts
//! Inter doesn't cover. On the device those are the image's DejaVu families, and
//! DejaVu Serif stands for `serif`. Only fonts on the device are used: nothing is
//! downloaded, and apps can't bring their own yet.
//!
//! Also built in, by name: Space Grotesk (variable) and Space Mono (regular, bold
//! and their italics). Space Mono is `monospace` everywhere, the terminal's too. And
//! Anton, one heavy, narrow weight much like Impact, for captions and posters.
//!
//! Emoji are drawn in Noto Color Emoji, also built in: pictures in the font (CBDT,
//! 136 x 128 pixels each), scaled to the text's size. [`emoji`] finds them in a
//! text. Only text drawn as pictures has them: not text drawn from its outlines
//! (256 physical pixels and up, stroked or shadowed, or in a transform), where
//! they leave a gap.
//!
//! Icons come from Lucide's icon font, also built in: each icon is one character
//! in it (the compositor's `fonts::icon`), so icons are shaped, sized and coloured like text.
//!
//! Inter is under the SIL Open Font License 1.1: `fonts/Inter-LICENSE.txt`.
//! Lucide (1.84.0, from `lucide-static`) is under the ISC License:
//! `fonts/Lucide-LICENSE.txt`. Space Grotesk and Space Mono are under the SIL Open
//! Font License 1.1: `fonts/SpaceGrotesk-LICENSE.txt` and `fonts/SpaceMono-LICENSE.txt`.
//! So is Anton (`ofl/anton` in <https://github.com/google/fonts>): `fonts/Anton-LICENSE.txt`.
//! Noto Color Emoji (2.057, for Unicode 18: `2D/fonts/NotoColorEmoji.ttf` at tag
//! `v2026-09-24-unicode18_0` of <https://github.com/googlefonts/noto-emoji>) is
//! under it too: `fonts/NotoColorEmoji-LICENSE.txt`.

mod emoji;
pub use emoji::{attrs_list, emoji, set_text, style_buffer, style_emoji};

use std::sync::{Arc, OnceLock};

use cosmic_text::fontdb::{Database, Source};
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, Weight};
use simplehtml::layout::Font as HtmlFont;
use simplehtml::style::Family as HtmlFamily;

const INTER: &[u8] = include_bytes!("../fonts/InterVariable.ttf");
/// The family name inside the font file.
pub const UI_FAMILY: &str = "Inter Variable";
const LUCIDE: &[u8] = include_bytes!("../fonts/Lucide.ttf");
/// The icon font's family name inside its file.
pub const ICON_FAMILY: &str = "lucide";
/// About 10.5 MB, mapped in place: only the emoji drawn are read into memory.
const EMOJI: &[u8] = include_bytes!("../fonts/NotoColorEmoji.ttf");
/// The emoji font's family name inside its file.
pub const EMOJI_FAMILY: &str = "Noto Color Emoji";
/// Other built-in fonts, available by family name.
const EXTRA: [&[u8]; 6] = [
    include_bytes!("../fonts/Anton-Regular.ttf"),
    include_bytes!("../fonts/SpaceGrotesk.ttf"),
    include_bytes!("../fonts/SpaceMono-Regular.ttf"),
    include_bytes!("../fonts/SpaceMono-Bold.ttf"),
    include_bytes!("../fonts/SpaceMono-Italic.ttf"),
    include_bytes!("../fonts/SpaceMono-BoldItalic.ttf"),
];
/// Fonts for HTML (#802) whose glyphs are as wide as the faces email names
/// most, so lines break and columns fit as the sender saw them: see
/// `simplehtml_fonts`. About 7.5 MB, mapped in place like the others: a face
/// costs memory only once drawn.
const HTML: [&[u8]; 22] = simplehtml_fonts::FACES;
/// The family names inside the HTML fonts' files.
pub use simplehtml_fonts::{
    ARIAL_FAMILY, CALIBRI_FAMILY, CAMBRIA_FAMILY, COURIER_FAMILY, GEORGIA_FAMILY, TIMES_FAMILY,
};
const HTML_FAMILIES: [&str; 6] = simplehtml_fonts::FAMILIES;
/// Space Grotesk's family name inside its file.
pub const GROTESK_FAMILY: &str = "Space Grotesk";
/// The built-in monospace family, what `monospace` means.
pub const MONO_FAMILY: &str = "Space Mono";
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

/// The platform's font fallback, but with our emoji font for a Mac's own, last (so
/// a symbol is found in a text font if one has it) and after Inter (it has digits
/// and a space: text in a family that's missing took those from it), and never to
/// the HTML fonts. They cover only
/// what Inter covers (Latin, Greek and Cyrillic), so they're never the font a
/// missing character is found in; and when no font has it (Arabic or CJK with
/// only the built-in fonts), cosmic-text's last resort shapes the text with
/// every face in turn, which 22 more faces made 3 ms slower per page (#802).
struct Fallbacks;

/// A Mac's emoji font.
const MAC_EMOJI: &str = "Apple Color Emoji";

impl cosmic_text::Fallback for Fallbacks {
    fn common_fallback(&self) -> &[&'static str] {
        static COMMON: OnceLock<Vec<&'static str>> = OnceLock::new();
        COMMON.get_or_init(|| {
            let platform = cosmic_text::PlatformFallback.common_fallback().iter().copied();
            platform
                .filter(|f| ![MAC_EMOJI, EMOJI_FAMILY].contains(f))
                .chain([UI_FAMILY, EMOJI_FAMILY])
                .collect()
        })
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        static FORBIDDEN: OnceLock<Vec<&'static str>> = OnceLock::new();
        FORBIDDEN.get_or_init(|| {
            let platform = cosmic_text::PlatformFallback.forbidden_fallback().iter().copied();
            platform.chain(HTML_FAMILIES).chain([MAC_EMOJI]).collect()
        })
    }

    fn script_fallback(&self, script: unicode_script::Script, locale: &str) -> &[&'static str] {
        cosmic_text::PlatformFallback.script_fallback(script, locale)
    }
}

/// Whether a font of `family` is installed.
pub fn has_family(db: &Database, family: &str) -> bool {
    db.faces().any(|f| f.families.iter().any(|(name, _)| name == family))
}

/// The families installed, by name and in order, to choose one from: not the
/// icon or emoji fonts, nor a Mac's hidden ones (`.SF NS`).
pub fn installed(db: &Database) -> Vec<String> {
    let names: std::collections::BTreeSet<&String> =
        db.faces().filter_map(|f| f.families.first().map(|(name, _)| name)).collect();
    names
        .into_iter()
        .filter(|n| ![ICON_FAMILY, EMOJI_FAMILY].contains(&n.as_str()) && !n.starts_with('.'))
        .cloned()
        .collect()
}

/// The first of `families` that's installed (a generic name always is), or
/// sans-serif if none is.
pub fn family<'a, S: AsRef<str>>(db: &Database, families: &'a [S]) -> Family<'a> {
    for f in families {
        match f.as_ref() {
            "sans-serif" | "system-ui" => return Family::SansSerif,
            "serif" => return Family::Serif,
            "monospace" => return Family::Monospace,
            name if has_family(db, name) => return Family::Name(name),
            _ => {}
        }
    }
    Family::SansSerif
}

/// The families that text of an HTML page in `family` is set in, the first that's
/// there ([`family`]).
pub fn html_families(family: HtmlFamily) -> &'static [&'static str] {
    simplehtml_fonts::families(family)
}

/// The weight to ask for, for an HTML page's text in `font`: the nearest its
/// family comes in. cosmic-text takes a face only at the very weight asked for,
/// and otherwise goes to another family: semibold Arial came out in Space Mono.
pub fn html_weight(font: &HtmlFont) -> u16 {
    simplehtml_fonts::weight(font.family, font.weight)
}

/// How high a line is that says `line-height: normal`, in an HTML page's
/// `font`: the font's own ascent, descent and line gap, each rounded to a
/// pixel, as Chrome has it.
pub fn html_line_height(fonts: &mut FontSystem, font: &HtmlFont) -> f32 {
    let size = font.size.max(0.1);
    let attrs =
        Attrs::new().family(family(fonts.db(), html_families(font.family))).weight(Weight(html_weight(font)));
    let attrs = if font.italic { attrs.style(Style::Italic) } else { attrs };
    let mut buffer = Buffer::new(fonts, Metrics::new(size, size));
    buffer.set_text("x", &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    let used = buffer.layout_runs().flat_map(|r| r.glyphs).map(|g| (g.font_id, g.font_weight)).next();
    let height = used.and_then(|(id, weight)| fonts.get_font(id, weight)).map(|f| {
        let m = f.metrics();
        let px = |units: f32| (units.abs() * size / m.units_per_em as f32).round();
        px(m.ascent) + px(m.descent) + px(m.leading)
    });
    // No font, or one that says nothing of its lines.
    height.filter(|h| h.is_finite() && *h > 0.0).unwrap_or(size * 1.2)
}

/// Another font system with `fonts`' fonts and locale, for shaping on another
/// thread: it shapes text as `fonts` does. Its fonts' data is shared, not
/// copied, so it's quick to make.
pub fn like(fonts: &FontSystem) -> FontSystem {
    FontSystem::new_with_locale_and_db_and_fallback(fonts.locale().into(), fonts.db().clone(), Fallbacks)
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
/// the emoji font and the HTML fonts.
pub fn add_ui_font(db: &mut Database) {
    // Borrowed static slices, so the fonts (about 21 MB in all) aren't copied.
    for font in [INTER, LUCIDE, EMOJI].into_iter().chain(EXTRA).chain(HTML) {
        db.load_font_source(Source::Binary(Arc::new(font)));
    }
    db.set_sans_serif_family(UI_FAMILY);
    db.set_monospace_family(MONO_FAMILY);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_text_of_any_weight_is_in_its_own_family() {
        use HtmlFamily::*;
        let mut fonts = ui_only();
        for (family, name) in [
            (Sans, UI_FAMILY),
            (Mono, MONO_FAMILY),
            (Arial, ARIAL_FAMILY),
            (Times, TIMES_FAMILY),
            (Courier, COURIER_FAMILY),
            (Calibri, CALIBRI_FAMILY),
            (Cambria, CAMBRIA_FAMILY),
            (Georgia, GEORGIA_FAMILY),
        ] {
            for weight in [100, 300, 400, 500, 600, 650, 700, 800, 900] {
                let weight = html_weight(&HtmlFont { family, size: 16.0, weight, italic: false });
                let first = super::family(fonts.db(), html_families(family));
                let attrs = Attrs::new().family(first).weight(Weight(weight));
                let mut buffer = Buffer::new(&mut fonts, Metrics::new(16.0, 16.0));
                buffer.set_text("Order 42", &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut fonts, false);
                for g in buffer.layout_runs().flat_map(|r| r.glyphs) {
                    assert_eq!(fonts.db().face(g.font_id).unwrap().families[0].0, name, "{weight}");
                }
            }
        }
    }

    #[test]
    fn a_normal_line_height_is_the_fonts_own() {
        // Arial's and Times' stand-ins, as high as Chrome has the real ones.
        let mut fonts = ui_only();
        let mut height = |family, size| {
            html_line_height(&mut fonts, &HtmlFont { family, size, weight: 400, italic: false })
        };
        assert_eq!([12.0, 13.0, 16.0, 24.0].map(|s| height(HtmlFamily::Arial, s)), [14.0, 15.0, 18.0, 28.0]);
        assert_eq!(height(HtmlFamily::Times, 16.0), 18.0);
    }
}
