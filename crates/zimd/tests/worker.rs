//! zim-worker itself (unsandboxed: the sandbox needs root): HTML in, a valid
//! tree out, and a very long article cut short rather than lost.

use std::path::Path;

fn worker() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_zim-worker"))
}

#[test]
fn the_worker_makes_a_tree() {
    let tree =
        zimd::worker::run(worker(), b"<h1>Moon</h1><p><a href='Earth'>Earth</a>'s satellite</p>", false)
            .unwrap();
    assert_eq!(tree["links"], serde_json::json!(["Earth"]));
}

#[test]
fn a_very_long_article_is_cut_short() {
    let html = "<p>Moon and <a href='Star'>stars</a> and planets and comets.</p>".repeat(150_000);
    let tree = zimd::worker::run(worker(), html.as_bytes(), false).unwrap();
    assert_eq!(tree["truncated"], true);
    assert!(serde_json::to_vec(&tree).unwrap().len() < zimd::worker::MAX_OUTPUT_BYTES);
}
