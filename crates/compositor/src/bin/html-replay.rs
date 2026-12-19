//! Real mail through the HTML renderer: every `.eml` (its HTML part) and
//! `.html` file under the directories given, normalized as maild's
//! `html-worker` does and laid out as Mail shows it (the compositor's fonts,
//! at its fitting width in a 600 px pane, then resized to 360 px with what
//! layout keeps between frames), timed, with layout's fuel and depth limits
//! on. Lists every message that panics, runs out of fuel, reaches the depth
//! limit, or takes longer than `--slow MS` (200) in one step, then the slowest
//! few. Run it over a mailbox export kept out of the repo:
//!
//!     cargo run --release -p compositor --bin html-replay -- ~/mail-export
//!     tools/pi-html-replay 192.168.86.51 /data/me/mail-export     (on the Pi)
//!
//! It prints file names and numbers only, never a message's text, so its
//! report can be shared. A message it lists goes into the corpus only through
//! simplehtml's `tools/anonymize-email`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use compositor::html;

#[path = "common/eml.rs"]
mod eml;

/// Mail's reading pane, and the width a resize ends at.
const WIDTH: f32 = 600.0;
const NARROW: f32 = 360.0;
/// Frames of the resize from `WIDTH` to `NARROW`.
const FRAMES: usize = 24;

/// How one message went.
struct Replay {
    path: PathBuf,
    bytes: usize,
    normalize: Duration,
    layout: Duration,
    /// The slowest frame of the resize.
    resize: Duration,
    /// What went wrong, if anything.
    problems: Vec<String>,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("html-replay: {}: {e}", dir.display());
            return;
        }
    };
    for e in entries.flatten() {
        let path = e.path();
        // Hidden files: macOS's `._` copies of each file in a tar, and the like.
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect(&path, out);
        } else if path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("eml") || x.eq_ignore_ascii_case("html"))
        {
            out.push(path);
        }
    }
}

/// Runs `f`, catching a panic as its message.
fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|p| html::panic_message(&p))
}

fn replay(path: &Path, html: &str, fonts: &mut glyphon::FontSystem, slow: Duration) -> Replay {
    let mut r = Replay {
        path: path.to_path_buf(),
        bytes: html.len(),
        normalize: Duration::ZERO,
        layout: Duration::ZERO,
        resize: Duration::ZERO,
        problems: Vec::new(),
    };
    let t = Instant::now();
    let doc = match caught(|| simplehtml::normalize(html)) {
        Ok(d) => d,
        Err(why) => {
            r.problems.push(format!("normalize panicked: {why}"));
            return r;
        }
    };
    r.normalize = t.elapsed();
    if let Err(e) = doc.validate(&simplehtml::Limits::default()) {
        r.problems.push(format!("tree fails validation: {e}"));
        return r;
    }
    let doc = Arc::new(doc);
    let mut cache = html::Cache::default();
    let mut kept = simplehtml::layout::Intrinsics::default();
    let t = Instant::now();
    let laid = match caught(|| html::lay_out(&doc, WIDTH, &|_| None, fonts, &mut cache, &mut kept)) {
        Ok(l) => l,
        Err(why) => {
            r.problems.push(format!("layout panicked: {why}"));
            return r;
        }
    };
    r.layout = t.elapsed();
    if laid.truncated {
        r.problems.push("ran out of layout fuel".into());
    }
    if laid.cut_offs > 0 {
        r.problems.push(format!("reached the depth limit {} times", laid.cut_offs));
    }
    for frame in 1..FRAMES {
        let view = WIDTH - (WIDTH - NARROW) * frame as f32 / (FRAMES - 1) as f32;
        let t = Instant::now();
        if let Err(why) = caught(|| html::lay_out(&doc, view, &|_| None, fonts, &mut cache, &mut kept)) {
            r.problems.push(format!("resized to {view} px, layout panicked: {why}"));
            break;
        }
        r.resize = r.resize.max(t.elapsed());
    }
    for (step, d) in [("normalize", r.normalize), ("first layout", r.layout), ("a resize frame", r.resize)] {
        if d > slow {
            r.problems.push(format!("{step} took {:.0} ms", ms(d)));
        }
    }
    r
}

fn main() {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut slow = Duration::from_millis(200);
    let mut top = 10;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--slow" => {
                let n: u64 = args.next().and_then(|n| n.parse().ok()).expect("--slow MS");
                slow = Duration::from_millis(n);
            }
            "--top" => top = args.next().and_then(|n| n.parse().ok()).expect("--top N"),
            _ if a.starts_with("--") => {
                eprintln!("usage: html-replay [--slow MS] [--top N] DIR... (not {a})");
                std::process::exit(2);
            }
            _ => dirs.push(a.into()),
        }
    }
    if dirs.is_empty() {
        eprintln!("usage: html-replay [--slow MS] [--top N] DIR...");
        std::process::exit(2);
    }
    let mut files = Vec::new();
    for d in &dirs {
        collect(d, &mut files);
    }
    files.sort();
    // Panics are caught and listed; their default report would print each
    // one's backtrace in the middle of the table.
    std::panic::set_hook(Box::new(|_| {}));
    let mut fonts = compositor::fonts::ui_only();
    let mut done = Vec::new();
    let mut no_html = 0;
    for path in &files {
        let raw = match std::fs::read(path) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("html-replay: {}: {e}", path.display());
                continue;
            }
        };
        let is_eml = path.extension().is_some_and(|x| x.eq_ignore_ascii_case("eml"));
        let html =
            if is_eml { eml::html_part(&raw) } else { Some(String::from_utf8_lossy(&raw).into_owned()) };
        let Some(html) = html else {
            no_html += 1;
            continue;
        };
        done.push(replay(path, &html, &mut fonts, slow));
    }
    let shown =
        |p: &Path| dirs.iter().find_map(|d| p.strip_prefix(d).ok()).unwrap_or(p).display().to_string();
    println!(
        "# html-replay: {} messages with HTML ({} without), laid out at {WIDTH} px and resized to {NARROW} px\n",
        done.len(),
        no_html
    );
    let bad: Vec<&Replay> = done.iter().filter(|r| !r.problems.is_empty()).collect();
    if bad.is_empty() {
        println!(
            "Nothing panicked, ran out of fuel, reached the depth limit or took over {} ms.",
            slow.as_millis()
        );
    } else {
        println!("## {} with problems\n", bad.len());
        println!("| message | KB | problems |\n|---|---:|---|");
        for r in &bad {
            println!("| {} | {:.0} | {} |", shown(&r.path), r.bytes as f64 / 1024.0, r.problems.join("; "));
        }
    }
    let mut by_time: Vec<&Replay> = done.iter().collect();
    by_time.sort_by_key(|r| std::cmp::Reverse(r.layout + r.resize));
    println!("\n## Slowest {}\n", top.min(by_time.len()));
    println!(
        "| message | KB | normalize ms | first layout ms | slowest resize frame ms |\n|---|---:|---:|---:|---:|"
    );
    for r in by_time.iter().take(top) {
        println!(
            "| {} | {:.0} | {:.2} | {:.2} | {:.2} |",
            shown(&r.path),
            r.bytes as f64 / 1024.0,
            ms(r.normalize),
            ms(r.layout),
            ms(r.resize)
        );
    }
    if !bad.is_empty() {
        std::process::exit(1);
    }
}
