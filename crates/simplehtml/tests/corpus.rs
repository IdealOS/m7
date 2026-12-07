//! The corpus: each `tests/corpus/NAME.html` normalized and dumped at every
//! width band, compared with `NAME.dump`, and laid out at 360, 600 and 900
//! pixels (with fixed-width stand-in fonts), compared with `NAME.layout`. A
//! change shows up as a diff to review. `UPDATE_DUMPS=1 cargo test -p
//! simplehtml` writes the dumps.

use std::fs;
use std::path::Path;

use simplehtml::layout::{FixedMeasure, layout};
use simplehtml::{Limits, normalize};

#[test]
fn corpus_dumps_are_current() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let update = std::env::var_os("UPDATE_DUMPS").is_some();
    let mut stale = Vec::new();
    let mut names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    names.sort();
    for html in names.iter().filter(|p| p.extension().is_some_and(|e| e == "html")) {
        let doc = normalize(&fs::read_to_string(html).unwrap());
        doc.validate(&Limits::default()).unwrap_or_else(|e| panic!("{}: {e}", html.display()));
        let mut dump = format!("title: {:?}\nlang: {:?}\nbands: {:?}\n", doc.title, doc.lang, doc.bands);
        for (b, start) in doc.bands.iter().enumerate() {
            dump.push_str(&format!("\n== from {start}px\n"));
            dump.push_str(&doc.dump(b));
        }
        let mut laid = String::new();
        for width in [360.0, 600.0, 900.0] {
            laid.push_str(&format!("== {width}px\n"));
            laid.push_str(&layout(&doc, width, &mut FixedMeasure, &|_| None).dump());
        }
        for (ext, text) in [("dump", dump), ("layout", laid)] {
            let path = html.with_extension(ext);
            if update {
                fs::write(&path, &text).unwrap();
            } else if fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
                stale.push(path.display().to_string());
            }
        }
    }
    assert!(stale.is_empty(), "dumps differ (UPDATE_DUMPS=1 to rewrite): {stale:?}");
}
