//! simplehtml's CPU painter (`simplehtml-paint`) against the compositor: each
//! corpus page the compositor keeps a pixel snapshot of (`tests/
//! html-snapshots/`), drawn here with the compositor's fonts at the same size,
//! should look the same but for anti-aliasing.
//!
//! The two blend differently (the compositor in linear light on its GPU, this
//! in sRGB as browsers do), so text and the edges of shapes differ a little
//! everywhere. What's compared is the rest: pixels away from any edge, each
//! channel within [`TOLERANCE`], and at most [`MOST_OFF`] of a page's pixels
//! may differ beyond that. A page out of place, a missing border, text on
//! another line or a lost background fail it. On a failure the pictures go
//! to `target/paint-compare/`.

mod paint;

use std::path::{Path, PathBuf};

use paint::{Picture, differences};
use simplehtml_paint::{NoImages, Painter, View};

const WIDTH: f32 = 600.0;
const HEIGHT: f32 = 800.0;
const TOLERANCE: u8 = 12;
const EDGE: u8 = 24;
/// The most pixels of a page that may differ, as a fraction.
const MOST_OFF: f64 = 0.01;
/// Stress pages the two draw differently for a reason already known, each
/// left out until it's fixed: the reason, and where it's tracked.
const KNOWN: &[(&str, &str)] = &[
    ("stress/shadows", "the compositor's shadows are lighter, blended in linear light (#1074)"),
    ("stress/mixed", "its cards' and banners' shadows, as stress/shadows's (#1074)"),
    ("stress/cjk", "the built-in fonts this draws with have no Chinese or Japanese"),
];

/// The built-in fonts, with the device's `serif` (`tests/fonts/`), which the
/// snapshots are drawn with too: a page in another font isn't as high, nor its
/// lines as long.
fn fonts() -> glyphon::FontSystem {
    let mut fonts = osfonts::ui_only();
    let db = fonts.db_mut();
    for file in ["DejaVuSerif.ttf", "DejaVuSerif-Bold.ttf"] {
        let path = root().join("crates/compositor/tests/fonts").join(file);
        db.load_font_file(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }
    db.set_serif_family("DejaVu Serif");
    osfonts::like(&fonts)
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn corpus_pages_draw_as_the_compositor_draws_them() {
    let snapshots = root().join("crates/compositor/tests/html-snapshots");
    let corpus = root().join("fixtures/html/corpus");
    let out = root().join("target/paint-compare");
    let list = std::fs::read_to_string(snapshots.join("pages.txt")).unwrap();
    let pages = list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let mut painter = Painter::with_font_system(fonts());
    let mut wrong = Vec::new();
    let mut report = Vec::new();
    for page in pages.filter(|p| !KNOWN.iter().any(|(k, _)| p == k)) {
        // A corpus page, or a stress page (fixtures/html/stress).
        let dir = if page.starts_with("stress/") { corpus.join("..") } else { corpus.clone() };
        let html = std::fs::read_to_string(dir.join(format!("{page}.html")))
            .unwrap_or_else(|e| panic!("pages.txt names {page}: {e}"));
        let first_party = ["help/", "store/", "editor/", "stress/"].iter().any(|e| page.starts_with(e));
        let profile =
            if first_party { simplehtml::Profile::FirstParty } else { simplehtml::Profile::Untrusted };
        let limits = simplehtml::Limits {
            link_schemes: &protocol::HTML_LINK_SCHEMES,
            image_schemes: &protocol::HTML_IMAGE_SCHEMES,
            ..simplehtml::Limits::of(profile)
        };
        let doc = simplehtml::normalize_profile_with(&html, profile, &limits);
        let pixmap = painter.render(&doc, WIDTH, HEIGHT, &NoImages, View::default()).unwrap();
        let actual = Picture::of(&pixmap);
        let file = page.replace('/', "--");
        let expected = Picture::read(&snapshots.join(format!("{file}.png"))).unwrap();
        let verdict = match differences(&expected, &actual, TOLERANCE, EDGE) {
            None => Some((
                format!(
                    "{}x{} here, {}x{} there",
                    actual.width, actual.height, expected.width, expected.height
                ),
                None,
            )),
            Some((n, diff)) => {
                let share = n as f64 / (actual.width * actual.height) as f64;
                report.push(format!("{page}: {:.3}%", share * 100.0));
                (share > MOST_OFF || std::env::var_os("PAINT_COMPARE_ALL").is_some())
                    .then(|| (format!("{:.2}% of pixels differ", share * 100.0), Some(diff)))
            }
        };
        if let Some((why, diff)) = verdict {
            std::fs::create_dir_all(&out).unwrap();
            actual.save(&out.join(format!("{file}-cpu.png")));
            expected.save(&out.join(format!("{file}-compositor.png")));
            if let Some(d) = diff {
                d.save(&out.join(format!("{file}-diff.png")));
            }
            wrong.push(format!("{page}: {why}"));
        }
    }
    eprintln!("{}", report.join("\n"));
    if std::env::var_os("PAINT_COMPARE_ALL").is_none() {
        assert!(
            wrong.is_empty(),
            "{} pages differ (pictures in target/paint-compare/):\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}
