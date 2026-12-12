//! Work-counter snapshots: for each corpus page (`common::pages`), what laying
//! it out does at 360, 600 and 900 pixels and in a resize frame (600, 595,
//! then 590 counted) with what layout keeps between frames ([`LayoutStats`], with fixed-width
//! stand-in fonts), and how many allocations normalizing and layout make,
//! written to `NAME.stats` beside the page and compared with it.
//!
//! The counts are the same on every run and machine, so any change in the
//! work done shows as a diff on the PR that made it: more words measured, an
//! extra table pass, more allocations. `UPDATE_DUMPS=1 cargo test -p
//! simplehtml` rewrites them; a PR that raises a counter says why.

mod common;

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;
use std::fmt::Write as _;

use simplehtml::layout::{FixedMeasure, Intrinsics, LayoutStats, fitting_width, layout, layout_in_view};

/// Counts this thread's allocations, so tests running at once on other
/// threads don't add to each other's.
struct Counting;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: AllocLayout) -> *mut u8 {
        count();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: AllocLayout, new_size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: AllocLayout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn count() {
    // `try_with`: the thread's counter may be gone as it exits.
    let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// What `f` returns, and the allocations it made. (Not the bytes: those
/// differ a little between macOS and Linux, where the counts don't.)
fn counted<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let before = ALLOCATIONS.with(Cell::get);
    let out = f();
    (out, ALLOCATIONS.with(Cell::get) - before)
}

fn write_stats(out: &mut String, s: &LayoutStats) {
    let LayoutStats {
        boxes,
        text_runs,
        words,
        intrinsic_hits,
        intrinsic_misses,
        aside_hits,
        aside_misses,
        cells_reused,
        table_passes,
        most_table_passes,
        lines,
        paints,
    } = s;
    for (name, v) in [
        ("boxes", boxes),
        ("text_runs", text_runs),
        ("words", words),
        ("intrinsic_hits", intrinsic_hits),
        ("intrinsic_misses", intrinsic_misses),
        ("aside_hits", aside_hits),
        ("aside_misses", aside_misses),
        ("cells_reused", cells_reused),
        ("table_passes", table_passes),
        ("most_table_passes", most_table_passes),
        ("lines", lines),
        ("paints", paints),
    ] {
        let _ = writeln!(out, "{name} {v}");
    }
}

#[test]
fn work_counters_are_current() {
    let update = std::env::var_os("UPDATE_DUMPS").is_some();
    let mut stale = Vec::new();
    let pages = common::pages();
    assert!(!pages.is_empty());
    // What's set up once a run (statics, interned names) isn't counted
    // against whichever page comes first.
    for page in &pages {
        drop(layout(&page.doc, 600.0, &mut FixedMeasure, &|_| None));
    }
    for page in pages {
        let mut text = String::new();
        if let Some(html) = &page.html {
            let (_, n) = counted(|| simplehtml::normalize_profile(html, page.doc.profile));
            let _ = writeln!(text, "normalize: {n} allocations");
        }
        for width in [360.0, 600.0, 900.0] {
            let (l, n) = counted(|| layout(&page.doc, width, &mut FixedMeasure, &|_| None));
            let _ = writeln!(text, "\n== {width}px\nfuel {}\nallocations {n}", l.fuel_used);
            write_stats(&mut text, &l.stats);
        }
        // A resize frame, as the compositor lays a page out while its window
        // is dragged narrower: shown at 600 px and 595, then at 590 px with
        // what layout kept. Its work is what each frame of a resize costs.
        let mut kept = Intrinsics::default();
        let show = |view: f32, kept: &mut Intrinsics| {
            let at = fitting_width(&page.doc, view, &mut FixedMeasure, &|_| None, kept);
            layout_in_view(&page.doc, at, view, &mut FixedMeasure, &|_| None, kept)
        };
        drop(show(600.0, &mut kept));
        drop(show(595.0, &mut kept));
        let (l, n) = counted(|| show(590.0, &mut kept));
        let _ = writeln!(text, "\n== resized 600, 595, 590px\nfuel {}\nallocations {n}", l.fuel_used);
        write_stats(&mut text, &l.stats);
        let path = common::tests_dir().join(format!("{}.stats", page.name));
        if update {
            std::fs::write(&path, &text).unwrap();
        } else {
            let old = std::fs::read_to_string(&path).unwrap_or_default();
            if old != text {
                // The first line that differs, to see what changed.
                let line = old.lines().zip(text.lines()).position(|(a, b)| a != b).unwrap_or(0);
                stale.push(format!(
                    "{}: line {}: {:?} is now {:?}",
                    page.name,
                    line + 1,
                    old.lines().nth(line).unwrap_or(""),
                    text.lines().nth(line).unwrap_or("")
                ));
            }
        }
    }
    assert!(
        stale.is_empty(),
        "work counters differ (UPDATE_DUMPS=1 to rewrite, and say why in the PR): {stale:?}"
    );
}
