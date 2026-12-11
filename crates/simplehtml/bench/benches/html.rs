//! Instruction counts (Valgrind's Callgrind, through gungraun) for each page of
//! simplehtml's corpus (tests/corpus) and the HTML email perf corpus
//! (tests/perf): normalizing it, its first layout, resizing it, and resizing
//! it live (laid out only down to a screenful below the view). Plus a
//! feed's batch of items normalized as feedd's worker does. Scrolling, the
//! compositor's work, is benches/scroll.rs.
//!
//! Layout's counts repeat exactly and normalizing's to well under 0.1%, where
//! timings on a CI runner vary by 10 to 20%, so CI compares each with main's and fails above +3% (the
//! `bench` job in .github/workflows/ci.yml). Text is measured as fixed-width
//! (`FixedMeasure`), so the counts are simplehtml's own work, not the fonts'.
//!
//! Linux only (Valgrind and gungraun-runner): `make bench-html`.
use gungraun::prelude::*;
use gungraun::{Callgrind, EventKind};
use simplehtml::Doc;
use simplehtml::layout::{FixedMeasure, Intrinsics, Layout, fitting_width, layout_in_view, layout_until};
use std::hint::black_box;
use std::path::Path;

/// Mail's reading pane.
const WIDTH: f32 = 600.0;
/// Where a resize ends: a narrow window.
const NARROW: f32 = 360.0;
const FRAMES: usize = 60;
/// How far down a live resize lays a page out: a reading pane 800 px tall,
/// and a screenful more (as the compositor's `html_until`).
const LIVE_UNTIL: f32 = 1600.0;
/// Items in a feed batch.
const BATCH: usize = 50;

/// A corpus file, by its path relative to simplehtml.
fn read(path: &str) -> String {
    let full = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path);
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A page's tree: a tree kept as maild keeps one, or its HTML as build.rs
/// normalized it. Not normalized here: in the benchmark's process that would
/// make layout's counts vary from run to run (see build.rs).
fn doc(path: &str) -> Doc {
    let src = if path.ends_with(".html") {
        let tree = Path::new(env!("OUT_DIR")).join("trees").join(format!("{path}.json"));
        std::fs::read_to_string(&tree).unwrap_or_else(|e| panic!("{}: {e}", tree.display()))
    } else {
        read(path)
    };
    serde_json::from_str(&src).expect("a simplehtml tree")
}

/// Lays `doc` out in a view `view` wide as the compositor does: at its
/// fitting width, intrinsic widths kept in `kept`.
fn show(doc: &Doc, view: f32, kept: &mut Intrinsics) -> Layout {
    let at = fitting_width(doc, view, &mut FixedMeasure, &|_| None, kept);
    layout_in_view(doc, at, view, &mut FixedMeasure, &|_| None, kept)
}

/// A page laid out once, as when it was opened, with what that kept.
fn opened(path: &str) -> (Doc, Intrinsics) {
    let doc = doc(path);
    let mut kept = Intrinsics::default();
    show(&doc, WIDTH, &mut kept);
    (doc, kept)
}

/// One benchmark of each kind per page, named after it: build.rs lists the
/// pages (`html`, normalized; `docs`, those and the perf corpus's trees).
macro_rules! benches {
    (html: [$($h:ident = $hp:literal,)*], docs: [$($d:ident = $dp:literal,)*],) => {
        // maild's html worker: a page's HTML to a tree.
        #[library_benchmark]
        $(#[bench::$h(read($hp))])*
        fn normalize(html: String) -> Doc {
            black_box(simplehtml::normalize(black_box(&html)))
        }

        // The page opened: laid out the first time, nothing kept yet.
        #[library_benchmark]
        $(#[bench::$d(doc($dp))])*
        fn first_layout(doc: Doc) -> Layout {
            black_box(show(black_box(&doc), WIDTH, &mut Intrinsics::default()))
        }

        // The page already open, as its window is resized from 600 px wide
        // to 360 over 60 frames, intrinsic widths kept from frame to frame.
        #[library_benchmark]
        $(#[bench::$d(opened($dp))])*
        fn resize((doc, mut kept): (Doc, Intrinsics)) -> f32 {
            let mut height = 0.0;
            for frame in 0..FRAMES {
                let view = WIDTH - (WIDTH - NARROW) * frame as f32 / (FRAMES - 1) as f32;
                height += show(&doc, view, &mut kept).height;
            }
            black_box(height)
        }

        // The same while the window is being resized: laid out only down to
        // a screenful below the view, as the compositor does then.
        #[library_benchmark]
        $(#[bench::$d(opened($dp))])*
        fn live_resize((doc, mut kept): (Doc, Intrinsics)) -> f32 {
            let mut height = 0.0;
            for frame in 0..FRAMES {
                let view = WIDTH - (WIDTH - NARROW) * frame as f32 / (FRAMES - 1) as f32;
                let at = fitting_width(&doc, view, &mut FixedMeasure, &|_| None, &mut kept);
                let until = LIVE_UNTIL * at / view;
                height += layout_until(&doc, at, view, until, &mut FixedMeasure, &|_| None, &mut kept).height;
            }
            black_box(height)
        }

        // The feed pages, for the batch.
        fn feed_pages() -> Vec<&'static str> {
            [$($hp),*].into_iter().filter(|p| p.starts_with("tests/corpus/feeds/")).collect()
        }
    };
}

include!(concat!(env!("OUT_DIR"), "/pages.rs"));

// A feed fetched: feedd's worker normalizes each item's HTML against the
// feed's address and keeps its tree as JSON. 50 items, the corpus's feed pages
// over again.
#[library_benchmark]
#[bench::fifty(feed_items())]
fn feed_batch(items: Vec<String>) -> usize {
    let limits = simplehtml::Limits::default();
    let mut bytes = 0;
    for html in &items {
        let doc = simplehtml::normalize_at(html, Some("https://example.com/feed.xml"), &limits);
        bytes += serde_json::to_string(&doc).expect("a tree as JSON").len();
    }
    black_box(bytes)
}

fn feed_items() -> Vec<String> {
    feed_pages().into_iter().cycle().take(BATCH).map(read).collect()
}

library_benchmark_group!(name = pages, benchmarks = [normalize, first_layout, resize, live_resize, feed_batch]);

// Instructions only: the cache simulation would double Valgrind's time, and
// CI gates on instructions alone.
main!(
    config = LibraryBenchmarkConfig::default()
        .tool(Callgrind::with_args(["--cache-sim=no"]).format([EventKind::Ir]));
    library_benchmark_groups = pages
);
