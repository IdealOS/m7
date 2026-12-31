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
//! `slug-bench --groups` times groups with effects instead (see
//! `compositor::groups`): faded, clipped, masked and blended.
//!
//! `slug-bench --pie` times the frames after a category of the Apps pie menu opens
//! instead, for categories of a few to many apps (`compositor::pie`), and what they
//! would take without parts of what it draws.
//!
//! `slug-bench --size 1280x720 --frames 30` changes the screen and how many
//! frames each row times.

use std::time::{Duration, Instant};

use compositor::desktop::{Call, Desktop, Out};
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
    /// Time groups with effects instead (`--groups`).
    groups: bool,
    /// Time the Apps pie menu opening a category instead (`--pie`).
    pie: bool,
    /// Save each canvas variant's first frame as a PNG here (`--shots DIR`).
    shots: Option<std::path::PathBuf>,
}

fn args() -> Args {
    let mut a = Args { w: 1920, h: 1080, frames: 60, probe: false, groups: false, pie: false, shots: None };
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
            "--groups" => a.groups = true,
            "--pie" => a.pie = true,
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
                // Each at its own place within a pixel, so no two are the same pixels.
                let within = |k: f32| (i as f32 * k).fract();
                let origin = (
                    (i % cols) as f32 * cell + cell * 0.05 + within(0.618),
                    (i / cols) as f32 * cell + cell * 0.05 + within(0.414),
                );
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
                    gradient: None,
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
    let app = Some(Sender::App { app: "org.moxon-os.slugbench".into(), conn: 1 });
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
}

