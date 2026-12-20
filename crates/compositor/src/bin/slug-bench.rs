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
//! - **canvas title**: the 300 px title drawn through a zoom from 25% to 800%,
//!   as a canvas zooms it: the text stays the same size and only its transform
//!   changes, so the curve cache shouldn't grow at all. Then turned to 0, 30
//!   and 90 degrees.
//! - **canvas**: a window-filling canvas of 3,000 children (rects and labels)
//!   panned and zoomed by scrolling and pinching, as the desktop does it: the
//!   input, the draw list (culling included) and the drawing, timed apart.
//!   Then the same grid with every child a rect, every child a label, mixed
//!   with labels that draw (the first scene's labels have no height, so they
//!   draw nothing), and at zoom 1 instead of 0.5, to split the drawing time; and how many
//!   quads and curve instances (glyphs drawn from their curves) a frame drew,
//!   how many times the quad and backdrop shaders shaded each pixel, and the
//!   drawing time split into the renderer's CPU encoding and the GPU wait.
//!
//! `slug-bench --size 1280x720 --frames 30` changes the screen and how many
//! frames each row times.

use std::time::{Duration, Instant};

use compositor::desktop::{Call, Desktop, Out, ZOOM_SETTLES};
use compositor::headless::Offscreen;
use compositor::input::{Input, Mods};
use compositor::scene::{Align, DrawList, Layer, Paint, PathItem, Rect, Rgba, TextItem};
use compositor::transform::Affine;
use protocol::Sender;
use serde_json::{Value, json};
use std::sync::Arc;

const WHITE: Rgba = Rgba([255, 255, 255, 255]);
const PROSE: &str = "The light over the harbour was thin and grey when she walked down to the water";

struct Args {
    w: u32,
    h: u32,
    frames: usize,
    /// Profile the curve shader instead (`--probe`).
    probe: bool,
    /// Save each canvas variant's first frame as a PNG here (`--shots DIR`).
    shots: Option<std::path::PathBuf>,
}

fn args() -> Args {
    let mut a = Args { w: 1920, h: 1080, frames: 60, probe: false, shots: None };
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
            "--probe" => a.probe = true,
            "--shots" => {
                a.shots = Some(argv[i + 1].clone().into());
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
        effects: None,
        fill: None,
        rect,
        clip: rect,
    }
}

fn list(texts: Vec<TextItem>) -> DrawList {
    DrawList { layers: vec![Layer { texts, ..Layer::default() }], ..DrawList::default() }
}

/// The shapes the shape scenes draw, in a 100 by 100 box of path units: a
/// star (lines), a ring (two circles, even-odd) and a leaf (quadratic curves).
const SHAPES: [(&str, bool); 3] = [
    ("M50 2 L61 38 L98 38 L68 60 L79 96 L50 74 L21 96 L32 60 L2 38 L39 38 Z", false),
    ("M50 4 A46 46 0 1 1 49.99 4 Z M50 26 A24 24 0 1 0 50.01 26 Z", true),
    ("M10 90 Q10 10 90 10 Q90 90 10 90 Z M30 70 Q50 50 70 30", false),
];

