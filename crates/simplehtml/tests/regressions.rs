//! Every input fuzzing (`fuzz/`) has broken layout with, kept as a test, so
//! nothing it found comes back: each file in `tests/regressions/` must pass
//! [`check_widths`], the checks the fuzz targets run, at the usual widths and
//! at the ones it was found at.
//!
//! - `NAME.html`: a page, normalized first. A first-line comment
//!   `<!-- …; widths: 1 916 -->` adds widths.
//! - `NAME.tree.json`: a tree as a misbehaving normalizer worker could send
//!   one, with `widths` and its pictures' `image_sizes` (by node). A tree
//!   [`simplehtml::Doc::validate`] now refuses passes too: the compositor
//!   drops it, which was the fix.
//!
//! `fuzz/regress.sh TARGET ARTIFACT NAME` writes one from a fuzz crash.

use serde::Deserialize;
use simplehtml::layout::check_widths;
use simplehtml::{Doc, Limits, NodeId, normalize};

/// Widths every regression is checked at, besides its own.
const WIDTHS: [f32; 6] = [1.0, 120.0, 360.0, 600.0, 900.0, 2400.0];

#[derive(Deserialize)]
struct Tree {
    widths: Vec<f32>,
    image_sizes: Vec<Option<(f32, f32)>>,
    doc: Doc,
}

/// The widths named in an HTML regression's first-line comment.
fn widths_in(html: &str) -> Vec<f32> {
    let first = html.lines().next().unwrap_or("");
    let Some(rest) = first.strip_prefix("<!--").and_then(|r| r.split("widths:").nth(1)) else {
        return Vec::new();
    };
    rest.trim_end_matches("-->").split_whitespace().filter_map(|w| w.parse().ok()).collect()
}

#[test]
fn nothing_fuzzing_found_comes_back() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/regressions");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    let mut checked = 0;
    let mut failures = Vec::new();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        let outcome = if name.ends_with(".html") {
            let doc = normalize(&text);
            check_widths(&doc, &[&WIDTHS[..], &widths_in(&text)].concat(), &|_| None)
        } else if name.ends_with(".tree.json") {
            let tree: Tree = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
            if tree.doc.validate(&Limits::default()).is_err() {
                Ok(())
            } else {
                let image_size = |id: NodeId| tree.image_sizes.get(id as usize).copied().flatten();
                check_widths(&tree.doc, &[&WIDTHS[..], &tree.widths].concat(), &image_size)
            }
        } else if name == "README.md" {
            continue;
        } else {
            panic!("{name}: a regression is NAME.html or NAME.tree.json");
        };
        checked += 1;
        if let Err(e) = outcome {
            failures.push(format!("{name}: {e}"));
        }
    }
    assert!(checked > 0, "no regressions in {}", dir.display());
    assert!(
        failures.is_empty(),
        "{} of {checked} regressions broke:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn widths_come_from_the_first_line() {
    assert_eq!(widths_in("<!-- fuzz target email; widths: 1 916.5 -->\n<p>"), [1.0, 916.5]);
    assert!(widths_in("<p>widths: 3</p>").is_empty());
}
