//! A subset of web-platform-tests' CSS 2.1 tests, laid out and compared with
//! Chrome's layout as `ahem` compares its pages (see `boxes`). The tests are in
//! `tests/wpt/<area>/`, imported by `node tools/wpt-import.ts`: block flow,
//! inline layout, margin collapsing, margins and padding, lists and tables,
//! each only where it uses what simplehtml supports.
//!
//! Each area's `expectations.txt` says which pages match Chrome. As in `ahem`,
//! the test fails when a passing page stops matching or a failing one starts
//! to, so each area's pass count can only go up.
//!
//! Most pages differ from Chrome somewhere, so `scores.txt` also keeps a finer
//! count per area (see `boxes::Score`): how many of Chrome's boxes and line
//! boxes ours match in size, and how many in place. Those can only go up too:
//! the test fails when either falls, and when either rises without being
//! recorded. A change to how lines break shows here, though no page that
//! differed before matches now.
//!
//! The test prints the rates per area, and adds them to the GitHub Actions
//! job summary when run there. `UPDATE_WPT=1` records what's new: in each
//! `expectations.txt`, pages that aren't in it yet (as they are now) and
//! failing pages that now match (as `pass`); in `scores.txt`, counts that
//! rose, and the counts of an area whose pages changed. It never records a
//! passing page as failing, or a count that fell.

mod boxes;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wpt")
}

fn areas() -> Vec<(String, PathBuf)> {
    let root = root();
    let mut areas: Vec<(String, PathBuf)> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), p))
        .collect();
    areas.sort();
    areas
}

/// A failure's reason for `expectations.txt`: its first difference, on one
/// short line.
fn reason(difference: &str) -> String {
    let line = difference.replace(['\n', '\r'], " ");
    match line.char_indices().nth(100) {
        Some((i, _)) => format!("{}...", &line[..i]),
        None => line,
    }
}

/// Records new pages and newly matching ones in `dir/expectations.txt`.
fn update(dir: &Path, results: &BTreeMap<String, Option<String>>) {
    let mut expected = boxes::expectations(dir);
    for (name, result) in results {
        match (expected.get(name), result) {
            (None, r) => {
                expected.insert(name.clone(), r.as_deref().map(reason));
            }
            (Some(Some(_)), None) => {
                expected.insert(name.clone(), None);
            }
            _ => {}
        }
    }
    expected.retain(|name, _| results.contains_key(name));
    let mut text = String::from(
        "# Whether each page's layout matches Chrome's (tests/wpt.rs): `NAME: pass`,\n\
         # or `NAME: fail: REASON` (its first difference, when it was recorded).\n",
    );
    for (name, outcome) in &expected {
        match outcome {
            None => writeln!(text, "{name}: pass").unwrap(),
            Some(r) => writeln!(text, "{name}: fail: {r}").unwrap(),
        }
    }
    fs::write(dir.join("expectations.txt"), text).unwrap();
}

/// `scores.txt`: each area's pages and [`boxes::Score`], as `AREA: PAGES
/// pages, SIZES sizes and PLACES places of OF`.
fn scores() -> BTreeMap<String, (usize, boxes::Score)> {
    let text = fs::read_to_string(root().join("scores.txt")).unwrap_or_default();
    let mut scores = BTreeMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let parsed = line.split_once(": ").and_then(|(area, rest)| {
            let n: Vec<usize> = rest.split(' ').filter_map(|w| w.parse().ok()).collect();
            match n[..] {
                [pages, sizes, places, of] => Some((area, pages, sizes, places, of)),
                _ => None,
            }
        });
        let Some((area, pages, sizes, places, of)) = parsed else { panic!("scores.txt: {line:?}") };
        scores.insert(area.to_string(), (pages, boxes::Score { sizes, places, of }));
    }
    scores
}

fn write_scores(scores: &BTreeMap<String, (usize, boxes::Score)>) {
    let mut text = String::from(
        "# Per area: its pages, and how many of Chrome's boxes and line boxes ours\n\
         # match in size and in place (tests/wpt.rs). These can only go up.\n",
    );
    for (area, (pages, s)) in scores {
        writeln!(text, "{area}: {pages} pages, {} sizes and {} places of {}", s.sizes, s.places, s.of)
            .unwrap();
    }
    fs::write(root().join("scores.txt"), text).unwrap();
}

fn percent(n: usize, of: usize) -> f64 {
    100.0 * n as f64 / of.max(1) as f64
}

#[test]
fn css21_subset_matches_chrome_as_expected() {
    let updating = std::env::var_os("UPDATE_WPT").is_some();
    let mut table = String::from(
        "| area | pages matching | boxes and lines the right size | in the right place |\n|---|---:|---:|---:|\n",
    );
    let mut wrong = Vec::new();
    let (mut all_passing, mut all) = (0, 0);
    let mut all_score = boxes::Score::default();
    let recorded = scores();
    let mut new_scores = recorded.clone();
    new_scores.retain(|area, _| areas().iter().any(|(a, _)| a == area));
    for (area, dir) in areas() {
        let mut checked = boxes::check(&dir, false);
        if updating {
            update(&dir, &checked.results);
            checked = boxes::check(&dir, false);
        }
        let total = checked.results.len();
        let s = checked.score;
        writeln!(
            table,
            "| {area} | {} of {total} ({:.1}%) | {} of {} ({:.1}%) | {} ({:.1}%) |",
            checked.passing,
            percent(checked.passing, total),
            s.sizes,
            s.of,
            percent(s.sizes, s.of),
            s.places,
            percent(s.places, s.of)
        )
        .unwrap();
        all_passing += checked.passing;
        all += total;
        all_score += s;
        wrong.extend(checked.wrong.into_iter().map(|w| format!("{area}/{w}")));
        match recorded.get(&area) {
            Some(&(pages, r)) if pages == total && r.of == s.of => {
                if s.sizes < r.sizes || s.places < r.places {
                    wrong.push(format!(
                        "{area}: fewer boxes match Chrome's than before: {} sizes and {} places, were {} and {}",
                        s.sizes, s.places, r.sizes, r.places
                    ));
                } else if s != r {
                    if updating {
                        new_scores.insert(area.clone(), (total, s));
                    } else {
                        wrong.push(format!(
                            "{area}: more boxes match Chrome's ({} sizes and {} places, were {} and {}): \
                             UPDATE_WPT=1 to record it",
                            s.sizes, s.places, r.sizes, r.places
                        ));
                    }
                }
            }
            _ if updating => {
                new_scores.insert(area.clone(), (total, s));
            }
            _ => wrong.push(format!("{area}: its pages changed, so scores.txt is out of date: UPDATE_WPT=1")),
        }
    }
    if updating && new_scores != recorded {
        write_scores(&new_scores);
    }
    writeln!(
        table,
        "| **all** | **{all_passing} of {all} ({:.1}%)** | **{} of {} ({:.1}%)** | **{} ({:.1}%)** |",
        percent(all_passing, all),
        all_score.sizes,
        all_score.of,
        percent(all_score.sizes, all_score.of),
        all_score.places,
        percent(all_score.places, all_score.of)
    )
    .unwrap();
    println!("WPT CSS 2.1 subset, pages whose layout matches Chrome's:\n{table}");
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let mut file = fs::OpenOptions::new().append(true).create(true).open(summary).unwrap();
        let heading =
            "### simplehtml: WPT CSS 2.1 subset\n\nPages whose layout matches Chrome's, per area:\n\n";
        std::io::Write::write_all(&mut file, format!("{heading}{table}\n").as_bytes()).unwrap();
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
