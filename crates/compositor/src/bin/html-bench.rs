//! What an HTML email or help page costs, step by step, on this machine: what
//! maild's `html-worker` does (normalize the HTML into a tree), what keeping
//! it costs (its JSON), what the compositor does when Mail shows it (parse and
//! check the tree, lay it out with the real fonts, cold and then with words
//! already measured, and resized: a few pixels narrower or wider, with its
//! intrinsic widths kept from the layout before; and live, the same but laid
//! out only down to a screenful below a view 800 px tall, as while a
//! window is being resized), its accessibility tree, and drawing a screenful
//! of it.
//! Run with `make html-bench`, or on the Pi with `tools/pi-html-bench`.
//!
//! The pages are simplehtml's corpus (fixtures/html/corpus: small real-world shapes of email and a
//! help page) and the HTML email perf corpus (fixtures/html/perf,
//! from a builder's nested marketing tables to stories-400, about 180 KB);
//! `--email NAME` (repeatable) times only those. `--dir DIR` (repeatable)
//! times every .html in DIR instead (with `--email`, as well): emails of one's
//! own, such as real advertising mail, which stay out of the repo.
//! Each step is timed `--runs` times (default 7) and the median printed, in
//! milliseconds. Starting the sandboxed worker process isn't included: on the
//! device that is a fork, exec and sandbox setup per email.
//!
//! A second table counts each page's layout work (simplehtml's `LayoutStats`)
//! with a fixed-width stand-in for fonts, so it's the same on any machine.
//! `--trace` adds a third: the time in each traced step (the `tracing` spans in
//! simplehtml and the html node) of one normalize and cold layout of each page.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;

use compositor::headless::Offscreen;
use compositor::html;
use compositor::layout::Layout;
use compositor::scene::{ROOT, Rgba, Scene};

#[path = "common/emails.rs"]
mod emails;
use protocol::{NodeKind, SceneOp};
use serde_json::{Value, json};

const CORPUS: &[(&str, &str)] = &[
    ("newsletter", include_str!("../../../../fixtures/html/corpus/mail/newsletter.html")),
    ("receipt", include_str!("../../../../fixtures/html/corpus/mail/receipt.html")),
    ("hybrid", include_str!("../../../../fixtures/html/corpus/mail/hybrid.html")),
    ("thread", include_str!("../../../../fixtures/html/corpus/mail/thread.html")),
    ("reply", include_str!("../../../../fixtures/html/corpus/mail/reply.html")),
    ("rtl", include_str!("../../../../fixtures/html/corpus/mail/rtl.html")),
    ("help", include_str!("../../../../fixtures/html/corpus/help/sample.html")),
];

/// The view a page is laid out and drawn in: Mail's reading pane.
const WIDTH: f32 = 600.0;
const NARROW: f32 = 360.0;
/// The view's height for the live column: a mail window's reading pane.
const LIVE_VIEW: f32 = 800.0;
const SCREEN_H: u32 = 800;

/// The median of `runs` timings of `f`.
fn median(runs: usize, mut f: impl FnMut()) -> Duration {
    let mut times: Vec<Duration> = (0..runs)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect();
    times.sort();
    times[times.len() / 2]
}

fn ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1000.0)
}

/// Peak resident memory so far, in MB (Linux only).
fn peak_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: f64 =
        status.lines().find(|l| l.starts_with("VmHWM:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

/// A scene showing `doc` in an html node `WIDTH` wide, as Mail's pane does.
fn scene_with(doc: &Value) -> Scene {
    let mut scene = Scene::new();
    let props = |v: Value| v.as_object().unwrap().clone();
    scene.apply_all([
        SceneOp::Create {
            id: 1,
            kind: NodeKind::Vstack,
            props: props(json!({"x": 0, "y": 0, "w": WIDTH, "h": SCREEN_H})),
        },
        SceneOp::Insert { parent: ROOT, child: 1, index: usize::MAX },
        SceneOp::Create { id: 2, kind: NodeKind::Html, props: props(json!({"doc": doc})) },
        SceneOp::Insert { parent: 1, child: 2, index: usize::MAX },
    ]);
    scene
}

/// Time in each `tracing` span, by name: (times entered, total).
type SpanTotals = Arc<Mutex<BTreeMap<&'static str, (u64, Duration)>>>;

/// A tracing layer that adds up the time spent in each span, by name.
struct SpanTimes(SpanTotals);

impl<S> Layer<S> for SpanTimes
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_enter(&self, id: &tracing::span::Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(Instant::now());
        }
    }

    fn on_exit(&self, id: &tracing::span::Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id)
            && let Some(at) = span.extensions_mut().remove::<Instant>()
        {
            let mut totals = self.0.lock().unwrap();
            let t = totals.entry(span.name()).or_default();
            t.0 += 1;
            t.1 += at.elapsed();
        }
    }
}

