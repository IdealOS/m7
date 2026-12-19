//! Names a benchmark after each corpus page (benches/html.rs), so a page
//! keeps its name, and its baseline, as pages are added. gungraun names
//! benchmarks it makes from a list by their place in it instead.
//!
//! And normalizes each page's HTML into a tree, as JSON in `OUT_DIR/trees`,
//! for the layout benchmarks to load. Normalized in the benchmark's own
//! process, a tree is the same but sits differently in memory each run (its
//! hash maps are seeded at random, so it allocates in another order), which
//! moves layout's instruction counts by up to 2%; loaded from JSON, they
//! repeat exactly.
use std::fmt::Write;
use std::path::Path;

/// The corpus directories, relative to simplehtml, and the prefix of their
/// pages' benchmark names.
const DIRS: &[(&str, &str)] = &[
    ("tests/corpus/mail", "mail"),
    ("tests/corpus/feeds", "feeds"),
    ("tests/corpus/store", "store"),
    ("tests/corpus/help", "help"),
    ("tests/corpus/editor", "editor"),
    ("tests/perf", "perf"),
];

fn main() {
    let simplehtml = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let trees = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("trees");
    let (mut html, mut docs) = (Vec::new(), Vec::new());
    for (dir, prefix) in DIRS {
        let path = simplehtml.join(dir);
        println!("cargo::rerun-if-changed={}", path.display());
        let mut names: Vec<String> = std::fs::read_dir(&path)
            .unwrap_or_else(|e| panic!("{dir}: {e}"))
            .map(|e| e.expect("a corpus file").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            let Some((stem, ext)) = name.rsplit_once('.') else { continue };
            let id: String = format!("{prefix}_{stem}")
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
                .collect();
            let entry = (id, format!("{dir}/{name}"));
            match ext {
                "html" => {
                    let page = std::fs::read_to_string(path.join(&name)).expect("a corpus page");
                    // As their embedders normalize them: help pages, store listings
                    // and Markdown previews are first-party.
                    let profile = match *prefix {
                        "help" | "store" | "editor" => simplehtml::Profile::FirstParty,
                        _ => simplehtml::Profile::Untrusted,
                    };
                    // With the schemes IdealOS gives first-party pages.
                    let limits = simplehtml::Limits {
                        link_schemes: &["app:", "settings:", "doc:"],
                        image_schemes: &["blob:"],
                        ..simplehtml::Limits::of(profile)
                    };
                    let tree = serde_json::to_string(&simplehtml::normalize_profile_with(&page, profile, &limits))
                        .expect("a tree as JSON");
                    let out = trees.join(dir);
                    std::fs::create_dir_all(&out).expect("makes OUT_DIR/trees");
                    std::fs::write(out.join(format!("{name}.json")), tree).expect("writes a tree");
                    html.push(entry.clone());
                    docs.push(entry);
                }
                "json" => docs.push(entry),
                _ => {}
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    for (id, path) in &docs {
        assert!(seen.insert(id), "two pages are named {id} as benchmarks (the second is {path})");
    }
    let list = |pages: &[(String, String)]| {
        pages.iter().fold(String::new(), |mut s, (id, path)| {
            writeln!(s, "        {id} = {path:?},").unwrap();
            s
        })
    };
    let out =
        format!("benches! {{\n    html: [\n{}    ],\n    docs: [\n{}    ],\n}}\n", list(&html), list(&docs));
    let file = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("pages.rs");
    std::fs::write(file, out).expect("writes pages.rs");
}
