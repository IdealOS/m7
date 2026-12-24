//! How much memory reading a large result takes: a bounded amount, not one that grows
//! with the result. Alone in its file, since it counts the whole process's allocations
//! (all but SQLite's own).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use db::{Error, Store, Watches};
use protocol::db::Query;
use serde_json::json;

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system's allocator as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(now, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The most `f` had allocated at once, beyond what there was before, in bytes.
fn peak<T>(f: impl FnOnce() -> T) -> (usize, T) {
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    let out = f();
    (PEAK.load(Relaxed) - before, out)
}

const MB: usize = 1 << 20;

/// Regression (Pi, 2026-12-22): 500 whole emails took 568 MB, more than the Pi had,
/// and stalled it for ten minutes.
#[test]
fn reading_many_big_documents_takes_a_bounded_amount_of_memory() {
    let mut s = Store::open_in_memory().unwrap();
    // As maild keeps a page: a tree of many small nodes. About 60 KB as text and over
    // a megabyte parsed.
    let node = json!({"tag": "td", "style": {"color": "#333333", "padding": [0, 8]},
        "children": [{"text": "Some words."}]});
    let page = json!({"subject": "Hi", "page": {"tag": "table", "children": vec![node; 600]}});
    for _ in 0..300 {
        s.create("Page", page.as_object().unwrap(), "t").unwrap();
    }
    let q = Query { limit: Some(1000), ..Query::all("Page") };
    let text = s.query_json(&q, usize::MAX).unwrap().len();
    assert!(text > 15 * MB, "{text} bytes of text");

    // What dbd answers `query` with: up to a bus message, or an error.
    let most = protocol::bus::MAX_FRAME_BYTES as usize;
    let (used, answer) = peak(|| s.query_json(&q, most));
    assert!(matches!(answer, Err(Error::TooBig { .. })));
    assert!(used < 3 * most, "{} MB for an answer that's refused", used / MB);

    // A live query sends it all, a part at a time, and goes on holding little of it.
    let mut live = Watches::new(&s).unwrap();
    let mut sent = 0;
    let before = NOW.load(Relaxed);
    let (used, ()) = peak(|| live.add(&s, 1, q, &mut |_, part| sent += part.unwrap().len()).unwrap());
    assert!(sent > text, "{sent} bytes sent");
    assert!(used < 8 * MB, "{} MB to send {} MB", used / MB, sent / MB);
    let held = NOW.load(Relaxed) - before;
    assert!(held < MB, "{held} bytes held for 300 documents");
}
