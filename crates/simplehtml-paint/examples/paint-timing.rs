//! How long the CPU painter takes per page of simplehtml's test corpus:
//! layout (with text measured) and painting, each the fastest of a few runs,
//! for a view 600 CSS pixels wide drawn to its first 800 pixels at 1x.
//!
//!     cargo run --release -p simplehtml-paint --example paint-timing [-- FILTER]
//!
//! FILTER keeps the pages whose path has it in. Prints one line per page,
//! slowest paint first, then the totals.

use std::path::Path;
use std::time::{Duration, Instant};

use simplehtml_paint::tiny_skia::Pixmap;
use simplehtml_paint::{NoImages, Painter, View};

const RUNS: usize = 5;

fn pages(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            pages(&p, out);
        } else if p.extension().is_some_and(|x| x == "html") {
            out.push(p);
        }
    }
}

fn main() {
    let filter = std::env::args().nth(1).unwrap_or_default();
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../simplehtml/tests/corpus");
    let mut files = Vec::new();
    pages(&corpus, &mut files);
    files.retain(|p| p.to_string_lossy().contains(&filter));
    files.sort();
    let mut painter = Painter::new();
    let mut rows = Vec::new();
    for file in &files {
        let html = std::fs::read_to_string(file).unwrap();
        let doc = simplehtml::normalize(&html);
        let (mut layout, mut paint) = (Duration::MAX, Duration::MAX);
        for _ in 0..RUNS {
            let t = Instant::now();
            let (laid, zoom) = painter.fit(&doc, 600.0, &NoImages);
            layout = layout.min(t.elapsed());
            let mut pixmap = Pixmap::new(600, 800).unwrap();
            let t = Instant::now();
            let view = View { scale: zoom, ..View::default() };
            painter.paint(&laid, &NoImages, view, &mut pixmap.as_mut());
            paint = paint.min(t.elapsed());
        }
        let name = file.strip_prefix(&corpus).unwrap_or(file).display().to_string();
        rows.push((name, layout, paint));
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.2));
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!("{:>9} {:>9}  page", "layout ms", "paint ms");
    for (name, layout, paint) in &rows {
        println!("{:>9.2} {:>9.2}  {name}", ms(*layout), ms(*paint));
    }
    let total = |f: fn(&(String, Duration, Duration)) -> Duration| rows.iter().map(f).sum::<Duration>();
    let n = rows.len().max(1) as f64;
    println!(
        "{} pages: layout {:.2} ms, paint {:.2} ms on average",
        rows.len(),
        ms(total(|r| r.1)) / n,
        ms(total(|r| r.2)) / n
    );
}