/// The screen tiled with shapes `cell` px across, filled or stroked (6 path
/// units wide, round joins). Each geometry is parsed once and shared, as the
/// compositor shares a path's.
fn shapes(a: &Args, cell: f32, stroked: bool) -> DrawList {
    thread_local! {
        static GEOMETRY: Vec<Arc<compositor::paths::Geometry>> =
            SHAPES.iter().map(|(d, _)| compositor::paths::inline(d).expect("path data")).collect();
    }
    let stroke = Arc::new(compositor::paths::Stroke {
        width: 6.0,
        join: kurbo::Join::Round,
        ..compositor::paths::Stroke::default()
    });
    let scale = cell / 110.0;
    let (cols, rows) = ((a.w as f32 / cell).ceil() as usize, (a.h as f32 / cell).ceil() as usize);
    let paths = GEOMETRY.with(|g| {
        (0..cols * rows)
            .map(|i| {
                let k = i % SHAPES.len();
                let origin = ((i % cols) as f32 * cell + cell * 0.05, (i / cols) as f32 * cell + cell * 0.05);
                let (paint, pad) = if stroked {
                    (Paint::Stroke(stroke.clone()), stroke.width * stroke.reach() * 0.5)
                } else {
                    (Paint::Fill { even_odd: SHAPES[k].1 }, 0.0)
                };
                let b = g[k].bounds;
                PathItem {
                    node: i as u64 + 1,
                    geometry: g[k].clone(),
                    origin,
                    scale,
                    color: Rgba([30, 60, 120, 255]),
                    paint,
                    rect: Rect {
                        x: origin.0 + (b.x - pad) * scale,
                        y: origin.1 + (b.y - pad) * scale,
                        w: (b.w + pad * 2.0) * scale,
                        h: (b.h + pad * 2.0) * scale,
                    },
                    clip: Rect::INFINITE,
                }
            })
            .collect()
    });
    DrawList { layers: vec![Layer { paths, ..Layer::default() }], ..DrawList::default() }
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

/// The 300 px title drawn through a zoom of `zoom` and a turn of `angle`
/// degrees about the screen's middle, as a canvas or a turned group draws it.
fn canvas_title(a: &Args, zoom: f32, angle: f32) -> DrawList {
    let mut l = title(a, 300.0);
    let (cx, cy) = (a.w as f32 * 0.5, a.h as f32 * 0.5);
    let m = Affine::translate(-cx, -cy)
        .then(&Affine::rotate(angle))
        .then(&Affine::scale(zoom, zoom))
        .then(&Affine::translate(cx, cy));
    l.layers[0].transform = Some(m);
    l
}

/// How many children the canvas scene's canvas holds.
const CANVAS_CHILDREN: usize = 3000;

/// What the canvas scene's children are: the grid and child count stay the
/// same, so the variants split the drawing time between rects and labels.
#[derive(Clone, Copy, PartialEq)]
enum CanvasMix {
    /// Rounded rects, every tenth a label: the scene as first measured. Its
    /// labels have no height, and a canvas doesn't lay its children out, so they
    /// draw nothing: kept as it was, so old numbers stay comparable.
    Mixed,
    /// The same, its labels given a height so they draw.
    MixedText,
    /// Every child a rounded rect.
    Rects,
    /// Every child a label, given a height so it draws.
    Labels,
}

/// A desktop with one window filling the screen, holding a canvas of
/// [`CANVAS_CHILDREN`] children in a grid, as `mix` says, shown at `zoom`.
/// Returns it and the canvas's middle on screen.
fn canvas_desktop(a: &Args, mix: CanvasMix, zoom: f32) -> (Desktop, (f32, f32)) {
    let (w, h) = (a.w as f32, a.h as f32);
    let mut d = Desktop::with_fonts(w, h, compositor::fonts::ui_only());
    d.scene.apply_all(compositor::demo::build(w, h, 0));
    d.set_screen(w, h);
    let app = Some(Sender::App { app: "org.idealos.slugbench".into(), conn: 1 });
    let out = d.call(Call::Request {
        id: 10,
        from: app.clone(),
        method: "open_window".into(),
        params: json!({"title": "Canvas", "width": a.w, "height": a.h}),
        stream: true,
    });
    let window = out
        .iter()
        .find_map(|o| match o {
            Out::Part { data, .. } => data.get("window").and_then(Value::as_u64),
            _ => None,
        })
        .expect("a window");
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "canvas", "props": {"x": 0, "y": 0, "w": w, "h": h, "view": {"x": 0, "y": 0, "zoom": zoom}}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
    ];
    for i in 0..CANVAS_CHILDREN {
        let id = 10 + i as u64;
        let (x, y) = ((i % 60) as f32 * 120.0, (i / 60) as f32 * 120.0);
        let label = match mix {
            CanvasMix::Mixed | CanvasMix::MixedText => i % 10 == 0,
            CanvasMix::Rects => false,
            CanvasMix::Labels => true,
        };
        let node = if label && mix == CanvasMix::Mixed {
            json!({"op": "create", "id": id, "type": "label", "props": {"x": x, "y": y, "w": 100, "text": format!("Item {i}"), "size": 18}})
        } else if label {
            json!({"op": "create", "id": id, "type": "label", "props": {"x": x, "y": y, "w": 100, "h": 24, "text": format!("Item {i}"), "size": 18}})
        } else {
            json!({"op": "create", "id": id, "type": "rect", "props": {"x": x, "y": y, "w": 90, "h": 90, "radius": 12, "color": "#334155"}})
        };
        ops.push(node);
        ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
    }
    d.call(Call::Request {
        id: 11,
        from: app,
        method: "commit".into(),
        params: json!({"window": window, "ops": ops}),
        stream: false,
    });
    let frame = d.apps.frame_of(window).expect("the window's frame");
    d.scene.end_window_animation(frame);
    d.relayout();
    (d, (w * 0.5, h * 0.5))
}

