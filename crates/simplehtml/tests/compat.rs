//! Tree format compatibility: maild stores normalized trees, so a tree written
//! by an older build must still load in this one.
//!
//! `tests/compat/v1/` holds trees written by version 1 of the format and never
//! rewritten: the corpus pages as they were normalized then, and
//! `every-field.json` (from `every-field.html`), which sets every style field,
//! node kind and image source. Each must still parse, pass [`Doc::validate`] and
//! lay out, and go back to exactly the same JSON, so a renamed or removed field
//! fails here instead of being dropped without a word (serde ignores fields it
//! doesn't know).
//!
//! So a new field needs `#[serde(default)]` and a `skip_serializing_if` that
//! leaves out its initial value, as `Style`'s fields have. A change that can't
//! read old trees bumps [`VERSION`], adds a `tests/compat/vN/` beside this one,
//! and changes the check below to expect the old trees to be refused, so that
//! stored ones are normalized again from their HTML.

use std::fs;
use std::path::Path;

use serde_json::Value;
use simplehtml::layout::{FixedMeasure, layout};
use simplehtml::{Doc, Limits, VERSION};

fn trees(version: u32) -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/compat/v{version}"));
    let mut out: Vec<_> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), fs::read_to_string(&p).unwrap()))
        .collect();
    out.sort();
    out
}

#[test]
fn version_1_trees_still_load() {
    let trees = trees(1);
    assert!(trees.len() >= 8, "the version 1 trees are missing");
    for (name, json) in trees {
        let doc: Doc = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(doc.version, 1, "{name}");
        if VERSION != 1 {
            // A newer format: stored version 1 trees are refused, and
            // normalized again from their HTML.
            assert!(
                doc.validate(&Limits::default()).is_err(),
                "{name}: a version 1 tree passes as {VERSION}"
            );
            continue;
        }
        doc.validate(&Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        for width in [360.0, 600.0] {
            let l = layout(&doc, width, &mut FixedMeasure, &|_| None);
            assert!(!l.truncated && l.cut_offs == 0, "{name} at {width}px");
        }
        // Back to the same JSON: nothing was lost or renamed on the way in.
        let before: Value = serde_json::from_str(&json).unwrap();
        // (Through text, as stored: f32s print as the shortest f32, which
        // `to_value`'s f64s don't.)
        let after: Value = serde_json::from_str(&serde_json::to_string(&doc).unwrap()).unwrap();
        assert!(
            before == after,
            "{name}: a version 1 tree doesn't come back the same; a field was renamed or removed, \
             or a new one is written when it has its initial value"
        );
    }
}