/// Time the canvas scene: each frame a scroll (panning) or a pinch (zooming)
/// at the canvas's middle, then the draw list, then drawing it.
fn canvas_frames(gpu: &mut Offscreen, a: &Args, mix: CanvasMix, zoom: f32, zooming: bool) -> CanvasTimes {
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
    let (mut quads, mut texts, mut curves, mut shaded) = (0, 0, 0, 0u64);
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
        for (sum, d) in sums.iter_mut().zip([t1 - t0, t2 - t1, t3 - t2]) {
            *sum += d;
        }
        worst = worst.max(t3 - t0);
        let drawn: usize = list.layers.iter().map(|l| l.items()).sum();
        items = (items.0.max(drawn), items.1.min(drawn));
    }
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
fn time(
    gpu: &mut Offscreen,
    frames: usize,
    mut scene: impl FnMut(usize) -> DrawList,
) -> (Duration, Duration) {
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

/// A row of `scene` with its still curves' pixels kept, once they are: its worst
/// frame is one after that, and the note gives the worst while they were being kept.
fn row_kept(gpu: &mut Offscreen, a: &Args, name: &str, scene: &dyn Fn() -> DrawList) {
    gpu.set_still_curves(true);
    let first = time(gpu, 19, |_| scene()).1;
    let t = time(gpu, a.frames, |_| scene());
    let (bytes, cells) = gpu.still_curves();
    let note = format!("worst of the first 20: {}; {cells} kept, {} KB", ms(first), bytes / 1024);
    row(name, "kept", t, &note);
    gpu.set_still_curves(false);
}

/// Rows of `scene` zoomed in from half to twice its size and back, as a canvas
/// being pinched draws it: by curves, and from what's kept, scaled. The notes give
/// the frames after it stops: those drawing it sharp, and the one it settles in.
fn rows_zoomed(gpu: &mut Offscreen, a: &Args, name: &str, scene: &dyn Fn(f32) -> DrawList) {
    let zoom = |n: usize| 2f32.powf(-(n as f32 / a.frames as f32 * std::f32::consts::TAU).cos());
    let at = |k: f32, zooming: u32| {
        let mut l = scene(k);
        l.layers.iter_mut().for_each(|l| l.zooming = zooming);
        l
    };
    for (way, on) in [("curves", false), ("scaled", true)] {
        gpu.set_still_curves(on);
        // At rest first, long enough to be kept.
        time(gpu, 20, |_| at(zoom(0), 0));
        let t = time(gpu, a.frames, |n| at(zoom(n), 1));
        let stopped = zoom(a.frames + 5);
        let mut draw = |zooming| {
            let list = at(stopped, zooming);
            let started = Instant::now();
            let stats = gpu.draw(&list, 1.0, WHITE, None).expect("draws");
            (started.elapsed(), stats.soft)
        };
        let (mut sharpening, mut worst) = (0, std::time::Duration::ZERO);
        while on && sharpening < 200 {
            let (took, soft) = draw(2 + sharpening);
            (sharpening, worst) = (sharpening + 1, worst.max(took));
            if soft == 0 {
                break;
            }
        }
        let settles = ms(draw(0).0);
        let note = format!("sharp in {sharpening} frames, worst {}; settles in {settles}", ms(worst));
        row(name, way, t, &note);
    }
    gpu.set_still_curves(false);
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
    if a.groups {
        groups(&mut gpu, &a);
        return;
    }
    if a.pie {
        pie(&a);
        return;
    }
    println!("{:<28} {:<7} {:>9} {:>9}", "scene", "way", "mean ms", "worst ms");
    let f = a.frames;
    // Every row but "kept" draws its curves again each frame (`compositor::stills`).
    gpu.set_still_curves(false);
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
    gpu.set_curve_threshold(0.0);
    row_kept(&mut gpu, &a, "title 300 px, still", &|| title(&a, 300.0));

    // The screen full of text.
    for size in [48.0, 96.0, 300.0] {
        for (way, threshold) in ways {
            gpu.set_curve_threshold(threshold);
            row(&format!("fill {size:.0} px, still"), way, time(&mut gpu, f, |_| fill(&a, size)), "");
        }
        gpu.set_curve_threshold(0.0);
        row_kept(&mut gpu, &a, &format!("fill {size:.0} px, still"), &|| fill(&a, size));
        for (way, threshold) in ways {
            gpu.set_curve_threshold(threshold);
            let zoom = |n: usize| size * (0.9 + 0.2 * ((n as f32 * 0.21).sin() * 0.5 + 0.5));
            row(&format!("fill {size:.0} px, zooming"), way, time(&mut gpu, f, |n| fill(&a, zoom(n))), "");
        }
    }
    // The screen tiled with shapes, filled and stroked: always curves.
    // At 26 px, about 3,000 of them.
    for cell in [26.0, 96.0, 300.0] {
        for stroked in [false, true] {
            let kind = if stroked { "stroked" } else { "filled" };
            let t = time(&mut gpu, f, |_| shapes(&a, cell, stroked));
            row(&format!("shapes {cell:.0} px {kind}, still"), "curves", t, "");
            row_kept(&mut gpu, &a, &format!("shapes {cell:.0} px {kind}, still"), &|| {
                shapes(&a, cell, stroked)
            });
            let zoom = |n: usize| cell * (0.9 + 0.2 * ((n as f32 * 0.21).sin() * 0.5 + 0.5));
            for (way, on) in [("curves", false), ("kept", true)] {
                gpu.set_still_curves(on);
                let t = time(&mut gpu, f, |n| shapes(&a, zoom(n), stroked));
                row(&format!("shapes {cell:.0} px {kind}, zooming"), way, t, "");
            }
            gpu.set_still_curves(false);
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
        row_kept(&mut gpu, &a, &format!("canvas title, turned {angle:.0}°"), &|| {
            canvas_title(&a, 1.0, angle)
        });
    }

    rows_zoomed(&mut gpu, &a, "canvas title, pinched", &|k| canvas_title(&a, k, 0.0));
    for (cell, stroked) in [(26.0, false), (26.0, true), (96.0, false), (96.0, true)] {
        let kind = if stroked { "stroked" } else { "filled" };
        rows_zoomed(&mut gpu, &a, &format!("canvas {cell:.0} px {kind}, pinched"), &|k| {
            let mut l = shapes(&a, cell, stroked);
            let (cx, cy) = (a.w as f32 * 0.5, a.h as f32 * 0.5);
            let about = Affine::translate(-cx, -cy).then(&Affine::scale(k, k));
            l.layers[0].transform = Some(about.then(&Affine::translate(cx, cy)));
            l
        });
    }

    // As the desktop draws it.
    gpu.set_still_curves(true);

    // A canvas of thousands of children, panned and zoomed through the desktop.
    // The first two rows are the scene as first measured (its labels draw
    // nothing: see `CanvasMix::Mixed`); the rest split it: the same grid all
    // rects, all labels, mixed with labels that draw, and at full size.
    println!(
        "\n{:<36} {:>9} {:>9} {:>9} {:>9}  {:<11} {:>6} {:>6} {:>6} {:>7} {:>9} {:>9}",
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
        "gpu"
    );
    let variants = [
        (CanvasMix::Mixed, 0.5, ""),
        (CanvasMix::Rects, 0.5, ", rects"),
        (CanvasMix::Labels, 0.5, ", labels"),
        (CanvasMix::MixedText, 0.5, ", text"),
        (CanvasMix::Mixed, 1.0, ", zoom 1"),
        (CanvasMix::MixedText, 1.0, ", text, zoom 1"),
    ];
    for (mix, zoom, what) in variants {
        for zooming in [false, true] {
            let t = canvas_frames(&mut gpu, &a, mix, zoom, zooming);
            let [input, list, draw] = t.means;
            let name =
                format!("{CANVAS_CHILDREN} children{what}, {}", if zooming { "zooming" } else { "panning" });
            let items = format!("{}-{}", t.items.0, t.items.1);
            println!(
                "{name:<36} {:>9} {:>9} {:>9} {:>9}  {items:<11} {:>6} {:>6} {:>6} {:>6.2}x {:>9} {:>9}",
                ms(input),
                ms(list),
                ms(draw),
                ms(t.worst),
                t.quads,
                t.texts,
                t.curves,
                t.shaded,
                ms(t.encode),
                ms(t.gpu)
            );
        }
    }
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

/// What a group with effects costs: a white page with none and with four groups of
/// 480 by 270 px on it, each of two overlapping rects and a path, and a frame's time
/// over the same groups without effects, shared by the four.
///
/// - **still**: nothing changes, so their textures are kept and only put on the frame.
/// - **fading**: the opacity changes every frame: still only put on the frame.
/// - **changing**: a colour in each changes every frame, so its texture is drawn again.
fn groups(gpu: &mut Offscreen, a: &Args) {
    use compositor::scene::{ROOT, Scene};
    use protocol::{NodeId, NodeKind, SceneOp};
    const N: u64 = 4;
    let (gw, gh) = (480.0, 270.0);
    let build = |effect: &Value| {
        let mut s = Scene::new();
        let mut add = |parent: NodeId, id: NodeId, kind: NodeKind, props: Value| {
            let props = props.as_object().expect("props").clone();
            s.apply(SceneOp::Create { id, kind, props });
            s.apply(SceneOp::Insert { parent, child: id, index: usize::MAX });
        };
        // On a canvas, which is what a blend mixes within.
        add(ROOT, 1, NodeKind::Canvas, json!({"x": 0, "y": 0, "w": a.w, "h": a.h}));
        add(1, 2, NodeKind::Rect, json!({"x": 0, "y": 0, "w": a.w, "h": a.h, "color": "#ffffff"}));
        for n in 0..N {
            let id = 10 * (n + 1);
            let (x, y) = (40.0 + (n % 2) as f32 * 520.0, 40.0 + (n / 2) as f32 * 310.0);
            let mut p = json!({"x": x, "y": y, "w": gw, "h": gh});
            p.as_object_mut().expect("props").extend(effect.as_object().expect("effect").clone());
            add(1, id, NodeKind::Group, p);
            if effect.get("mask").is_some() {
                let mask = json!({"x": 0, "y": 0, "w": gw, "h": gh, "color": "#ffffff",
                    "gradient": ["#ffffff", "#000000"]});
                add(id, id + 1, NodeKind::Rect, mask);
            }
            add(id, id + 2, NodeKind::Rect, json!({"x": 0, "y": 0, "w": 300, "h": 180, "color": "#dc2626"}));
            add(
                id,
                id + 3,
                NodeKind::Rect,
                json!({"x": 180, "y": 90, "w": 300, "h": 180, "color": "#2563eb"}),
            );
            let leaf = json!({"x": 140, "y": 40, "w": 200, "h": 200, "d": SHAPES[2].0,
                "view_box": [0, 0, 100, 100], "fill": "#16a34a"});
            add(id, id + 4, NodeKind::Path, leaf);
        }
        s
    };
    let leaf = "M0 135 Q0 0 240 0 Q480 0 480 135 Q480 270 240 270 Q0 270 0 135 Z";
    let effects = [
        ("no effect", json!({})),
        ("opacity", json!({"opacity": 0.6})),
        ("clip path", json!({"clip_path": leaf})),
        ("mask, luminance", json!({"mask": "luminance"})),
        ("blend, multiply", json!({"blend": "multiply"})),
    ];
    println!(
        "{:<18} {:<9} {:>9} {:>9} {:>12} {:>9} {:>7}",
        "4 groups 480x270", "", "mean ms", "worst ms", "each adds ms", "textures", "drawn"
    );
    let mut plain = [Duration::ZERO; 3];
    for (name, effect) in &effects {
        for (k, how) in ["still", "fading", "changing"].into_iter().enumerate() {
            if how == "fading" && *name != "opacity" {
                continue;
            }
            let mut s = build(effect);
            let mut step = |n: usize| {
                for g in 0..N {
                    let (id, p) = match how {
                        "fading" => (10 * (g + 1), json!({"opacity": 0.3 + 0.01 * (n % 60) as f32})),
                        "changing" => (10 * (g + 1) + 2, json!({"color": format!("#dc26{:02x}", n % 60)})),
                        _ => continue,
                    };
                    s.apply(SceneOp::Set { id, props: p.as_object().expect("props").clone() });
                }
                s.draw_list()
            };
            gpu.draw(&step(0), 1.0, WHITE, None).expect("draws");
            let (mean, worst) = time(gpu, a.frames, |n| step(n + 1));
            if *name == "no effect" {
                (plain[k], plain[1]) = (mean, if k == 0 { mean } else { plain[1] });
            }
            let adds = (mean.as_secs_f64() - plain[k].as_secs_f64()) * 1000.0 / N as f64;
            let (bytes, drawn) = gpu.groups();
            println!(
                "{name:<18} {how:<9} {:>9} {:>9} {adds:>12.2} {:>6} KB {drawn:>7}",
                ms(mean),
                ms(worst),
                bytes / 1024
            );
        }
    }
    println!("\n60 fps is 16.67 ms a frame.");
}

/// A desktop with the Apps pie menu open in the middle, and the pointer on it but
/// on no slice: a category of `n` apps, two more, and what the menu always has.
fn pie_desktop(a: &Args, n: usize) -> (Desktop, (f32, f32)) {
    let (w, h) = (a.w as f32, a.h as f32);
    let mut d = Desktop::with_fonts(w, h, compositor::fonts::ui_only());
    d.scene.apply_all(compositor::demo::build(w, h, 0));
    d.set_screen(w, h);
    d.call(Call::PieMenu { on: true });
    let app = |category: &str, i: usize| {
        let id = format!("org.example.{category}{i}");
        let name = format!("{} {i}", ["Cards", "Voice Lab", "Mahjong", "Activity Monitor"][i % 4]);
        json!({"id": id, "type": "App", "created": 1, "updated": 1,
            "data": {"id": id, "name": name, "category": category}})
    };
    let docs: Vec<Value> =
        (0..n).map(|i| app("Games", i)).chain([app("System", 0), app("Utilities", 1)]).collect();
    let at = (w * 0.5, h * 0.5);
    let mut out = d.input(Input::MotionTo { x: at.0, y: at.1 }).1;
    out.extend(d.input(Input::Secondary { pressed: true }).1);
    out.extend(d.input(Input::Secondary { pressed: false }).1);
    let token = out
        .iter()
        .find_map(|o| match o {
            Out::Request { token, .. } => Some(*token),
            _ => None,
        })
        .expect("asks db for the apps");
    d.call(Call::Reply { token, result: Ok(json!({ "docs": docs })) });
    (d, at)
}

/// Time the frames that open a category's ring: the first, the second (which may
/// keep what the first drew: `compositor::stills`), the rest of the fade and
/// after it.
fn pie(a: &Args) {
    println!("{:<10} {:<22} {:>9} {:>9} {:>9}", "apps", "drawn", "1st ms", "2nd ms", "then ms");
    for n in [8, 14, 25] {
        for (name, keep) in [
            ("everything", (|_| true) as fn(&PathItem) -> bool),
            ("no path shadows", |p| !matches!(p.paint, Paint::Spread { .. })),
            ("no paths", |_| false),
        ] {
            // The middle one of a few, as opening it is only a frame or two.
            let (mut firsts, mut seconds, mut rests) = (Vec::new(), Vec::new(), Vec::new());
            for run in 0..3 {
                // A new renderer, so nothing's kept from the time before.
                let mut gpu = Offscreen::new(a.w, a.h, wgpu::TextureFormat::Rgba8UnormSrgb).expect("a GPU");
                let (mut d, at) = pie_desktop(a, n);
                let mut frame = |d: &mut Desktop, shot: Option<std::path::PathBuf>| {
                    d.tick(Instant::now());
                    let t = Instant::now();
                    let mut list = d.draw_list();
                    for l in &mut list.layers {
                        l.paths.retain(keep);
                    }
                    gpu.draw(&list, 1.0, WHITE, None).expect("draws");
                    let took = t.elapsed();
                    if let Some(path) = shot {
                        let img = compositor::headless::render(&list, a.w, a.h, 1.0).expect("renders");
                        img.save_png(&path).expect("saves the shot");
                    }
                    took
                };
                // The first ring, settled: the pointer's in the hole.
                let end = Instant::now() + Duration::from_millis(300);
                while Instant::now() < end {
                    frame(&mut d, None);
                }
                // The first slice is Games, straight up.
                d.input(Input::MotionTo { x: at.0, y: at.1 - 50.0 });
                let first = frame(&mut d, None);
                let second = frame(&mut d, None);
                let rest: Vec<Duration> = (0..a.frames).map(|_| frame(&mut d, None)).collect();
                if let (Some(dir), "everything", 0) = (&a.shots, name, run) {
                    frame(&mut d, Some(dir.join(format!("pie-{n}.png"))));
                }
                firsts.push(first);
                seconds.push(second);
                rests.push(rest.iter().sum::<Duration>() / rest.len().max(1) as u32);
            }
            let middle = |mut v: Vec<Duration>| {
                v.sort();
                ms(v[v.len() / 2])
            };
            println!("{n:<10} {name:<22} {:>9} {:>9} {:>9}", middle(firsts), middle(seconds), middle(rests));
        }
    }
}

fn row_probe(name: &str, variant: &str, (mean, worst): (Duration, Duration), note: &str) {
    println!("{name:<28} {variant:<14} {:>9} {:>9}  {note}", ms(mean), ms(worst));
}
