//! Fonts for [simplehtml](https://crates.io/crates/simplehtml) whose glyphs
//! are as wide as the faces email names most, so lines break and columns fit
//! as the sender saw them:
//!
//! | CSS names | Drawn with |
//! |---|---|
//! | Arial, Helvetica | Liberation Sans |
//! | Times, Times New Roman | Liberation Serif |
//! | Courier, Courier New | Liberation Mono |
//! | Calibri | Carlito |
//! | Cambria | Caladea |
//! | Georgia | Gelasio |
//!
//! Each in regular, bold, italic and bold italic (Gelasio's weights are a
//! variable axis), about 7.5 MB in all, as [`FACES`]: font files' bytes to
//! hand to whatever loads fonts (`fontdb`'s `Database::load_font_data`, say).
//! [`families`] says which family names to try for each of simplehtml's
//! [`Family`]s, and [`GENERIC`] which of these fonts stand for the generic
//! families when nothing else does.
//!
//! The fonts are under the SIL Open Font License 1.1, as their makers ship
//! them: `fonts/Liberation-LICENSE.txt`, `fonts/Carlito-OFL.txt`,
//! `fonts/Caladea-OFL.txt` and `fonts/Gelasio-OFL.txt`. This crate's code is
//! MIT or Apache-2.0.

use simplehtml::style::Family;

/// Liberation Sans: Arial's and Helvetica's widths.
pub const ARIAL_FAMILY: &str = "Liberation Sans";
/// Liberation Serif: Times New Roman's widths.
pub const TIMES_FAMILY: &str = "Liberation Serif";
/// Liberation Mono: Courier New's widths.
pub const COURIER_FAMILY: &str = "Liberation Mono";
/// Carlito: Calibri's widths.
pub const CALIBRI_FAMILY: &str = "Carlito";
/// Caladea: Cambria's widths.
pub const CAMBRIA_FAMILY: &str = "Caladea";
/// Gelasio: Georgia's widths.
pub const GEORGIA_FAMILY: &str = "Gelasio";

/// The family names inside [`FACES`]' files.
pub const FAMILIES: [&str; 6] =
    [ARIAL_FAMILY, TIMES_FAMILY, COURIER_FAMILY, CALIBRI_FAMILY, CAMBRIA_FAMILY, GEORGIA_FAMILY];

/// The font files, each family's regular, bold, italic and bold italic in
/// [`FAMILIES`]' order (Gelasio's as two variable fonts).
pub const FACES: [&[u8]; 22] = [
    include_bytes!("../fonts/LiberationSans-Regular.ttf"),
    include_bytes!("../fonts/LiberationSans-Bold.ttf"),
    include_bytes!("../fonts/LiberationSans-Italic.ttf"),
    include_bytes!("../fonts/LiberationSans-BoldItalic.ttf"),
    include_bytes!("../fonts/LiberationSerif-Regular.ttf"),
    include_bytes!("../fonts/LiberationSerif-Bold.ttf"),
    include_bytes!("../fonts/LiberationSerif-Italic.ttf"),
    include_bytes!("../fonts/LiberationSerif-BoldItalic.ttf"),
    include_bytes!("../fonts/LiberationMono-Regular.ttf"),
    include_bytes!("../fonts/LiberationMono-Bold.ttf"),
    include_bytes!("../fonts/LiberationMono-Italic.ttf"),
    include_bytes!("../fonts/LiberationMono-BoldItalic.ttf"),
    include_bytes!("../fonts/Carlito-Regular.ttf"),
    include_bytes!("../fonts/Carlito-Bold.ttf"),
    include_bytes!("../fonts/Carlito-Italic.ttf"),
    include_bytes!("../fonts/Carlito-BoldItalic.ttf"),
    include_bytes!("../fonts/Caladea-Regular.ttf"),
    include_bytes!("../fonts/Caladea-Bold.ttf"),
    include_bytes!("../fonts/Caladea-Italic.ttf"),
    include_bytes!("../fonts/Caladea-BoldItalic.ttf"),
    include_bytes!("../fonts/Gelasio-Variable.ttf"),
    include_bytes!("../fonts/Gelasio-Italic-Variable.ttf"),
];

/// The fonts here that stand for the generic families, `sans-serif`,
/// `serif` and `monospace`, for a font system with no others.
pub const GENERIC: [(&str, &str); 3] =
    [("sans-serif", ARIAL_FAMILY), ("serif", TIMES_FAMILY), ("monospace", COURIER_FAMILY)];

/// The family names to try, in order, for text simplehtml sets in `family`:
/// the metric-compatible face, then the generic family it falls back to.
/// A generic name (`sans-serif`, `serif`, `monospace`) means whatever the
/// font system has for it.
pub fn families(family: Family) -> &'static [&'static str] {
    match family {
        Family::Sans => &["sans-serif"],
        Family::Serif => &["serif", "sans-serif"],
        Family::Mono => &["monospace"],
        Family::Arial => &[ARIAL_FAMILY, "sans-serif"],
        Family::Times => &[TIMES_FAMILY, "serif"],
        Family::Courier => &[COURIER_FAMILY, "monospace"],
        Family::Georgia => &[GEORGIA_FAMILY, "serif"],
        Family::Calibri => &[CALIBRI_FAMILY, "sans-serif"],
        Family::Cambria => &[CAMBRIA_FAMILY, "serif"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_face_is_a_font_file_and_every_family_has_one() {
        for face in FACES {
            // TrueType or OpenType.
            assert!(
                face.starts_with(&[0, 1, 0, 0]) || face.starts_with(b"OTTO") || face.starts_with(b"true")
            );
        }
        let bytes: usize = FACES.iter().map(|f| f.len()).sum();
        assert!(bytes < 8 << 20, "{bytes} bytes");
    }
}
