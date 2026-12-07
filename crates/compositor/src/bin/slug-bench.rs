//! What large text costs drawn from its curves (see `compositor::curves`)
//! against glyphon's atlas. Run with `make slug-bench`; on the Pi 4 under an
//! exclusive lease, to record the numbers in docs/pi4-curve-text-bench.md.
//!
//! Each frame is drawn whole and waited for, so the times are what a frame of
//! that text costs the GPU and the CPU together.
//!
//! - **title**: a 300 px title zoomed from 25% to 800% (its size changing every
//!   frame, as zooming does until there's a canvas node): the atlas draws every
//!   glyph again at each size, the curves don't. Also how many glyphs the curve
//!   cache holds after the first size and after the sweep: the same, if zooming
//!   adds nothing.
//! - **fill**: the screen filled with lines of large text, still and zooming
//!   slightly (90% to 110%) every frame.
//!
//! `slug-bench --size 1280x720 --frames 30` changes the screen and how many
//! frames each row times.

use std::time::{Duration, Instant};

use compositor::headless::Offscreen;
use compositor::scene::{Align, DrawList, Layer, Rect, Rgba, TextItem};

const WHITE: Rgba = Rgba([255, 255, 255, 255]);
const PROSE: &str = "The light over the harbour was thin and grey when she walked down to the water";

struct Args {
    w: u32,
    h: u32,
    frames: usize,
}

fn args() -> Args {
    let mut a = Args { w: 1920, h: 1080, frames: 60 };
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--size" => {
                let (w, h) = argv[i + 1].split_once('x').expect("--size WxH");
                (a.w, a.h) = (w.parse().expect("width"), h.parse().expect("height"));
                i += 1;
            }
            "--frames" => {
                a.frames = argv[i + 1].parse().expect("--frames N");
                i += 1;
            }
            other => panic!("unknown argument {other}"),
        }
        i += 1;
    }
    a
}

fn text(node: u64, s: &str, size: f32, rect: Rect) -> TextItem {
    TextItem {
        node,
        slot: 0,
        text: s.into(),
        font: compositor::style::Font { size, weight: 700, ..compositor::style::Font::default() },
        color: Rgba([20, 20, 30, 255]),
        align: Align::Left,
        icon: None,
        truncate: false,
        highlight: None,
        runs: None,
        stroke: None,
        rect,
        clip: rect,
    }
}

fn list(texts: Vec<TextItem>) -> DrawList {
    DrawList { layers: vec![Layer { texts, ..Layer::default() }], ..DrawList::default() }
}

/// One title, centred, at `size` px.
fn title(a: &Args, size: f32) -> DrawList {
    let rect = Rect {
        x: a.w as f32 * 0.5 - size * 2.0,
        y: a.h as f32 * 0.5 - size * 0.6,
        w: size * 6.0,
        h: size * 1.4,
    };
    list(vec![text(1, "Curves", size, rect)])
}

/// Lines of prose at `size` px, as many as fill the screen.
fn fill(a: &Args, size: f32) -> DrawList {
    let line = size * 1.25;
    let rows = (a.h as f32 / line).ceil() as usize;
    list(
        (0..rows)
            .map(|r| {
                let rect = Rect { x: 0.0, y: r as f32 * line, w: a.w as f32, h: line };
                let start = (r * 7) % PROSE.len();
                let s = format!("{}{}", &PROSE[start..], &PROSE[..start]);
                TextItem { truncate: true, ..text(r as u64 + 1, &s, size, rect) }
            })
            .collect(),
    )
}

/// Draw `frames` frames, the `n`th from `scene(n)`, and give the mean and worst.
fn time(gpu: &mut Offscreen, frames: usize, scene: impl Fn(usize) -> DrawList) -> (Duration, Duration) {
    // A frame first to load fonts, shape and cache, as a running desktop has.
    gpu.draw(&scene(0), 1.0, WHITE, None).expect("draws");
    let (mut sum, mut worst) = (Duration::ZERO, Duration::ZERO);
    for n in 0..frames {
        let l = scene(n + 1);
        let t = Instant::now();
        gpu.draw(&l, 1.0, WHITE, None).expect("draws");
        let d = t.elapsed();
        sum += d;
        worst = worst.max(d);
    }
    (sum / frames as u32, worst)
}

fn ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1000.0)
}

fn row(name: &str, way: &str, (mean, worst): (Duration, Duration), note: &str) {
    println!("{name:<28} {way:<7} {:>9} {:>9}  {note}", ms(mean), ms(worst));
}

fn main() {
    let a = args();
    let mut gpu = match Offscreen::new(a.w, a.h, wgpu::TextureFormat::Rgba8UnormSrgb) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("slug-bench needs a GPU: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "renderer: {} ({:?}), {}x{}, {} frames a row",
        gpu.adapter.name, gpu.adapter.backend, a.w, a.h, a.frames
    );
    println!("curve text from {} px\n", compositor::curves::THRESHOLD);
    println!("{:<28} {:<7} {:>9} {:>9}", "scene", "way", "mean ms", "worst ms");
    let f = a.frames;
    let ways: [(&str, f32); 2] = [("curves", 0.0), ("atlas", f32::INFINITY)];

    // A title zooming from 25% to 800% of 300 px and back, a size each frame. The
    // atlas can't hold a glyph over about 2000 px, so it stops at 200%.
    for (way, threshold) in ways {
        gpu.set_curve_threshold(threshold);
        let top = if threshold.is_finite() { 8.0 } else { 2.0 };
        let zoom = |n: usize| {
            let k = (n % 60) as f32 / 59.0;
            let k = 1.0 - (1.0 - 2.0 * k).abs();
            0.25 * (top / 0.25f32).powf(k)
        };
        gpu.draw(&title(&a, 300.0 * 0.25), 1.0, WHITE, None).expect("draws");
        let before = gpu.curve_cache().0;
        let t = time(&mut gpu, f, |n| title(&a, 300.0 * zoom(n)));
        let after = gpu.curve_cache();
        let note = if threshold.is_finite() {
            format!(
                "{before} glyphs cached at 25%, {} after the sweep ({} KB of textures)",
                after.0,
                after.1 / 1024
            )
        } else {
            String::new()
        };
        row(&format!("title, zooming 25%-{:.0}%", top * 100.0), way, t, &note);
    }
    for (way, threshold) in ways {
        gpu.set_curve_threshold(threshold);
        row("title 300 px, still", way, time(&mut gpu, f, |_| title(&a, 300.0)), "");
    }

    // The screen full of text.
    for size in [48.0, 96.0, 300.0] {
        for (way, threshold) in ways {
            gpu.set_curve_threshold(threshold);
            row(&format!("fill {size:.0} px, still"), way, time(&mut gpu, f, |_| fill(&a, size)), "");
        }
        for (way, threshold) in ways {
            gpu.set_curve_threshold(threshold);
            let zoom = |n: usize| size * (0.9 + 0.2 * ((n as f32 * 0.21).sin() * 0.5 + 0.5));
            row(&format!("fill {size:.0} px, zooming"), way, time(&mut gpu, f, |n| fill(&a, zoom(n))), "");
        }
    }
    println!("\n60 fps is 16.67 ms a frame.");
}