/// What [`canvas_frames`] measured.
struct CanvasTimes {
    /// Mean input, draw list and drawing times.
    means: [Duration; 3],
    /// The worst whole frame.
    worst: Duration,
    /// The fewest and most layer items a frame drew.
    items: (usize, usize),
    /// Mean quads and curve instances (glyphs drawn from their curves) a frame
    /// drew, from the renderer's stats.
    quads: usize,
    /// Of the mean drawing time, the renderer on the CPU recording the frame's
    /// GPU commands (text shaping included), and the wait for the GPU after.
    encode: Duration,
    gpu: Duration,
    /// Mean text items drawn a frame.
    texts: usize,
    curves: usize,
    /// Mean pixels the quad and backdrop shaders ran on a frame, over the
    /// screen's: how many times each pixel was shaded.
    shaded: f64,
    /// Mean items drawn into the canvas's picture a frame (see
    /// `compositor::canvas_cache`): 0 when only the view moved.
    redrawn: usize,
    /// Zooming with the picture kept: the frame after the pinch stops, which
    /// draws the picture sharp at the new zoom, and the items it drew.
    settle: Option<(Duration, usize)>,
}

/// Time the canvas scene: each frame a scroll (panning) or a pinch (zooming)
/// at the canvas's middle, then the draw list, then drawing it. `kept`: with
/// the canvas's pixels kept between frames, as the desktop draws it; else drawn
/// whole every frame, as before they were.
fn canvas_frames(
    gpu: &mut Offscreen,
    a: &Args,
    mix: CanvasMix,
    zoom: f32,
    zooming: bool,
    kept: bool,
) -> CanvasTimes {
    gpu.set_keep_canvases(kept);
    let (mut d, (cx, cy)) = canvas_desktop(a, mix, zoom);
    d.input(Input::MotionTo { x: cx, y: cy });
    d.input(Input::Modifiers(Mods::default()));
    let first = d.draw_list();
    gpu.draw(&first, 1.0, WHITE, None).expect("draws");
    if let (Some(dir), false) = (&a.shots, zooming) {
        let name = format!(
            "canvas-{}-zoom{zoom}.png",
            match mix {
                CanvasMix::Mixed => "mixed",
                CanvasMix::MixedText => "mixed-text",
                CanvasMix::Rects => "rects",
                CanvasMix::Labels => "labels",
            }
        );
        let img = compositor::headless::render(&first, a.w, a.h, 1.0).expect("renders");
        img.save_png(&dir.join(name)).expect("saves the shot");
    }
    let (mut sums, mut worst, mut items) = ([Duration::ZERO; 3], Duration::ZERO, (0, usize::MAX));
    let (mut quads, mut texts, mut curves, mut shaded, mut redrawn) = (0, 0, 0, 0u64, 0);
    let (mut encode, mut gpu_wait) = (Duration::ZERO, Duration::ZERO);
    for n in 0..a.frames {
        let t0 = Instant::now();
        let phase = (n as f32 * 0.15).sin();
        if zooming {
            d.input(Input::Pinch { scale: 1.0 + 0.04 * phase });
        } else {
            d.input(Input::Scroll { dx: 24.0 * phase, dy: 18.0 });
        }
        let t1 = Instant::now();
        let list = d.draw_list();
        let t2 = Instant::now();
        let stats = gpu.draw(&list, 1.0, WHITE, None).expect("draws");
        let t3 = Instant::now();
        (quads, texts) = (quads + stats.quads, texts + stats.texts);
        (encode, gpu_wait) = (encode + gpu.timing.encode, gpu_wait + gpu.timing.gpu);
        (curves, shaded) = (curves + stats.curves, shaded + stats.shaded);
        redrawn += stats.pictures;
        for (sum, d) in sums.iter_mut().zip([t1 - t0, t2 - t1, t3 - t2]) {
            *sum += d;
        }
        worst = worst.max(t3 - t0);
        let drawn: usize = list.layers.iter().map(|l| l.items()).sum();
        items = (items.0.max(drawn), items.1.min(drawn));
    }
    // Shots of a zoom: mid-pinch from the picture scaled, as drawn whole, and
    // once it settles (the picture drawn sharp again).
    let shot = |gpu: &mut Offscreen, d: &mut Desktop, what: &str| {
        let Some(dir) = &a.shots else { return };
        let mut pixels = Vec::new();
        gpu.render(&d.draw_list(), 1.0, WHITE, None, |row| pixels.extend_from_slice(row)).expect("draws");
        let img = compositor::headless::Image { width: a.w, height: a.h, pixels };
        img.save_png(&dir.join(format!("canvas-zoom{zoom}-{what}.png"))).expect("saves the shot");
    };
    if zooming && kept && mix == CanvasMix::MixedText {
        // From a settled picture, further in than the bench's small pinches, so
        // the scaling shows.
        d.tick(Instant::now() + ZOOM_SETTLES + Duration::from_millis(10));
        gpu.draw(&d.draw_list(), 1.0, WHITE, None).expect("draws");
        d.input(Input::Pinch { scale: 1.6 });
        shot(gpu, &mut d, "kept-mid-zoom");
        if a.shots.is_some() {
            let mut whole = Offscreen::new(a.w, a.h, wgpu::TextureFormat::Rgba8UnormSrgb).expect("a GPU");
            whole.set_keep_canvases(false);
            shot(&mut whole, &mut d, "whole");
        }
    }
    let settle = (zooming && kept).then(|| {
        d.tick(Instant::now() + ZOOM_SETTLES + Duration::from_millis(10));
        let t0 = Instant::now();
        let list = d.draw_list();
        let stats = gpu.draw(&list, 1.0, WHITE, None).expect("draws");
        let took = (t0.elapsed(), stats.pictures);
        if mix == CanvasMix::MixedText {
            shot(gpu, &mut d, "kept-settled");
        }
        took
    });
    CanvasTimes {
        means: sums.map(|s| s / a.frames as u32),
        worst,
        items: (items.1, items.0),
        quads: quads / a.frames,
        encode: encode / a.frames as u32,
        gpu: gpu_wait / a.frames as u32,
        texts: texts / a.frames,
        curves: curves / a.frames,
        shaded: shaded as f64 / a.frames as f64 / (a.w as f64 * a.h as f64),
        redrawn: redrawn / a.frames,
        settle,
    }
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
    if a.probe {
        probe(&mut gpu, &a);
        return;
    }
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
    // The screen tiled with shapes, filled and stroked: always curves.
    for cell in [96.0, 300.0] {
        for stroked in [false, true] {
            let kind = if stroked { "stroked" } else { "filled" };
            let t = time(&mut gpu, f, |_| shapes(&a, cell, stroked));
            row(&format!("shapes {cell:.0} px {kind}, still"), "curves", t, "");
            let zoom = |n: usize| cell * (0.9 + 0.2 * ((n as f32 * 0.21).sin() * 0.5 + 0.5));
            let t = time(&mut gpu, f, |n| shapes(&a, zoom(n), stroked));
            row(&format!("shapes {cell:.0} px {kind}, zooming"), "curves", t, "");
        }
    }

    // The title as a canvas zooms it: one size, through a transform. Curves only:
    // the atlas can't draw transformed text.
    gpu.set_curve_threshold(compositor::curves::THRESHOLD);
    let zoom = |n: usize| {
        let k = (n % 60) as f32 / 59.0;
        let k = 1.0 - (1.0 - 2.0 * k).abs();
        0.25 * (8.0f32 / 0.25).powf(k)
    };
    gpu.draw(&canvas_title(&a, 0.25, 0.0), 1.0, WHITE, None).expect("draws");
    let before = gpu.curve_cache().0;
    let t = time(&mut gpu, f, |n| canvas_title(&a, zoom(n), 0.0));
    let after = gpu.curve_cache().0;
    row(
        "canvas title, 25%-800%",
        "curves",
        t,
        &format!("{before} glyphs cached at 25%, {after} after the sweep"),
    );
    for angle in [0.0, 30.0, 90.0] {
        let t = time(&mut gpu, f, |_| canvas_title(&a, 1.0, angle));
        row(&format!("canvas title, turned {angle:.0}°"), "curves", t, "");
    }

    // A canvas of thousands of children, panned and zoomed through the desktop.
    // The first two rows are the scene as first measured (its labels draw
    // nothing: see `CanvasMix::Mixed`); the rest split it: the same grid all
    // rects, all labels, mixed with labels that draw, and at full size. These
    // draw the canvas whole every frame, as before its pixels were kept; rows
    // marked "kept" keep them (see `compositor::canvas_cache`), and "redrawn"
    // counts the items drawn into its picture a frame.
    println!(
        "\n{:<36} {:>9} {:>9} {:>9} {:>9}  {:<11} {:>6} {:>6} {:>6} {:>7} {:>9} {:>9} {:>8}",
        "canvas",
        "input",
        "list",
        "draw",
        "worst",
        "items drawn",
        "quads",
        "texts",
        "curves",
        "shaded",
        "encode",
        "gpu",
        "redrawn"
    );
    let variants = [
        (CanvasMix::Mixed, 0.5, "", false),
        (CanvasMix::Rects, 0.5, ", rects", false),
        (CanvasMix::Labels, 0.5, ", labels", false),
        (CanvasMix::MixedText, 0.5, ", text", false),
        (CanvasMix::Mixed, 1.0, ", zoom 1", false),
        (CanvasMix::MixedText, 1.0, ", text, zoom 1", false),
        (CanvasMix::Rects, 0.5, ", rects, kept", true),
        (CanvasMix::Labels, 0.5, ", labels, kept", true),
        (CanvasMix::MixedText, 0.5, ", text, kept", true),
        (CanvasMix::MixedText, 1.0, ", text, zoom 1, kept", true),
    ];
    for (mix, zoom, what, kept) in variants {
        for zooming in [false, true] {
            let t = canvas_frames(&mut gpu, &a, mix, zoom, zooming, kept);
            let [input, list, draw] = t.means;
            let name =
                format!("{CANVAS_CHILDREN} children{what}, {}", if zooming { "zooming" } else { "panning" });
            let items = format!("{}-{}", t.items.0, t.items.1);
            println!(
                "{name:<36} {:>9} {:>9} {:>9} {:>9}  {items:<11} {:>6} {:>6} {:>6} {:>6.2}x {:>9} {:>9} {:>8}",
                ms(input),
                ms(list),
                ms(draw),
                ms(t.worst),
                t.quads,
                t.texts,
                t.curves,
                t.shaded,
                ms(t.encode),
                ms(t.gpu),
                if kept { t.redrawn.to_string() } else { "-".into() }
            );
            if let Some((took, drawn)) = t.settle {
                let name = format!("{CANVAS_CHILDREN} children{what}, settle");
                // One frame: its whole time (input, list and drawing) under draw.
                println!(
                    "{name:<36} {:>9} {:>9} {:>9} {:>9}  {:<11} {:>62} {drawn:>8}",
                    "-",
                    "-",
                    ms(took),
                    "-",
                    "",
                    ""
                );
            }
        }
    }
    gpu.set_keep_canvases(true);
    println!("\n60 fps is 16.67 ms a frame.");
}

