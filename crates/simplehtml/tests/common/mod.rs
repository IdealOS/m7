//! The whole corpus, for tests that check every page: the hand-made pages in
//! `tests/corpus/` (and its subdirectories), and the performance corpus in
//! `tests/perf/` (HTML, and trees as maild keeps them).

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use simplehtml::{Doc, Limits, Profile, normalize_profile_with};

pub struct Page {
    /// Its path from `tests/`, without the extension: `corpus/help`.
    pub name: String,
    /// Its HTML, or None for a tree checked in as JSON.
    pub html: Option<String>,
    pub doc: Doc,
}

/// The profile the embedder that shows a corpus page gives it: help pages
/// app store listings and the Editor's Markdown previews are first-party,
/// mail and feed items untrusted.
pub fn profile_of(path: &Path) -> Profile {
    let first_party =
        path.components().any(|c| matches!(c.as_os_str().to_str(), Some("help" | "store" | "editor")));
    if first_party { Profile::FirstParty } else { Profile::Untrusted }
}

/// The schemes the corpus's first-party pages' own links and pictures use,
/// as IdealOS gives them: an app, a Settings section, a document, a blob.
pub const LINK_SCHEMES: [&str; 3] = ["app:", "settings:", "doc:"];
pub const IMAGE_SCHEMES: [&str; 1] = ["blob:"];

/// A corpus page normalized as its embedder does: in `profile`, and a
/// first-party page with [`LINK_SCHEMES`] and [`IMAGE_SCHEMES`].
pub fn normalize_page(html: &str, profile: Profile) -> Doc {
    let limits = Limits { link_schemes: &LINK_SCHEMES, image_schemes: &IMAGE_SCHEMES, ..Limits::of(profile) };
    normalize_profile_with(html, profile, &limits)
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries {
        let path = e.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|e| e == "html" || e == "json") {
            out.push(path);
        }
    }
}

pub fn tests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

/// Every page, in name order.
pub fn pages() -> Vec<Page> {
    let root = tests_dir();
    let mut paths = Vec::new();
    for dir in ["corpus", "perf"] {
        files(&root.join(dir), &mut paths);
    }
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let name =
                path.strip_prefix(&root).unwrap().with_extension("").to_string_lossy().replace('\\', "/");
            let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if path.extension().is_some_and(|e| e == "json") {
                let doc = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
                Page { name, html: None, doc }
            } else {
                let doc = normalize_page(&text, profile_of(&path));
                Page { name, html: Some(text), doc }
            }
        })
        .collect()
}
