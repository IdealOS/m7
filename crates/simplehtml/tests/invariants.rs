//! Invariants and the cache oracle, over every corpus page (`common::pages`).
//!
//! - Every layout passes [`Layout::check`]: finite coordinates, non-negative
//!   sizes, nothing far outside the page.
//! - Layout is deterministic: the same tree and width give the same layout.
//! - Every tree goes to JSON and back unchanged.
//! - The cache oracle: laying a page out through a random run of widths with
//!   its caches kept ([`Intrinsics`] today, and every cache added later) gives
//!   exactly what a fresh layout gives at each width. A cache that keeps
//!   something it shouldn't shows up here as a difference. Between some of
//!   the widths it's also laid out only down to a line ([`layout_until`], as
//!   for a window being resized): that layout's text in the screenful above
//!   the line is the whole layout's, and what it keeps changes nothing.

mod common;

use simplehtml::layout::{
    FixedMeasure, Intrinsics, Layout, LayoutStats, Paint, fitting_width, layout, layout_in_view, layout_until,
};
use simplehtml::{Doc, Limits};

/// Widths every page is checked at: narrow phones to wide windows, and the
/// extremes.
const WIDTHS: [f32; 6] = [1.0, 120.0, 360.0, 600.0, 900.0, 2400.0];

/// A small, seeded random number generator (xorshift), so a failure repeats.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as u32
    }
}

/// Where a layout only down to a line stops ([`layout_until`]): a screenful
/// and another below it.
const UNTIL: f32 = 1600.0;

/// A layout's runs of text whose baseline is above `y`, in order: text, x,
/// baseline.
fn texts_above(l: &Layout, y: f32) -> Vec<(String, f32, f32)> {
    l.paints
        .iter()
        .filter_map(|p| match p {
            Paint::Text { x, y: b, text, .. } if *b < y => Some((text.clone(), *x, *b)),
            _ => None,
        })
        .collect()
}

/// `l` without what's expected to differ between a fresh layout and one with
/// kept caches: the work counted, and the fuel that work used.
fn result(mut l: Layout) -> Layout {
    l.stats = LayoutStats::default();
    l.fuel_used = 0;
    l
}

fn laid(doc: &Doc, width: f32) -> Layout {
    layout(doc, width, &mut FixedMeasure, &|_| None)
}

#[test]
fn every_layout_holds_its_invariants() {
    for page in common::pages() {
        let doc = &page.doc;
        doc.validate(&Limits::of(doc.profile)).unwrap_or_else(|e| panic!("{}: {e}", page.name));
        for width in WIDTHS {
            let l = laid(doc, width);
            l.check(doc).unwrap_or_else(|e| panic!("{} at {width}px: {e}", page.name));
            assert!(!l.truncated && l.cut_offs == 0, "{} at {width}px: truncated or cut off", page.name);
            // Deterministic, to the last bit (dumps round to whole pixels).
            assert!(laid(doc, width) == l, "{} at {width}px: laid out twice, different", page.name);
        }
    }
}

#[test]
fn every_tree_goes_to_json_and_back() {
    for page in common::pages() {
        let json = serde_json::to_string(&page.doc).unwrap();
        let back: Doc = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{}: {e}", page.name));
        assert!(back == page.doc, "{}: changed on the way to JSON and back", page.name);
        assert_eq!(serde_json::to_string(&back).unwrap(), json, "{}", page.name);
    }
}

/// The oracle, as a window being resized uses layout: each width's fitting
/// width found and the page laid out at it, with one [`Intrinsics`] kept
/// throughout, against the same with nothing kept.
#[test]
fn kept_caches_give_what_a_fresh_layout_gives() {
    let mut rng = Rng(0x5eed_1e55_ca7e_0001);
    // Partial layouts that left something out: enough that the check above
    // is of something.
    let mut cut = 0;
    for page in common::pages() {
        let doc = &page.doc;
        let mut kept = Intrinsics::default();
        // Small steps, as dragging a window's edge makes, and jumps across
        // media query bands, as a window snapped to half the screen does.
        let mut width = 600.0;
        for step in 0..12 {
            width = if step % 4 == 3 {
                200.0 + rng.below(800) as f32
            } else {
                (width + rng.below(21) as f32 - 10.0).clamp(1.0, 2400.0)
            };
            let measure = &mut FixedMeasure;
            let at = fitting_width(doc, width, measure, &|_| None, &mut kept);
            let fresh_at = fitting_width(doc, width, measure, &|_| None, &mut Intrinsics::default());
            assert_eq!(at, fresh_at, "{} at {width}px (step {step}): fitting width", page.name);
            let fresh = layout_in_view(doc, at, width, measure, &|_| None, &mut Intrinsics::default());
            if step % 2 == 1 {
                let partial = layout_until(doc, at, width, UNTIL, measure, &|_| None, &mut kept);
                partial.check(doc).unwrap_or_else(|e| panic!("{} at {width}px, partial: {e}", page.name));
                let (want, got) = (texts_above(&fresh, UNTIL / 2.0), texts_above(&partial, UNTIL / 2.0));
                assert!(
                    want == got,
                    "{} at {width}px (step {step}): laid out down to {UNTIL}px, the text above {}px differs\n\
                     --- partial\n{got:#?}\n--- whole\n{want:#?}",
                    page.name,
                    UNTIL / 2.0
                );
                cut += partial.partial as usize;
                let lowest = got.iter().map(|t| t.2).fold(0.0, f32::max);
                assert!(
                    partial.height >= lowest,
                    "{} at {width}px: partial height {}",
                    page.name,
                    partial.height
                );
            }
            let kept_layout = layout_in_view(doc, at, width, measure, &|_| None, &mut kept);
            assert!(!kept_layout.partial && !fresh.partial);
            assert!(
                result(kept_layout.clone()) == result(fresh.clone()),
                "{} at {width}px (step {step}): kept caches changed the layout\n--- kept\n{}\n--- fresh\n{}",
                page.name,
                kept_layout.dump(),
                fresh.dump()
            );
        }
    }
    println!("{cut} partial layouts left something out");
    assert!(cut > 100, "only {cut} partial layouts left anything out");
}

