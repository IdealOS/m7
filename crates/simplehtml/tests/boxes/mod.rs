//! Layout compared with Chrome's, for `ahem` and `wpt`: a page laid out with
//! [`AhemMeasure`] at the width Chrome had, and compared with what Chrome
//! measured with every font made Ahem (`NAME.json`, written by
//! tools/css-conformance.ts or tools/wpt-import.ts, so no browser is needed).
//! Each element with an `id` must have the same border box, and each text node
//! the same line boxes, to within [`TOLERANCE`].
//!
//! `expectations.txt` beside the pages says whether each matches (`NAME:
//! pass`) or how it doesn't yet (`NAME: fail: reason`). [`check`] reports a
//! passing page that stops matching, and a failing one that starts to, so the
//! pass count only goes up: a feature's PR flips its pages to `pass`.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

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

/// How the page `dir/NAME.html` lays out differently from Chrome's
/// `NAME.json`, if it does.
pub fn compare(dir: &Path, name: &str) -> Result<(), Vec<String>> {
    compared(dir, name).0
}

/// How much of a page's layout matches Chrome's, a finer measure than
/// whether all of it does: of each box and line box Chrome has, whether ours
/// has the same size, and whether it's in the same place. A difference near
/// the top of a page (a margin, say) moves everything under it, but leaves
/// their sizes, and so how their text breaks into lines, to be compared.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Score {
    pub sizes: usize,
    pub places: usize,
    /// How many boxes and line boxes Chrome has.
    pub of: usize,
}

impl std::ops::AddAssign for Score {
    fn add_assign(&mut self, o: Score) {
        self.sizes += o.sizes;
        self.places += o.places;
        self.of += o.of;
    }
}

impl Score {
    fn add(&mut self, ours: Option<[f32; 4]>, chrome: [f32; 4]) {
        self.of += 1;
        if let Some(r) = ours {
            self.sizes += near([0.0, 0.0, r[2], r[3]], [0.0, 0.0, chrome[2], chrome[3]]) as usize;
            self.places += near([r[0], r[1], 0.0, 0.0], [chrome[0], chrome[1], 0.0, 0.0]) as usize;
        }
    }
}

/// [`compare`], and the page's [`Score`].
pub fn compared(dir: &Path, name: &str) -> (Result<(), Vec<String>>, Score) {
    let html = fs::read_to_string(dir.join(format!("{name}.html"))).unwrap();
    let json = fs::read_to_string(dir.join(format!("{name}.json")))
        .unwrap_or_else(|_| panic!("{}/{name}.json is missing", dir.display()));
    let reference: Reference = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{name}.json: {e}"));
    let doc = normalize(&html);
    let l = layout(&doc, reference.width, &mut AhemMeasure, &|_| None);
    let mut errors = Vec::new();
    let mut score = Score::default();
    for (id, chrome) in &reference.boxes {
        let Some(node) = doc.nodes.iter().position(|n| n.anchor.as_deref() == Some(id.as_str())) else {
            errors.push(format!("#{id} isn't in the tree"));
            score.add(None, *chrome);
            continue;
        };
        score.add(l.boxes.get(&(node as u32)).map(|r| [r.x, r.y, r.w, r.h]), *chrome);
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
    for (i, chrome) in reference.texts.iter().enumerate() {
        let lines = ours.get(i).map(|(_, lines)| lines.as_slice()).unwrap_or_default();
        for (j, c) in chrome.rects.iter().enumerate() {
            // Ours, or with the space at its end left out as Chrome leaves it
            // where a line breaks, whichever is nearer.
            let r = lines.get(j).filter(|_| lines.len() == chrome.rects.len()).map(|(r, trimmed)| {
                if near(*r, *c) || (r[2] - c[2]).abs() <= (trimmed - c[2]).abs() {
                    *r
                } else {
                    [r[0], r[1], *trimmed, r[3]]
                }
            });
            score.add(r, *c);
        }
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
    (if errors.is_empty() { Ok(()) } else { Err(errors) }, score)
}

/// `dir/expectations.txt`: each page's name, and None if it should match
/// Chrome or the reason it doesn't yet.
pub fn expectations(dir: &Path) -> BTreeMap<String, Option<String>> {
    let path = dir.join("expectations.txt");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let mut expected = BTreeMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let (name, outcome) = line.split_once(": ").unwrap_or_else(|| panic!("{}: {line:?}", path.display()));
        let outcome = match outcome.strip_prefix("fail: ") {
            Some(reason) => Some(reason.to_string()),
            None if outcome == "pass" => None,
            None => panic!("{}: {line:?} is neither pass nor fail: REASON", path.display()),
        };
        expected.insert(name.to_string(), outcome);
    }
    expected
}

/// The names of the pages in `dir` (`NAME.html`), sorted.
pub fn pages(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// How the pages in a directory did against its expectations.
#[derive(Default)]
pub struct Checked {
    pub passing: usize,
    pub failing: usize,
    /// What's not as `expectations.txt` says: a passing page that stopped
    /// matching, a failing one that started to, a page missing from it.
    pub wrong: Vec<String>,
    /// Each page's own result: None if it matches, or its first difference.
    pub results: BTreeMap<String, Option<String>>,
    /// All the pages' scores, added up.
    pub score: Score,
}

/// Each page in `dir` compared with Chrome's layout and with what
/// `expectations.txt` says of it. `verbose` prints each expected failure.
pub fn check(dir: &Path, verbose: bool) -> Checked {
    let expected = expectations(dir);
    let names = pages(dir);
    let mut out = Checked::default();
    for name in &names {
        // A page that panics is a failure like any other, so that one doesn't
        // stop the rest being checked.
        let (result, score) = std::panic::catch_unwind(|| compared(dir, name)).unwrap_or_else(|e| {
            let message = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()));
            (Err(vec![format!("panicked: {}", message.unwrap_or_default())]), Score::default())
        });
        out.score += score;
        out.results.insert(name.clone(), result.as_ref().err().map(|e| e[0].clone()));
        match (expected.get(name), &result) {
            (None, _) => out.wrong.push(format!("{name}: not in expectations.txt")),
            (Some(None), Err(errors)) => {
                out.wrong.push(format!("{name}: passed, now differs from Chrome:\n  {}", errors.join("\n  ")))
            }
            (Some(Some(_)), Ok(())) => out.wrong.push(format!("{name}: now matches Chrome; mark it pass")),
            (Some(None), Ok(())) => out.passing += 1,
            (Some(Some(_)), Err(errors)) => {
                out.failing += 1;
                if verbose {
                    println!("{name} (expected to fail):\n  {}", errors.join("\n  "));
                }
            }
        }
    }
    for name in expected.keys().filter(|n| !names.contains(n)) {
        out.wrong.push(format!("{name}: in expectations.txt, but there's no {name}.html"));
    }
    out
}