/// Where the curve shader's time goes: the same scenes drawn by curves with
/// parts of the shader left out, and with glyphs cut into more or fewer bands.
///
/// - **normal**: as drawn.
/// - **boxes only**: each glyph's box filled, no curves: what the quads cost.
/// - **both rays**: both rays at every pixel, as before the second was skipped
///   away from edges.
/// - **one ray**: only the horizontal ray: what the second ray costs.
/// - **bands ×N**: N times the usual bands each way (the square root of the
///   glyph's curve count): fewer curves a pixel tests, for more texture.
fn probe(gpu: &mut Offscreen, a: &Args) {
    let f = a.frames;
    println!(
        "{:<28} {:<14} {:>9} {:>9}  curves a band (mean, most)",
        "scene", "variant", "mean ms", "worst ms"
    );
    let variants: [(&str, u32, f32); 7] = [
        ("normal", 0, 1.0),
        ("boxes only", 1, 1.0),
        ("both rays", 3, 1.0),
        ("one ray", 2, 1.0),
        ("bands ×0.5", 0, 0.5),
        ("bands ×2", 0, 2.0),
        ("bands ×4", 0, 4.0),
    ];
    gpu.set_curve_threshold(0.0);
    type Scene<'a> = Box<dyn Fn() -> DrawList + 'a>;
    let scenes: [(&str, Scene); 6] = [
        ("title 300 px, still", Box::new(|| title(a, 300.0))),
        ("fill 48 px, still", Box::new(|| fill(a, 48.0))),
        ("fill 96 px, still", Box::new(|| fill(a, 96.0))),
        ("fill 300 px, still", Box::new(|| fill(a, 300.0))),
        ("shapes 96 px filled", Box::new(|| shapes(a, 96.0, false))),
        ("shapes 96 px stroked", Box::new(|| shapes(a, 96.0, true))),
    ];
    for (name, scene) in &scenes {
        for (variant, probe, bands) in variants {
            gpu.set_curve_probe(probe, bands);
            gpu.draw(&scene(), 1.0, WHITE, None).expect("draws");
            let (mean, most) = gpu.curve_band_stats();
            let t = time(gpu, f, |_| scene());
            // The band counts are glyphs': a path's bands don't change.
            let note = if name.starts_with("shapes") { String::new() } else { format!("{mean:.1}, {most}") };
            row_probe(name, variant, t, &note);
        }
    }
    gpu.set_curve_probe(0, 1.0);
    println!("\n60 fps is 16.67 ms a frame.");
}

fn row_probe(name: &str, variant: &str, (mean, worst): (Duration, Duration), note: &str) {
    println!("{name:<28} {variant:<14} {:>9} {:>9}  {note}", ms(mean), ms(worst));
}