#[test]
fn the_check_finds_what_it_looks_for() {
    use simplehtml::Rgba;
    use simplehtml::layout::{Paint, Rect};
    let doc = simplehtml::normalize("<p>Hi</p>");
    let good = laid(&doc, 300.0);
    good.check(&doc).unwrap();
    let with = |p: Paint| {
        let mut l = good.clone();
        l.paints.push(p);
        l.check(&doc)
    };
    let fill = |rect| Paint::Fill { rect, color: Rgba([0, 0, 0, 255]), radius: 0.0 };
    assert!(with(fill(Rect { x: f32::NAN, y: 0.0, w: 1.0, h: 1.0 })).is_err());
    assert!(with(fill(Rect { x: 0.0, y: 0.0, w: -1.0, h: 1.0 })).is_err());
    assert!(with(fill(Rect { x: 0.0, y: 1e9, w: 1.0, h: 1.0 })).is_err());
    assert!(with(Paint::EndClip).is_err());
    assert!(with(Paint::Clip { rect: Rect::default() }).is_err());
    let mut tall = good.clone();
    tall.height = f32::INFINITY;
    assert!(tall.check(&doc).is_err());
}

/// Found by fuzzing (`fuzz/`, the `email` target): a box can be as tall as
/// its padding, borders and margins above and below, each up to `MAX_LENGTH`,
/// so a page of two nodes can be taller than twice `MAX_LENGTH` and still be
/// right.
#[test]
fn the_longest_lengths_normalizing_keeps_still_pass_the_check() {
    let doc = simplehtml::normalize(
        "<body style='padding: 99999px; margin: 99999px; border: 99999px solid; height: 99999px'></body>",
    );
    doc.validate(&Limits::default()).unwrap();
    for width in WIDTHS {
        laid(&doc, width).check(&doc).unwrap_or_else(|e| panic!("at {width}px: {e}"));
    }
}

/// Found by fuzzing (the `layout_doc` target): a tree from another process
/// could hold values normalizing never makes, and layout relies on it not
/// to (a negative padding made a negative height). Validation refuses them.
#[test]
fn validation_refuses_values_normalizing_never_makes() {
    use simplehtml::style::{Length, LineHeight};
    let doc = simplehtml::normalize("<p>Hi</p>");
    doc.validate(&Limits::default()).unwrap();
    let with = |change: &dyn Fn(&mut simplehtml::style::Style)| {
        let mut bad = doc.clone();
        change(&mut bad.styles[0]);
        bad.validate(&Limits::default())
    };
    assert!(with(&|s| s.padding[0] = Length::Px(-40.0)).is_err());
    assert!(with(&|s| s.padding[2] = Length::Percent(-1.0)).is_err());
    assert!(with(&|s| s.margin[1] = Length::Px(f32::NAN)).is_err());
    assert!(with(&|s| s.width = Length::Px(1e9)).is_err());
    assert!(with(&|s| s.height = Length::Px(-50.0)).is_err());
    assert!(with(&|s| s.max_width = Length::Percent(f32::INFINITY)).is_err());
    assert!(with(&|s| s.border[3].width = -1.0).is_err());
    assert!(with(&|s| s.line_height = LineHeight::Factor(1e6)).is_err());
    assert!(with(&|s| s.opacity = 2.0).is_err());
    assert!(with(&|s| s.text_indent = Length::Px(f32::NEG_INFINITY)).is_err());
    // What normalizing does make passes: negative margins, say.
    assert!(with(&|s| s.margin[0] = Length::Px(-40.0)).is_ok());
}

/// Found by fuzzing (the `email` target): table spacing (as margins and
/// paddings do) pushes a cell out past a narrow page by more than
/// `MAX_LENGTH`, and that's still right.
#[test]
fn content_pushed_far_past_a_narrow_page_still_passes_the_check() {
    let doc = simplehtml::normalize("<table cellspacing=99999 width=0><tr><th></th><td>x</td></tr></table>");
    for width in WIDTHS {
        laid(&doc, width).check(&doc).unwrap_or_else(|e| panic!("at {width}px: {e}"));
    }
}
