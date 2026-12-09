//! What an HTML email or help page costs, step by step, on this machine: what
//! maild's `html-worker` does (normalize the HTML into a tree), what keeping
//! it costs (its JSON), what the compositor does when Mail shows it (parse and
//! check the tree, lay it out with the real fonts, cold and then with words
//! already measured, and resized: a few pixels narrower or wider, with its
//! intrinsic widths kept from the layout before), its accessibility tree, and
//! drawing a screenful of it.
//! Run with `make html-bench`, or on the Pi with `tools/pi-html-bench`.
//!
//! The pages are simplehtml's corpus (real-world shapes of email and a help
//! page) and a generated newsletter of 400 stories, about 180 KB of HTML.
//! Each step is timed `--runs` times (default 7) and the median printed, in
//! milliseconds. Starting the sandboxed worker process isn't included: on the
//! device that is a fork, exec and sandbox setup per email.

use std::sync::Arc;
use std::time::{Duration, Instant};

use compositor::headless::Offscreen;
use compositor::html;
use compositor::layout::Layout;
use compositor::scene::{ROOT, Rgba, Scene};
use protocol::{NodeKind, SceneOp};
use serde_json::{Value, json};

const CORPUS: &[(&str, &str)] = &[
    ("newsletter", include_str!("../../../simplehtml/tests/corpus/newsletter.html")),
    ("receipt", include_str!("../../../simplehtml/tests/corpus/receipt.html")),
    ("hybrid", include_str!("../../../simplehtml/tests/corpus/hybrid.html")),
    ("thread", include_str!("../../../simplehtml/tests/corpus/thread.html")),
    ("reply", include_str!("../../../simplehtml/tests/corpus/reply.html")),
    ("rtl", include_str!("../../../simplehtml/tests/corpus/rtl.html")),
    ("help", include_str!("../../../simplehtml/tests/corpus/help.html")),
];

/// The view a page is laid out and drawn in: Mail's reading pane.
const WIDTH: f32 = 600.0;
const NARROW: f32 = 360.0;
const SCREEN_H: u32 = 800;

/// A newsletter of `n` stories, each a picture, a heading, a paragraph and a
/// button, in a 600px table (as in simplehtml's budget test).
fn newsletter(n: usize) -> String {
    let mut html = String::from(
        "<html><head><style>.story td{padding:12px;font:15px Arial,sans-serif}\
         .story h2{font:bold 18px Georgia,serif;margin:0 0 6px}.btn{background:#0f766e;color:#fff;padding:8px 14px}\
         @media (max-width:480px){.story td{display:block;width:100%!important}}</style></head>\
         <body style='margin:0;background:#eee'><table width='600' align='center' bgcolor='#ffffff'>",
    );
    for i in 0..n {
        html.push_str(&format!(
            "<tr class='story'><td width='200'><img src='https://news.example.com/img/{i}.jpg' width='180' height='120' alt='Story {i}'></td>\
             <td><h2>Story number {i}</h2><p style='margin:0 0 8px;color:#333'>Lorem ipsum dolor sit amet, consectetur \
             adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam.</p>\
             <a class='btn' href='https://news.example.com/story/{i}?utm_source=email&amp;utm_medium=newsletter'>Read more</a></td></tr>"
        ));
    }
    html.push_str("</table></body></html>");
    html
}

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

fn main() {
    let mut runs = 7;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--runs" => runs = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).expect("--runs N"),
            other => {
                eprintln!("usage: html-bench [--runs N] (not {other})");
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
    let big = newsletter(400);
    let mut pages: Vec<(&str, &str)> = CORPUS.to_vec();
    pages.push(("400 stories", &big));

    println!("median of {runs} runs, in ms; layout at {WIDTH} px wide unless it says {NARROW}\n");
    println!(
        "| page | HTML KB | tree KB | normalize | to JSON | parse+check | layout cold | layout warm | layout {NARROW} | resized | a11y | draw |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    let mut fonts = compositor::fonts::ui_only();
    for (name, src) in pages {
        // maild's worker.
        let normalize = median(runs, || drop(simplehtml::normalize(src)));
        let doc = simplehtml::normalize(src);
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
        let a11y = median(runs, || drop(laid.accessibility()));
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
            "| {name} | {:.0} | {:.0} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            src.len() as f64 / 1024.0,
            json.len() as f64 / 1024.0,
            ms(normalize),
            ms(to_json),
            ms(parse),
            ms(cold),
            ms(warm),
            ms(narrow),
            ms(resized),
            ms(a11y),
            draw.map_or("-".into(), ms),
        );
    }
    if let Some(mb) = peak_mb() {
        println!("\npeak memory: {mb:.0} MB");
    }
}
