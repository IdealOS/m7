//! Layout compared with Chrome's: each page in `tests/ahem/` (`NAME.html`)
//! laid out with [`AhemMeasure`] at the width Chrome had, and compared with
//! what Chrome measured with every font made Ahem (`NAME.json`, written by
//! `node tools/css-conformance.ts --layout`, so this test needs no browser).
//!
//! Each element with an `id` must have the same border box, and each text node
//! the same line boxes, to within [`TOLERANCE`]. `expectations.txt` says
//! whether each page matches (`NAME: pass`) or how it doesn't yet
//! (`NAME: fail: reason`). The test fails when a passing page stops matching,
//! and when a failing one starts to, so that the pass count only goes up: a
//! feature's PR flips its pages to `pass`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use simplehtml::layout::{AhemMeasure, Layout, Measure, Paint, layout};
use simplehtml::{Doc, Kind, normalize};

/// How far, in px, a box may be from Chrome's.
const TOLERANCE: f32 = 1.0;

#[derive(Deserialize)]
struct Reference {
    width: f32,
    boxes: BTreeMap<String, [f32; 4]>,
    texts: Vec<Text>,
}

#[derive(Deserialize)]
struct Text {
    text: String,
    rects: Vec<[f32; 4]>,
}

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ahem")
}

fn near(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= TOLERANCE)
}

fn fmt(r: [f32; 4]) -> String {
    format!("{},{} {}x{}", r[0], r[1], r[2], r[3])
}

/// A text node's line boxes, each with its width without a space at its end.
type Lines = Vec<([f32; 4], f32)>;

/// Each text node's line boxes, in document order: its runs of text on one
/// baseline joined, from the left of the first to the right of the last. The
/// box is the font's: from 0.8em above the baseline to 0.2em below. A run's
/// width with and without a space at its end (Chrome's boxes leave out a
/// space where a line breaks), for the last run of a line.
fn text_lines(doc: &Doc, l: &Layout) -> Vec<(u32, Lines)> {
    let mut by_node: BTreeMap<u32, Lines> = BTreeMap::new();
    for p in &l.paints {
        let Paint::Text { x, y, text, font, letter_spacing, node, .. } = p else { continue };
        let chars = text.chars().count() as f32;
        let w = AhemMeasure.width(text, font) + letter_spacing * chars;
        let trimmed = AhemMeasure.width(text.trim_end(), font)
            + letter_spacing * text.trim_end().chars().count() as f32;
        let top = y - font.size * 0.8;
        let lines = by_node.entry(*node).or_default();
        match lines.iter_mut().find(|(r, _)| (r[1] - top).abs() < 0.5) {
            Some((r, last_trimmed)) => {
                let right = (x + w).max(r[0] + r[2]);
                *last_trimmed = right - (w - trimmed) - r[0].min(*x);
                r[0] = r[0].min(*x);
                r[2] = right - r[0];
                r[3] = r[3].max(font.size);
            }
            None => lines.push(([*x, top, w, font.size], trimmed)),
        }
    }
    // Text nodes in document order, as Chrome walks them.
    let order: Vec<u32> = doc
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| matches!(&n.kind, Kind::Text(t) if !t.trim().is_empty()))
        .map(|(i, _)| i as u32)
        .collect();
    order.into_iter().filter_map(|n| by_node.remove(&n).map(|lines| (n, lines))).collect()
}

/// How the page's layout differs from Chrome's, if it does.
fn compare(name: &str) -> Result<(), Vec<String>> {
    let html = fs::read_to_string(dir().join(format!("{name}.html"))).unwrap();
    let json = fs::read_to_string(dir().join(format!("{name}.json")))
        .unwrap_or_else(|_| panic!("{name}.json: run node tools/css-conformance.ts --layout {name}"));
    let reference: Reference = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{name}.json: {e}"));
    let doc = normalize(&html);
    let l = layout(&doc, reference.width, &mut AhemMeasure, &|_| None);
    let mut errors = Vec::new();
    for (id, chrome) in &reference.boxes {
        let Some(node) = doc.nodes.iter().position(|n| n.anchor.as_deref() == Some(id.as_str())) else {
            errors.push(format!("#{id} isn't in the tree"));
            continue;
        };
        match l.boxes.get(&(node as u32)) {
            Some(r) if near([r.x, r.y, r.w, r.h], *chrome) => {}
            Some(r) => {
                errors.push(format!("#{id} is {}, Chrome's {}", fmt([r.x, r.y, r.w, r.h]), fmt(*chrome)))
            }
            None => errors.push(format!("#{id} has no box, Chrome's is {}", fmt(*chrome))),
        }
    }
    let ours = text_lines(&doc, &l);
    if ours.len() != reference.texts.len() {
        errors.push(format!("{} text nodes drawn, Chrome {}", ours.len(), reference.texts.len()));
    }
    for ((_, lines), chrome) in ours.iter().zip(&reference.texts) {
        if lines.len() != chrome.rects.len() {
            errors.push(format!("{:?}: {} lines, Chrome {}", chrome.text, lines.len(), chrome.rects.len()));
            continue;
        }
        for ((r, trimmed), c) in lines.iter().zip(&chrome.rects) {
            if !near(*r, *c) && !near([r[0], r[1], *trimmed, r[3]], *c) {
                errors.push(format!("{:?}: a line at {}, Chrome's {}", chrome.text, fmt(*r), fmt(*c)));
            }
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

#[test]
fn layout_matches_chrome_as_expected() {
    let text = fs::read_to_string(dir().join("expectations.txt")).unwrap();
    let mut expected: BTreeMap<String, Option<String>> = BTreeMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let (name, outcome) = line.split_once(": ").unwrap_or_else(|| panic!("expectations.txt: {line:?}"));
        let outcome = match outcome.strip_prefix("fail: ") {
            Some(reason) => Some(reason.to_string()),
            None if outcome == "pass" => None,
            None => panic!("expectations.txt: {line:?} is neither pass nor fail: REASON"),
        };
        expected.insert(name.to_string(), outcome);
    }
    let mut names: Vec<String> = fs::read_dir(dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut wrong = Vec::new();
    let (mut passing, mut failing) = (0, 0);
    for name in &names {
        let result = compare(name);
        match (expected.get(name), &result) {
            (None, _) => wrong.push(format!("{name}: not in expectations.txt")),
            (Some(None), Err(errors)) => {
                wrong.push(format!("{name}: passed, now differs from Chrome:\n  {}", errors.join("\n  ")))
            }
            (Some(Some(_)), Ok(())) => wrong.push(format!("{name}: now matches Chrome; mark it pass")),
            (Some(None), Ok(())) => passing += 1,
            (Some(Some(_)), Err(errors)) => {
                failing += 1;
                println!("{name} (expected to fail):\n  {}", errors.join("\n  "));
            }
        }
    }
    for name in expected.keys().filter(|n| !names.contains(n)) {
        wrong.push(format!("{name}: in expectations.txt, but there's no {name}.html"));
    }
    println!("{passing} pages match Chrome, {failing} don't yet");
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
