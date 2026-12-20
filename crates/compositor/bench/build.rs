//! Normalizes each page benches/scroll.rs shows into a tree, as JSON in
//! `OUT_DIR/trees`, for the benchmark to load. Normalized in the benchmark's
//! own process, a tree is the same but sits differently in memory each run
//! (its hash maps are seeded at random, so it allocates in another order),
//! which moves the instruction counts by up to 2%; loaded from JSON, they
//! repeat exactly.
use std::path::Path;

/// The pages, relative to `fixtures/html`.
const PAGES: &[&str] = &[
    "perf/stories-400.html",
    "perf/digest.html",
    "corpus/mail/newsletter.html",
    "corpus/help/terminal-osctl.html",
    // The stress pages: each of the newer drawing features in bulk.
    "stress/corners.html",
    "stress/pictures.html",
    "stress/shadows.html",
    "stress/gradients.html",
    "stress/borders.html",
    "stress/mixed.html",
];

fn main() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/html");
    let trees = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("trees");
    for page in PAGES {
        let path = fixtures.join(page);
        println!("cargo::rerun-if-changed={}", path.display());
        let html = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{page}: {e}"));
        // As their embedders normalize them: help pages (and the stress
        // pages, which use what only those get) are first-party, with the
        // schemes IdealOS gives first-party pages.
        let profile = if page.starts_with("corpus/help/") || page.starts_with("stress/") {
            simplehtml::Profile::FirstParty
        } else {
            simplehtml::Profile::Untrusted
        };
        let limits = simplehtml::Limits {
            link_schemes: &["app:", "settings:", "doc:"],
            image_schemes: &["blob:"],
            ..simplehtml::Limits::of(profile)
        };
        let tree = serde_json::to_string(&simplehtml::normalize_profile_with(&html, profile, &limits))
            .expect("a tree as JSON");
        let out = trees.join(page);
        std::fs::create_dir_all(out.parent().unwrap()).expect("makes OUT_DIR/trees");
        std::fs::write(trees.join(format!("{page}.json")), tree).expect("writes a tree");
    }
}