fn main() {
    let mut runs = 7;
    let mut trace = false;
    let mut only: Vec<String> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--runs" => runs = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).expect("--runs N"),
            "--email" => only.push(args.next().expect("--email NAME")),
            "--dir" => dirs.push(args.next().expect("--dir DIR")),
            "--trace" => trace = true,
            other => {
                eprintln!(
                    "usage: html-bench [--runs N] [--email NAME]... [--dir DIR]... [--trace] (not {other})"
                );
                std::process::exit(2);
            }
        }
    }
    let mut gpu = match Offscreen::new(WIDTH as u32, SCREEN_H, wgpu::TextureFormat::Rgba8UnormSrgb) {
        Ok(o) => {
            println!("renderer: {} ({:?})", o.adapter.name, o.adapter.backend);
            Some(o)
        }
        Err(e) => {
            println!("renderer: none ({e}); not timing drawing");
            None
        }
    };
    // Emails of one's own (`--dir`, every .html in it): kept out of the repo.
    let mut own: Vec<(String, String)> = Vec::new();
    for dir in &dirs {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("--dir {dir}: {e}"))
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "html"))
            .collect();
        files.sort();
        for f in files {
            let name = f.file_stem().unwrap().to_string_lossy().into_owned();
            own.push((name, std::fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()))));
        }
    }
    let mut pages: Vec<(&str, &str)> = CORPUS.iter().chain(emails::EMAILS).copied().collect();
    if !own.is_empty() && only.is_empty() {
        pages.clear();
    }
    pages.extend(own.iter().map(|(n, h)| (n.as_str(), h.as_str())));
    if !only.is_empty() {
        pages.retain(|(name, _)| only.iter().any(|o| o == name));
        if pages.is_empty() {
            eprintln!("html-bench: --email is one of {}", emails::names());
            std::process::exit(2);
        }
    }

    println!("median of {runs} runs, in ms; layout at {WIDTH} px wide unless it says {NARROW}\n");
    println!(
        "| page | HTML KB | tree KB | normalize | to JSON | parse+check | layout cold | layout warm | layout {NARROW} | resized | live | a11y | draw |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    let mut fonts = compositor::fonts::ui_only();
    let mut work = Vec::new();
    for &(name, src) in &pages {
        // maild's worker. A tree (an email kept as maild keeps it, its HTML
        // already normalized) has no HTML to time.
        let tree = src.trim_start().starts_with('{');
        let normalize = (!tree).then(|| median(runs, || drop(simplehtml::normalize(src))));
        let doc: simplehtml::Doc = if tree {
            serde_json::from_str(src).expect("a simplehtml tree")
        } else {
            simplehtml::normalize(src)
        };
        let mut json = Vec::new();
        let to_json = median(runs, || json = serde_json::to_vec(&doc).unwrap());
        let value: Value = serde_json::from_slice(&json).unwrap();
        // The compositor, when Mail sets the node's doc.
        let parse = median(runs, || drop(html::parse(value.clone()).unwrap()));
        let parsed: Arc<simplehtml::Doc> = html::parse(value.clone()).unwrap();
        // Cold: a new word cache each time, as for the first email opened.
        let cold = median(runs, || {
            let mut cache = html::Cache::default();
            drop(html::lay_out(&parsed, WIDTH, &|_| None, &mut fonts, &mut cache, &mut Default::default()));
        });
        let mut cache = html::Cache::default();
        let fresh = || simplehtml::layout::Intrinsics::default();
        let laid = html::lay_out(&parsed, WIDTH, &|_| None, &mut fonts, &mut cache, &mut fresh());
        let warm = median(runs, || {
            drop(html::lay_out(&parsed, WIDTH, &|_| None, &mut fonts, &mut cache, &mut fresh()))
        });
        let narrow = median(runs, || {
            drop(html::lay_out(&parsed, NARROW, &|_| None, &mut fonts, &mut cache, &mut fresh()))
        });
        // Resized: laid out again a few pixels narrower or wider, its intrinsic
        // widths kept from the layout before, as a window being resized does.
        let mut kept = fresh();
        let mut step = 0;
        let resized = median(runs, || {
            step += 1;
            let w = WIDTH - (step % 2) as f32 * 7.0;
            drop(html::lay_out(&parsed, w, &|_| None, &mut fonts, &mut cache, &mut kept));
        });
        // Live: the same while the window is being resized, so laid out only
        // down to a screenful below the view (see the compositor's `html_until`).
        let mut kept = fresh();
        drop(html::lay_out(&parsed, WIDTH, &|_| None, &mut fonts, &mut cache, &mut kept));
        let mut step = 0;
        let live = median(runs, || {
            step += 1;
            let w = WIDTH - (step % 2) as f32 * 7.0;
            let at = html::fitting_width(&parsed, w, &|_| None, &mut fonts, &mut cache, &mut kept);
            let until = 2.0 * LIVE_VIEW * at / w;
            drop(
                html::lay_out_until(&parsed, at, w, until, &|_| None, &mut fonts, &mut cache, &mut kept)
                    .fitted(w),
            );
        });
        let a11y = median(runs, || drop(laid.accessibility()));
        let counted =
            simplehtml::layout::layout(&parsed, WIDTH, &mut simplehtml::layout::FixedMeasure, &|_| None);
        work.push((name, counted.stats, counted.fuel_used, simplehtml::layout::fuel_budget(&parsed)));
        // A screenful drawn: the scene's layout pass, draw list and renderer.
        let draw = gpu.as_mut().map(|gpu| {
            let mut scene = scene_with(&value);
            let mut layout = Layout::new(compositor::fonts::ui_only());
            layout.run(&mut scene);
            let list = scene.draw_list();
            gpu.render(&list, 1.0, Rgba::TRANSPARENT, None, |_| {}).expect("renders");
            median(runs, || {
                let list = scene.draw_list();
                gpu.render(&list, 1.0, Rgba::TRANSPARENT, None, |_| {}).expect("renders");
            })
        });
        println!(
            "| {name} | {:.0} | {:.0} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            src.len() as f64 / 1024.0,
            json.len() as f64 / 1024.0,
            normalize.map_or("-".into(), ms),
            ms(to_json),
            ms(parse),
            ms(cold),
            ms(warm),
            ms(narrow),
            ms(resized),
            ms(live),
            ms(a11y),
            draw.map_or("-".into(), ms),
        );
    }
    println!("\nlayout work at {WIDTH} px, measured as fixed-width text (the same on any machine)\n");
    println!(
        "| page | boxes | text runs | words | intrinsic hit/miss | inline-block hit/miss | table passes | lines | paints | fuel |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    for (name, s, used, budget) in work {
        println!(
            "| {name} | {} | {} | {} | {}/{} | {}/{} | {} | {} | {} | {:.1}% |",
            s.boxes,
            s.text_runs,
            s.words,
            s.intrinsic_hits,
            s.intrinsic_misses,
            s.aside_hits,
            s.aside_misses,
            s.table_passes,
            s.lines,
            s.paints,
            used as f64 * 100.0 / budget as f64
        );
    }
    if trace {
        trace_steps(&pages, &mut fonts);
    }
    if let Some(mb) = peak_mb() {
        println!("\npeak memory: {mb:.0} MB");
    }
}

