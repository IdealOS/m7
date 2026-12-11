//! The dropped-feature census: what normalizing a set of HTML pages leaves
//! out (CSS properties the renderer doesn't read, values it can't use, and
//! elements whose content isn't shown), ranked by how many pages each one
//! affects. The renderer's feature backlog should follow what real mail loses,
//! not the CSS spec, and this is how to see it.
//!
//! `make html-census` runs it over simplehtml's corpus and the HTML email perf
//! corpus. `ARGS="--dir DIR"` (repeatable) reads every .html in DIR instead,
//! such as one's own mail, which stays out of the repo. `--top N` prints only
//! the first N (default: all).
//!
//! The perf corpus's ads are trees, already normalized, so they have nothing
//! left to count: only HTML pages are read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use simplehtml::{Dropped, Limits, normalize_census};

fn main() {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut top = usize::MAX;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--dir" => dirs.push(args.next().expect("--dir DIR").into()),
            "--top" => top = args.next().and_then(|n| n.parse().ok()).expect("--top N"),
            other => {
                eprintln!("usage: html-census [--dir DIR]... [--top N] (not {other})");
                std::process::exit(2);
            }
        }
    }
    if dirs.is_empty() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        dirs = vec![here.join("tests/corpus"), here.join("tests/perf")];
    }
    let mut pages: Vec<PathBuf> = Vec::new();
    // Every .html in each directory, its subdirectories included.
    let mut todo = dirs.clone();
    while let Some(dir) = todo.pop() {
        let found = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        for path in found.filter_map(|e| e.ok().map(|e| e.path())) {
            if path.is_dir() {
                todo.push(path);
            } else if path.extension().is_some_and(|x| x == "html") {
                pages.push(path);
            }
        }
    }
    pages.sort();
    // Each dropped thing: (pages it's in, times in all).
    let mut ranked: BTreeMap<Dropped, (usize, u64)> = BTreeMap::new();
    for page in &pages {
        let html = std::fs::read_to_string(page).unwrap_or_else(|e| panic!("{}: {e}", page.display()));
        let (_, census) = normalize_census(&html, &Limits::default());
        for (d, n) in census.dropped {
            let r = ranked.entry(d).or_default();
            r.0 += 1;
            r.1 += n as u64;
        }
    }
    let mut rows: Vec<(Dropped, (usize, u64))> = ranked.into_iter().collect();
    rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(b.1.1.cmp(&a.1.1)).then(a.0.cmp(&b.0)));
    println!("# Dropped-feature census\n");
    // Paths in the repo are shown from its top.
    let top_dir = Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent);
    let shown = |d: &PathBuf| match top_dir.and_then(|t| d.strip_prefix(t).ok()) {
        Some(rel) => rel.display().to_string(),
        None => d.display().to_string(),
    };
    println!("{} HTML pages from {}.\n", pages.len(), dirs.iter().map(shown).collect::<Vec<_>>().join(", "));
    println!("| rank | left out | pages | times |");
    println!("|---:|---|---:|---:|");
    for (i, (d, (docs, times))) in rows.iter().take(top).enumerate() {
        println!("| {} | {d} | {docs} | {times} |", i + 1);
    }
}
