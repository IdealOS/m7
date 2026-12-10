//! The corpus: each `tests/corpus/NAME.html` normalized and dumped at every
//! width band, compared with `NAME.dump`, and laid out at 360, 600 and 900
//! pixels (with fixed-width stand-in fonts), compared with `NAME.layout`, and
//! its accessibility tree at 600 pixels, compared with `NAME.a11y`. A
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
            let l = layout(&doc, width, &mut FixedMeasure, &|_| None);
            assert_eq!(l.cut_offs, 0, "{} at {width}px reached the depth limit", html.display());
            let budget = simplehtml::layout::fuel_budget(&doc);
            println!("{} at {width}px: fuel {} of {budget}", html.display(), l.fuel_used);
            assert!(
                !l.truncated && l.fuel_used * 10 < budget,
                "{} at {width}px used {} of its {budget} fuel",
                html.display(),
                l.fuel_used
            );
            laid.push_str(&l.dump());
        }
        let a11y = simplehtml::a11y::dump(&simplehtml::a11y::tree(
            &doc,
            &layout(&doc, 600.0, &mut FixedMeasure, &|_| None),
        ));
        for (ext, text) in [("dump", dump), ("layout", laid), ("a11y", a11y)] {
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

#[test]
fn trees_go_to_json_and_back_and_stay_small() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    for name in ["newsletter", "reply", "help"] {
        let html = std::fs::read_to_string(dir.join(format!("{name}.html"))).unwrap();
        let doc = simplehtml::normalize(&html);
        let json = serde_json::to_string(&doc).unwrap();
        let back: simplehtml::Doc = serde_json::from_str(&json).unwrap();
        assert_eq!(back, doc, "{name}");
        // Styles keep only what differs from the initial style.
        assert!(
            json.len() < 8 * html.len(),
            "{name}: {} bytes of JSON for {} of HTML",
            json.len(),
            html.len()
        );
    }
}
