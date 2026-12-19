//! Golden pictures: small pages that use every kind of paint, drawn with
//! the built-in fonts and compared with `tests/golden/NAME.png` (each
//! channel within [`TOLERANCE`], hard edges, where another CPU may round a
//! pixel the other way, masked). Run with `UPDATE_GOLDEN=1` to write them
//! again after a change that's meant; on a failure the pictures go to
//! `target/paint-golden/`.

mod common;

use std::path::{Path, PathBuf};

use common::{Picture, differences};
use simplehtml::{ImageSrc, Kind, NodeId};
use simplehtml_paint::tiny_skia::{Pixmap, PixmapRef};
use simplehtml_paint::{Images, Painter, View};

const TOLERANCE: u8 = 2;
const EDGE: u8 = 24;

fn here() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// A page's pictures: `checker.png` is a 40 x 20 checkerboard, and no other
/// picture exists.
struct Checker<'a> {
    doc: &'a simplehtml::Doc,
    picture: Pixmap,
}

impl<'a> Checker<'a> {
    fn new(doc: &'a simplehtml::Doc) -> Checker<'a> {
        let mut picture = Pixmap::new(40, 20).unwrap();
        for (i, p) in picture.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (i % 40, i / 40);
            let c = if (x / 10 + y / 10) % 2 == 0 { [230, 120, 30] } else { [40, 90, 200] };
            *p = tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], 255).premultiply();
        }
        Checker { doc, picture }
    }
}

impl Images for Checker<'_> {
    fn picture(&self, node: NodeId) -> Option<PixmapRef<'_>> {
        match &self.doc.nodes.get(node as usize)?.kind {
            Kind::Image(image) => match &image.src {
                ImageSrc::Relative(name) if name == "checker.png" => Some(self.picture.as_ref()),
                _ => None,
            },
            _ => None,
        }
    }
}

fn check(name: &str, width: f32, scale: f32) -> Option<String> {
    let html = std::fs::read_to_string(here().join(format!("{name}.html"))).unwrap();
    let doc = simplehtml::normalize_first_party(&html);
    let images = Checker::new(&doc);
    let view = View { scale, ..View::default() };
    let pixmap = Painter::new().render(&doc, width, 2000.0, &images, view).unwrap();
    let actual = Picture::of(&pixmap);
    let file = if scale == 1.0 { name.to_string() } else { format!("{name}@{scale}x") };
    let path = here().join(format!("{file}.png"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        actual.save(&path);
        return None;
    }
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/paint-golden");
    let expected = Picture::read(&path);
    let why = match expected.as_ref().map(|e| differences(e, &actual, TOLERANCE, EDGE)) {
        None => "no golden picture".to_string(),
        Some(None) => "another size".to_string(),
        Some(Some((0, _))) => return None,
        Some(Some((n, diff))) => {
            std::fs::create_dir_all(&out).unwrap();
            diff.save(&out.join(format!("{file}-diff.png")));
            format!("{n} pixels differ")
        }
    };
    std::fs::create_dir_all(&out).unwrap();
    actual.save(&out.join(format!("{file}-actual.png")));
    Some(format!("{file}: {why}"))
}

#[test]
fn pages_draw_as_their_golden_pictures() {
    let wrong: Vec<String> =
        [("boxes", 320.0, 1.0), ("text", 360.0, 1.0), ("pictures", 320.0, 1.0), ("pictures", 320.0, 2.0)]
            .into_iter()
            .filter_map(|(name, width, scale)| check(name, width, scale))
            .collect();
    assert!(wrong.is_empty(), "pictures in target/paint-golden/:\n{}", wrong.join("\n"));
}
