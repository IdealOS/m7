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
//! `--threads N` adds the prototypes from the threading research (#480), each
//! timed against the single-threaded step it would replace: a cold layout
//! with the page's words measured first on N threads (each with its own
//! `FontSystem`), the live resize layout run on a worker thread (the time
//! until the main thread has it back), and the pages normalized as a batch
//! on N threads, as Feeds could.
//!
//! Last, with a GPU, the stress pages (fixtures/html/stress: rounded boxes,
//! rounded pictures, shadows, gradients, dotted and dashed borders, and all
//! of them together, as first-party pages) scrolled two screens in
//! [`STRESS_FRAMES`] frames, each frame's draw list built and drawn: the
//! median frame, its CPU encoding and its GPU time, and the 90th percentile
//! frame (the slowest are text met for the first time, shaped and uploaded).
//! Their pictures get pixels as the desktop gives them once loaded. With
//! `HTML_BENCH_SHOTS=DIR`, each page's last frame is saved there as a PNG.
//!
//! `--shaders` only makes the renderer, which compiles its shaders, and stops:
//! with `QUAD_SHADER_NAMES=1` and, on the Pi, `V3D_DEBUG=shaderdb`, what each
//! quad shader compiled to, threads included (see tools/pi-html-bench).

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

/// The stress pages: what each of the compositor's newer drawing features
/// costs in bulk.
const STRESS: &[(&str, &str)] = &[
    ("corners", include_str!("../../../../fixtures/html/stress/corners.html")),
    ("pictures", include_str!("../../../../fixtures/html/stress/pictures.html")),
    ("shadows", include_str!("../../../../fixtures/html/stress/shadows.html")),
    ("gradients", include_str!("../../../../fixtures/html/stress/gradients.html")),
    ("borders", include_str!("../../../../fixtures/html/stress/borders.html")),
    ("mixed", include_str!("../../../../fixtures/html/stress/mixed.html")),
];
/// Frames a stress page is scrolled in, two screens down.
const STRESS_FRAMES: usize = 40;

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
    let mut threads = 0;
    let mut shaders = false;
    let mut only: Vec<String> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--runs" => runs = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).expect("--runs N"),
            "--email" => only.push(args.next().expect("--email NAME")),
            "--dir" => dirs.push(args.next().expect("--dir DIR")),
            "--trace" => trace = true,
            "--shaders" => shaders = true,
            "--threads" => {
                threads = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).expect("--threads N")
            }
            other => {
                eprintln!(
                    "usage: html-bench [--runs N] [--email NAME]... [--dir DIR]... [--trace] [--threads N] [--shaders] (not {other})"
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
    if shaders {
        return;
    }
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
        "| page | HTML KB | tree KB | normalize | to JSON | parse+check | layout cold | first screen | layout warm | layout {NARROW} | resized | live | a11y | draw |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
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
        // First screen: cold too, but laid out only down to a screenful below
        // the view, as a page's first layout is (#1045); the rest follows a
        // frame later.
        let first = median(runs, || {
            let mut cache = html::Cache::default();
            let mut kept = Default::default();
            let at = html::fitting_width(&parsed, WIDTH, &|_| None, &mut fonts, &mut cache, &mut kept);
            let until = 2.0 * LIVE_VIEW * at / WIDTH;
            drop(html::lay_out_until(
                &parsed,
                at,
                WIDTH,
                until,
                &|_| None,
                &mut fonts,
                &mut cache,
                &mut kept,
            ));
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
            "| {name} | {:.0} | {:.0} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            src.len() as f64 / 1024.0,
            json.len() as f64 / 1024.0,
            normalize.map_or("-".into(), ms),
            ms(to_json),
            ms(parse),
            ms(cold),
            ms(first),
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
    if threads > 0 {
        threaded::run(&pages, runs, threads, &mut fonts);
    }
    if trace {
        trace_steps(&pages, &mut fonts);
    }
    if let Some(gpu) = gpu.as_mut() {
        stress(gpu);
    }
    if let Some(mb) = peak_mb() {
        println!("\npeak memory: {mb:.0} MB");
    }
}

/// Times each [`STRESS`] page scrolled two screens, a frame at a time, as a
/// scroll view in a window redraws it, and prints a table of them.
fn stress(gpu: &mut Offscreen) {
    use compositor::image::Image;

    const VIEW: u64 = 2;
    /// A frame's time, its encoding and GPU times, items, and pixels if kept.
    type Frame = (Duration, Duration, Duration, usize, Vec<u8>);
    let shots = std::env::var("HTML_BENCH_SHOTS").ok();
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).expect("HTML_BENCH_SHOTS is a folder");
    }
    let props = |v: Value| v.as_object().unwrap().clone();
    // A picture's pixels: a 300 x 200 gradient, like a photo's worth of texels.
    let picture = Arc::new(Image {
        width: 300,
        height: 200,
        rgba: (0..200u32)
            .flat_map(|y| {
                (0..300u32).flat_map(move |x| [(x * 255 / 300) as u8, (y * 255 / 200) as u8, 160, 255])
            })
            .collect(),
    });
    println!(
        "\nstress pages, first-party, scrolled two screens in {STRESS_FRAMES} frames {WIDTH} x {SCREEN_H}: \
         medians in ms, and the 90th percentile frame\n"
    );
    println!("| stress page | items | frame | encode | gpu | p90 |");
    println!("|---|---:|---:|---:|---:|---:|");
    for &(name, html) in STRESS {
        let limits = simplehtml::Limits {
            link_schemes: &protocol::HTML_LINK_SCHEMES,
            image_schemes: &protocol::HTML_IMAGE_SCHEMES,
            ..simplehtml::Limits::of(simplehtml::Profile::FirstParty)
        };
        let doc = simplehtml::normalize_profile_with(html, simplehtml::Profile::FirstParty, &limits);
        // Each picture by its name (as `html::image_cid` gives it), loaded.
        let (mut images, mut sizes) = (serde_json::Map::new(), serde_json::Map::new());
        for n in &doc.nodes {
            if let simplehtml::Kind::Image(simplehtml::Image {
                src:
                    simplehtml::ImageSrc::Cid(c)
                    | simplehtml::ImageSrc::Relative(c)
                    | simplehtml::ImageSrc::Remote(c),
                ..
            }) = &n.kind
            {
                let cid = c.to_ascii_lowercase();
                let hash = cid.trim_start_matches("blob:").to_string();
                images.insert(cid.clone(), json!(hash));
                sizes.insert(cid, json!([picture.width, picture.height]));
            }
        }
        let doc = serde_json::to_value(doc).unwrap();
        let mut scene = Scene::new();
        scene.apply_all([
            SceneOp::Create {
                id: 1,
                kind: NodeKind::Vstack,
                props: props(json!({"x": 0, "y": 0, "w": WIDTH, "h": SCREEN_H})),
            },
            SceneOp::Insert { parent: ROOT, child: 1, index: usize::MAX },
            SceneOp::Create { id: VIEW, kind: NodeKind::Scroll, props: props(json!({"grow": 1})) },
            SceneOp::Insert { parent: 1, child: VIEW, index: usize::MAX },
            SceneOp::Create {
                id: 3,
                kind: NodeKind::Html,
                props: props(json!({"doc": doc, "firstParty": true, "images": images, "_sizes": sizes, "_ready": sizes})),
            },
            SceneOp::Insert { parent: VIEW, child: 3, index: usize::MAX },
        ]);
        let mut layout = Layout::new(compositor::fonts::ui_only());
        let mut frame = |y: f32, scene: &mut Scene, layout: &mut Layout| {
            scene.apply(SceneOp::Set { id: VIEW, props: props(json!({ "_scroll": y })) });
            let t = Instant::now();
            layout.run(scene);
            let mut list = scene.draw_list();
            let mut items = 0;
            for layer in &mut list.layers {
                items += layer.items();
                for i in &mut layer.images {
                    i.pixels = Some(picture.clone());
                }
            }
            let mut rows = Vec::new();
            gpu.render(&list, 1.0, Rgba([255, 255, 255, 255]), None, |row| {
                if shots.is_some() {
                    rows.extend_from_slice(row)
                }
            })
            .expect("renders");
            (t.elapsed(), gpu.timing.encode, gpu.timing.gpu, items, rows)
        };
        // Once, so the fonts' glyphs and the pictures are on the GPU, as in a
        // window that's been showing the page.
        frame(0.0, &mut scene, &mut layout);
        let mut times: Vec<Frame> = (1..=STRESS_FRAMES)
            .map(|f| frame(2.0 * SCREEN_H as f32 * f as f32 / STRESS_FRAMES as f32, &mut scene, &mut layout))
            .collect();
        if let (Some(dir), Some(last)) = (&shots, times.last()) {
            let shot =
                compositor::headless::Image { width: WIDTH as u32, height: SCREEN_H, pixels: last.4.clone() };
            shot.save_png(&std::path::Path::new(dir).join(format!("{name}.png"))).expect("saves the frame");
        }
        let items = times.iter().map(|t| t.3).max().unwrap_or(0);
        let mut at = |k: fn(&Frame) -> Duration, q: f32| {
            times.sort_by_key(k);
            k(&times[((times.len() - 1) as f32 * q).round() as usize])
        };
        let (total, p90) = (at(|t| t.0, 0.5), at(|t| t.0, 0.9));
        let (encode, on_gpu) = (at(|t| t.1, 0.5), at(|t| t.2, 0.5));
        println!("| {name} | {items} | {} | {} | {} | {} |", ms(total), ms(encode), ms(on_gpu), ms(p90));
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

/// The threading research's prototypes (#480): not how the compositor works
/// today, but what each would save on this machine.
mod threaded {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use compositor::html;
    use simplehtml::layout::{self as hl, Measure};

    use super::{LIVE_VIEW, WIDTH, median, ms, peak_mb};

    /// Records the words layout asks to measure, giving them the fixed
    /// stand-in's widths.
    #[derive(Default)]
    struct Recorder {
        seen: HashSet<(String, u8, u32, u16, bool)>,
        words: Vec<(String, hl::Font)>,
    }

    impl Measure for Recorder {
        fn width(&mut self, text: &str, font: &hl::Font) -> f32 {
            let key = (text.to_owned(), font.family as u8, font.size.to_bits(), font.weight, font.italic);
            if self.seen.insert(key) {
                self.words.push((text.to_owned(), *font));
            }
            hl::FixedMeasure.width(text, font)
        }
    }

    /// The words a layout of `doc` at `WIDTH` measures.
    fn words_of(doc: &simplehtml::Doc) -> Vec<(String, hl::Font)> {
        let mut r = Recorder::default();
        drop(hl::layout(doc, WIDTH, &mut r, &|_| None));
        r.words
    }

    /// Measures `words` on as many threads as there are `fonts`, each in a
    /// cache of its own, and gives one cache with them all.
    fn measure_parallel(fonts: &mut [glyphon::FontSystem], words: &[(String, hl::Font)]) -> html::Cache {
        let n = fonts.len();
        let chunk = words.len().div_ceil(n).max(1);
        let caches: Vec<html::Cache> = std::thread::scope(|s| {
            let handles: Vec<_> = fonts
                .iter_mut()
                .zip(words.chunks(chunk))
                .map(|(fonts, part)| {
                    s.spawn(move || {
                        let mut cache = html::Cache::default();
                        cache.measure_all(fonts, part);
                        cache
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let mut all = html::Cache::default();
        for c in caches {
            all.merge(c);
        }
        all
    }

    /// A layout thread with fonts and a word cache of its own: it lays a
    /// page out live (down to a screenful below the view), as the compositor
    /// would while a window is resized, and sends it back.
    struct Worker {
        to: mpsc::Sender<(Arc<simplehtml::Doc>, f32)>,
        back: mpsc::Receiver<html::Laid>,
    }

    impl Worker {
        fn new() -> Worker {
            let (to, from_main) = mpsc::channel::<(Arc<simplehtml::Doc>, f32)>();
            let (to_main, back) = mpsc::channel();
            std::thread::spawn(move || {
                let mut fonts = compositor::fonts::ui_only();
                let mut cache = html::Cache::default();
                let mut kept = (None::<Arc<simplehtml::Doc>>, hl::Intrinsics::default());
                for (doc, w) in from_main {
                    if !kept.0.as_ref().is_some_and(|d| Arc::ptr_eq(d, &doc)) {
                        kept = (Some(doc.clone()), Default::default());
                    }
                    let at = html::fitting_width(&doc, w, &|_| None, &mut fonts, &mut cache, &mut kept.1);
                    let until = 2.0 * LIVE_VIEW * at / w;
                    let laid = html::lay_out_until(
                        &doc,
                        at,
                        w,
                        until,
                        &|_| None,
                        &mut fonts,
                        &mut cache,
                        &mut kept.1,
                    )
                    .fitted(w);
                    if to_main.send(laid).is_err() {
                        break;
                    }
                }
            });
            Worker { to, back }
        }

        /// Sends `doc` to be laid out `w` wide and waits for it.
        fn lay_out(&self, doc: &Arc<simplehtml::Doc>, w: f32) -> html::Laid {
            self.to.send((doc.clone(), w)).unwrap();
            self.back.recv().unwrap()
        }
    }

    pub fn run(pages: &[(&str, &str)], runs: usize, threads: usize, fonts: &mut glyphon::FontSystem) {
        let before = peak_mb();
        let made = Instant::now();
        let mut pool: Vec<glyphon::FontSystem> = (0..threads).map(|_| compositor::fonts::ui_only()).collect();
        let made = made.elapsed();
        println!(
            "\nthreading prototypes (#480), {threads} threads; median of {runs} runs, in ms\n\n\
             {threads} more FontSystems took {} ms to make{}.\n",
            ms(made),
            match (before, peak_mb()) {
                (Some(a), Some(b)) => format!(", peak memory {a:.0} -> {b:.0} MB"),
                _ => String::new(),
            }
        );
        println!(
            "| page | words | layout cold | find words | measure on {threads} | layout after | cold on {threads} | cold, shipped | live | live on worker |"
        );
        println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
        // What the compositor does now (#1038): its pool, made once and kept.
        let mut shipped_pool = None;
        let worker = Worker::new();
        let docs: Vec<Arc<simplehtml::Doc>> = pages
            .iter()
            .map(|(_, src)| {
                Arc::new(if src.trim_start().starts_with('{') {
                    serde_json::from_str(src).expect("a simplehtml tree")
                } else {
                    simplehtml::normalize(src)
                })
            })
            .collect();
        for ((name, _), doc) in pages.iter().zip(&docs) {
            let cold = median(runs, || {
                let mut cache = html::Cache::default();
                drop(html::lay_out(doc, WIDTH, &|_| None, fonts, &mut cache, &mut Default::default()));
            });
            let words = words_of(doc);
            let find = median(runs, || drop(words_of(doc)));
            // Measured on the threads, each run in fresh caches (but the
            // threads' fonts kept, as a pool's would be).
            let measure = median(runs, || drop(measure_parallel(&mut pool, &words)));
            let mut cache = measure_parallel(&mut pool, &words);
            let after = {
                // Each run in a copy of the measured cache: measure again,
                // then time only the layout.
                let mut times: Vec<Duration> = (0..runs)
                    .map(|_| {
                        let mut c = measure_parallel(&mut pool, &words);
                        let t = Instant::now();
                        drop(html::lay_out(doc, WIDTH, &|_| None, fonts, &mut c, &mut Default::default()));
                        t.elapsed()
                    })
                    .collect();
                times.sort();
                times[times.len() / 2]
            };
            drop(html::lay_out(doc, WIDTH, &|_| None, fonts, &mut cache, &mut Default::default()));
            let total = median(runs, || {
                let ws = words_of(doc);
                let mut c = measure_parallel(&mut pool, &ws);
                drop(html::lay_out(doc, WIDTH, &|_| None, fonts, &mut c, &mut Default::default()));
            });
            // As the compositor lays out a new page: words listed by
            // `layout::words` and measured ahead if there are enough.
            let shipped = median(runs, || {
                let mut c = html::Cache::default();
                c.measure_ahead(&mut shipped_pool, fonts, doc, WIDTH);
                drop(html::lay_out(doc, WIDTH, &|_| None, fonts, &mut c, &mut Default::default()));
            });
            // Live, inline (as today) and on the worker, the worker warmed
            // first as a page already open would be.
            let mut kept = hl::Intrinsics::default();
            drop(html::lay_out(doc, WIDTH, &|_| None, fonts, &mut cache, &mut kept));
            let mut step = 0;
            let live = median(runs, || {
                step += 1;
                let w = WIDTH - (step % 2) as f32 * 7.0;
                let at = html::fitting_width(doc, w, &|_| None, fonts, &mut cache, &mut kept);
                let until = 2.0 * LIVE_VIEW * at / w;
                drop(
                    html::lay_out_until(doc, at, w, until, &|_| None, fonts, &mut cache, &mut kept).fitted(w),
                );
            });
            drop(worker.lay_out(doc, WIDTH));
            let mut step = 0;
            let on_worker = median(runs, || {
                step += 1;
                drop(worker.lay_out(doc, WIDTH - (step % 2) as f32 * 7.0));
            });
            println!(
                "| {name} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                words.len(),
                ms(cold),
                ms(find),
                ms(measure),
                ms(after),
                ms(total),
                ms(shipped),
                ms(live),
                ms(on_worker)
            );
        }
        // Normalizing the pages as one batch: in turn, and on the threads.
        let sources: Vec<&str> =
            pages.iter().map(|(_, s)| *s).filter(|s| !s.trim_start().starts_with('{')).collect();
        let one = median(runs, || {
            for s in &sources {
                drop(simplehtml::normalize(s));
            }
        });
        let many = median(runs, || {
            let next = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    scope.spawn(|| {
                        while let Some(s) = sources.get(next.fetch_add(1, Ordering::Relaxed)) {
                            drop(simplehtml::normalize(s));
                        }
                    });
                }
            });
        });
        println!(
            "\nnormalizing all {} pages as a batch: {} ms in turn, {} ms on {threads} threads ({:.2}x)",
            sources.len(),
            ms(one),
            ms(many),
            one.as_secs_f64() / many.as_secs_f64()
        );
    }
}
