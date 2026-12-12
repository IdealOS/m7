//! The corpus: each `tests/corpus/EMBEDDER/NAME.html` (EMBEDDER is mail,
//! feeds, help, store or editor) normalized and dumped at every
//! width band, compared with `NAME.dump`, and laid out at 360, 600 and 900
//! pixels (with fixed-width stand-in fonts), compared with `NAME.layout`, and
//! its accessibility tree at 600 pixels, compared with `NAME.a11y`. A
//! change shows up as a diff to review. `UPDATE_DUMPS=1 cargo test -p
//! simplehtml` writes the dumps.

use std::fs;
use std::path::{Path, PathBuf};

use simplehtml::layout::{FixedMeasure, layout};
use simplehtml::{Limits, Profile, normalize_profile};

mod common;

const EMBEDDERS: [&str; 5] = ["mail", "feeds", "help", "store", "editor"];

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus")
}

/// Each embedder's pages, in name order.
fn pages() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for embedder in EMBEDDERS {
        let mut names: Vec<_> = fs::read_dir(corpus().join(embedder))
            .unwrap_or_else(|e| panic!("tests/corpus/{embedder}: {e}"))
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "html"))
            .collect();
        names.sort();
        out.extend(names);
    }
    out
}

/// Every page says where it came from and under what license, in its
/// directory's `SOURCES.tsv` (`tools/html-corpus-import.ts` adds the row), and
/// nothing else is in the corpus's top directory.
#[test]
fn every_page_has_a_source_and_license() {
    let loose: Vec<_> = fs::read_dir(corpus())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| !p.is_dir() && p.file_name().is_some_and(|n| n != "README.md"))
        .collect();
    assert!(loose.is_empty(), "pages go in an embedder's directory: {loose:?}");
    let mut count = 0;
    for embedder in EMBEDDERS {
        let dir = corpus().join(embedder);
        let sources = fs::read_to_string(dir.join("SOURCES.tsv")).unwrap_or_default();
        let mut lines = sources.lines();
        assert_eq!(lines.next(), Some("file\tsource\tlicense"), "{embedder}/SOURCES.tsv");
        let mut listed = std::collections::BTreeSet::new();
        for line in lines {
            let cols: Vec<_> = line.split('\t').collect();
            assert!(
                cols.len() == 3 && cols.iter().all(|c| !c.trim().is_empty()),
                "{embedder}/SOURCES.tsv: {line:?}"
            );
            assert!(
                dir.join(cols[0]).exists(),
                "{embedder}/SOURCES.tsv lists {}, which isn't there",
                cols[0]
            );
            listed.insert(cols[0].to_string());
        }
        for page in fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()) {
            if page.extension().is_some_and(|e| e == "html") {
                let name = page.file_name().unwrap().to_string_lossy().into_owned();
                assert!(listed.contains(&name), "{embedder}/{name} isn't in SOURCES.tsv");
                count += 1;
            }
        }
    }
    assert!(count >= 100, "{count} pages");
}

#[test]
fn corpus_dumps_are_current() {
    let update = std::env::var_os("UPDATE_DUMPS").is_some();
    let mut stale = Vec::new();
    let names = pages();
    for html in &names {
        let doc = normalize_profile(&fs::read_to_string(html).unwrap(), common::profile_of(html));
        doc.validate(&Limits::of(doc.profile)).unwrap_or_else(|e| panic!("{}: {e}", html.display()));
        let mut dump = format!("title: {:?}\nlang: {:?}\nbands: {:?}\n", doc.title, doc.lang, doc.bands);
        // Only first-party pages say so, so mail and feeds dumps are as before.
        if doc.profile != Profile::Untrusted {
            dump.push_str(&format!("profile: {:?}\n", doc.profile));
        }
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
    let dir = corpus();
    for name in ["mail/newsletter", "mail/reply", "help/sample"] {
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
