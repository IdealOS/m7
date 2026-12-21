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
//! and their italics). Space Mono is `monospace` everywhere, the terminal's too.
//!
//! Icons come from Lucide's icon font, also built in: each icon is one character
//! in it (the compositor's `fonts::icon`), so icons are shaped, sized and coloured like text.
//!
//! Inter is under the SIL Open Font License 1.1: `fonts/Inter-LICENSE.txt`.
//! Lucide (1.84.0, from `lucide-static`) is under the ISC License:
//! `fonts/Lucide-LICENSE.txt`. Space Grotesk and Space Mono are under the SIL Open
//! Font License 1.1: `fonts/SpaceGrotesk-LICENSE.txt` and `fonts/SpaceMono-LICENSE.txt`.

use std::sync::{Arc, OnceLock};

use cosmic_text::fontdb::{Database, Source};
use cosmic_text::{Family, FontSystem};
use simplehtml::style::Family as HtmlFamily;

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

/// The platform's font fallback, but never to the HTML fonts. They cover only
/// what Inter covers (Latin, Greek and Cyrillic), so they're never the font a
/// missing character is found in; and when no font has it (Arabic or CJK with
/// only the built-in fonts), cosmic-text's last resort shapes the text with
/// every face in turn, which 22 more faces made 3 ms slower per page (#802).
struct Fallbacks;

impl cosmic_text::Fallback for Fallbacks {
    fn common_fallback(&self) -> &[&'static str] {
        cosmic_text::PlatformFallback.common_fallback()
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        static FORBIDDEN: OnceLock<Vec<&'static str>> = OnceLock::new();
        FORBIDDEN.get_or_init(|| {
            let platform = cosmic_text::PlatformFallback.forbidden_fallback().iter().copied();
            platform.chain(HTML_FAMILIES).collect()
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
/// icon font, nor a Mac's hidden ones (`.SF NS`).
pub fn installed(db: &Database) -> Vec<String> {
    let names: std::collections::BTreeSet<&String> =
        db.faces().filter_map(|f| f.families.first().map(|(name, _)| name)).collect();
    names.into_iter().filter(|n| *n != ICON_FAMILY && !n.starts_with('.')).cloned().collect()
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
/// and the HTML fonts.
pub fn add_ui_font(db: &mut Database) {
    // Borrowed static slices, so the fonts (about 10 MB in all) aren't copied.
    for font in [INTER, LUCIDE].into_iter().chain(EXTRA).chain(HTML) {
        db.load_font_source(Source::Binary(Arc::new(font)));
    }
    db.set_sans_serif_family(UI_FAMILY);
    db.set_monospace_family(MONO_FAMILY);
}
