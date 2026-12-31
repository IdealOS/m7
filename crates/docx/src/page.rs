//! A section's paper and margins, as one of Writer's where it is one.

use crate::writing::{Page, Size};
use crate::xml::Element;

/// Writer's papers (`paper.ts`), upright, in px.
const PAPERS: [(&str, f32, f32); 13] = [
    ("letter", 816.0, 1056.0),
    ("legal", 816.0, 1344.0),
    ("tabloid", 1056.0, 1632.0),
    ("a3", 1123.0, 1587.0),
    ("a4", 794.0, 1123.0),
    ("a5", 559.0, 794.0),
    ("a6", 397.0, 559.0),
    ("b5", 665.0, 945.0),
    ("card46", 384.0, 576.0),
    ("card57", 480.0, 672.0),
    ("env10", 396.0, 912.0),
    ("dl", 416.0, 831.0),
    ("c5", 612.0, 866.0),
];
/// Its margins: across and down.
const MARGINS: [(&str, f32, f32); 3] =
    [("narrow", 48.0, 48.0), ("normal", 96.0, 96.0), ("wide", 168.0, 96.0)];
/// How short and long a side of paper may be there.
const SIDES: std::ops::RangeInclusive<f32> = 48.0..=8000.0;
/// Twentieths of a point in a px.
pub const TWIPS: f32 = 15.0;

/// The most of the paper one margin may take there.
const MOST: f32 = 0.4;

/// `p`'s width and height as it's shown, in px.
pub fn paper_size(p: &Page) -> (f32, f32) {
    let known = PAPERS.iter().find(|k| k.0 == p.paper).unwrap_or(&PAPERS[0]);
    let (w, h) = p.size.filter(|_| p.paper == "custom").map_or((known.1, known.2), |s| (s.w, s.h));
    if p.landscape { (h, w) } else { (w, h) }
}

/// Its margins, in px: top, right, bottom, left.
pub fn margins(p: &Page) -> [f32; 4] {
    let (w, h) = paper_size(p);
    let known = MARGINS.iter().find(|k| k.0 == p.margins).unwrap_or(&MARGINS[1]);
    let all = p.sides.filter(|_| p.margins == "custom").unwrap_or([known.2, known.1, known.2, known.1]);
    let (x, y) = ((w * MOST).floor(), (h * MOST).floor());
    [all[0].min(y), all[1].min(x), all[2].min(y), all[3].min(x)]
}

/// The paper `sect` (a `sectPr`) says, with its pages numbered if `numbers`.
pub fn page(sect: Option<&Element>, numbers: bool, facing: bool) -> Page {
    let px = |e: Option<&Element>, name: &str| {
        e.and_then(|e| e.number(name)).map(|n| (n / TWIPS).clamp(-8000.0, 8000.0).round())
    };
    let (size, margins) = (sect.and_then(|s| s.child("pgSz")), sect.and_then(|s| s.child("pgMar")));
    let mut page = Page { numbers, facing, ..Page::default() };
    if let (Some(w), Some(h)) = (px(size, "w"), px(size, "h"))
        && SIDES.contains(&w)
        && SIDES.contains(&h)
    {
        page.landscape = w > h;
        let (w, h) = if page.landscape { (h, w) } else { (w, h) };
        let near = |a: f32, b: f32| (a - b).abs() <= 3.0;
        match PAPERS.iter().find(|p| near(p.1, w) && near(p.2, h)) {
            Some(p) => page.paper = p.0.into(),
            None => (page.paper, page.size) = ("custom".into(), Some(Size { w, h })),
        }
    }
    // One that's negative is as far down, whatever the header is.
    let side = |name| px(margins, name).map(f32::abs);
    if let (Some(top), Some(right), Some(bottom), Some(left)) =
        (side("top"), side("right"), side("bottom"), side("left"))
    {
        let left = left + side("gutter").unwrap_or(0.0);
        let is = |m: &&(&str, f32, f32)| [left, right] == [m.1; 2] && [top, bottom] == [m.2; 2];
        match MARGINS.iter().find(is) {
            Some(m) => page.margins = m.0.into(),
            None => (page.margins, page.sides) = ("custom".into(), Some([top, right, bottom, left])),
        }
    }
    page
}