/// Times each traced step of one normalize and cold layout of each page, and
/// prints a table of them.
fn trace_steps(pages: &[(&str, &str)], fonts: &mut glyphon::FontSystem) {
    let totals = SpanTotals::default();
    let subscriber = tracing_subscriber::registry().with(SpanTimes(totals.clone()));
    tracing::subscriber::set_global_default(subscriber).expect("one subscriber");
    let mut rows = Vec::new();
    for &(name, src) in pages {
        totals.lock().unwrap().clear();
        let doc = if src.trim_start().starts_with('{') {
            serde_json::from_str(src).expect("a simplehtml tree")
        } else {
            simplehtml::normalize(src)
        };
        let doc = Arc::new(doc);
        let mut cache = html::Cache::default();
        drop(html::lay_out(&doc, WIDTH, &|_| None, fonts, &mut cache, &mut Default::default()));
        rows.push((name, totals.lock().unwrap().clone()));
    }
    let names: Vec<&str> = {
        let mut all: Vec<&str> = rows.iter().flat_map(|(_, t)| t.keys().copied()).collect();
        all.sort();
        all.dedup();
        all
    };
    println!(
        "\ntime in each traced step of one normalize and cold layout at {WIDTH} px, in ms (times entered)\n"
    );
    println!("| page | {} |", names.join(" | "));
    println!("|---|{}", "---:|".repeat(names.len()));
    for (name, t) in rows {
        let cells: Vec<String> = names
            .iter()
            .map(|n| t.get(n).map_or("-".into(), |(calls, d)| format!("{} ({calls})", ms(*d))))
            .collect();
        println!("| {name} | {} |", cells.join(" | "));
    }
}
