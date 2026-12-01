//! What dragging costs per frame: moving an app window full of text by its title bar,
//! and resizing it by its corner, so the text reflows, in front of demo windows. Run
//! with `make drag-bench`; `make drag-bench ARGS="--size 3440x1440 --windows 20"`
//! matches the Pi 4's test monitor and `kms-probe --windows 20`.
//!
//! Each frame is one step of the pointer, then what the KMS backend does with it:
//! the desktop handling the motion and laying out, the draw list, region damage
//! (over three scanout buffers, as direct scanout has; `--buffers 1` for the copy
//! path), and the GPU drawing only the damage, waited on. There's no readback, so the
//! times compare with the KMS backend's frame times. The pointer moves about 10
//! pixels a frame, a brisk drag at 60 fps.
//!
//! This times the work, not the display: refresh pacing, input latency and where the
//! cursor is are in the KMS backend's `drag (…)` log lines.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use compositor::damage::DamageTracker;
use compositor::desktop::{Call, Desktop, Out};
use compositor::headless::Offscreen;
use compositor::input::Input;
use compositor::scene::Rgba;
use compositor::stats::percentile;
use protocol::{NodeKind, Sender};
use serde_json::{Value, json};

struct Args {
    w: f32,
    h: f32,
    windows: usize,
    frames: usize,
    buffers: usize,
}

fn usage(why: &str) -> ! {
    eprintln!("drag-bench: {why}");
    eprintln!("usage: drag-bench [--size WxH] [--windows N] [--frames N] [--buffers N]");
    std::process::exit(2)
}

fn args() -> Args {
    let mut a = Args { w: 1920.0, h: 1080.0, windows: 12, frames: 240, buffers: 3 };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().unwrap_or_else(|| usage(&format!("{flag} needs a value")));
        match flag.as_str() {
            "--size" => {
                let v = value();
                let (w, h) = v.split_once('x').unwrap_or_else(|| usage("--size is WxH"));
                a.w = w.parse().unwrap_or_else(|_| usage("bad --size"));
                a.h = h.parse().unwrap_or_else(|_| usage("bad --size"));
            }
            "--windows" => a.windows = value().parse().unwrap_or_else(|_| usage("bad --windows")),
            "--frames" => a.frames = value().parse().unwrap_or_else(|_| usage("bad --frames")),
            "--buffers" => a.buffers = value().parse().unwrap_or_else(|_| usage("bad --buffers")),
            _ => usage(&format!("unknown {flag}")),
        }
    }
    if a.frames == 0 || a.buffers == 0 {
        usage("--frames and --buffers are at least 1");
    }
    a
}

/// About `bytes` of prose in paragraphs, for the window's text to reflow.
fn prose(bytes: usize) -> String {
    const WORDS: &[&str] = &[
        "the",
        "light",
        "over",
        "harbour",
        "was",
        "thin",
        "and",
        "grey",
        "when",
        "she",
        "walked",
        "down",
        "to",
        "boats",
        "a",
        "gull",
        "cried",
        "somewhere",
        "beyond",
        "breakwater",
        "nobody",
        "answered",
    ];
    let mut s = String::new();
    let mut i = 0usize;
    while s.len() < bytes {
        for _ in 0..60 {
            s.push_str(WORDS[i * 7 % WORDS.len()]);
            s.push(' ');
            i += 1;
        }
        s.push_str("\n\n");
    }
    s
}

/// A desktop of demo windows with one app window in front, holding a text area that
/// fills it. Returns the desktop and the app window.
fn desktop(a: &Args) -> (Desktop, u64) {
    let mut d = Desktop::with_fonts(a.w, a.h, compositor::fonts::ui_only());
    d.scene.apply_all(compositor::demo::build(a.w, a.h, a.windows));
    d.set_screen(a.w, a.h);
    let app = Some(Sender::App { app: "org.idealos.bench".into(), conn: 1 });
    let out = d.call(Call::Request {
        id: 1,
        from: app.clone(),
        method: "open_window".into(),
        params: json!({"title": "Bench", "width": 900, "height": 600}),
        stream: true,
    });
    let window = out
        .iter()
        .find_map(|o| match o {
            Out::Part { data, .. } => data.get("window").and_then(Value::as_u64),
            _ => None,
        })
        .expect("a window");
    // A stack at the top of a window fills it (see `layout`), and the text area
    // fills the stack, as an app's window is built.
    let ops = json!([
        {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 8}},
        {"op": "create", "id": 3, "type": "text_area", "props": {"value": prose(6_000), "w": "fill", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0}
    ]);
    d.call(Call::Request {
        id: 2,
        from: app,
        method: "commit".into(),
        params: json!({"window": window, "ops": ops}),
        stream: false,
    });
    d.relayout();
    (d, window)
}

/// One frame's parts, in milliseconds, and how much of the screen it redrew.
#[derive(Default, Clone, Copy)]
struct Frame {
    desktop: f64,
    draw_list: f64,
    damage: f64,
    encode: f64,
    gpu: f64,
    /// The fraction of the screen redrawn: 1 for a full redraw.
    area: f64,
    skipped: bool,
}

impl Frame {
    fn total(&self) -> f64 {
        self.desktop + self.draw_list + self.damage + self.encode + self.gpu
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// A desktop being dragged on, with the KMS backend's damage tracking and buffers.
struct Run<'a> {
    d: Desktop,
    gpu: &'a mut Option<Offscreen>,
    damage: DamageTracker,
    buffers: usize,
    buffer: usize,
    screen: (f32, f32),
}

impl<'a> Run<'a> {
    fn new(d: Desktop, gpu: &'a mut Option<Offscreen>, a: &Args) -> Run<'a> {
        let mut run = Run {
            d,
            gpu,
            damage: DamageTracker::new(a.buffers),
            buffers: a.buffers,
            buffer: 0,
            screen: (a.w, a.h),
        };
        // Fill every buffer, so measured frames are partial ones.
        for _ in 0..a.buffers {
            run.d.scene.apply(compositor::demo::hud("warming up"));
            run.frame(None);
        }
        run
    }

    /// Apply `input` (if any) and draw the frame, as the KMS loop does.
    fn frame(&mut self, input: Option<Input>) -> Frame {
        let mut f = Frame::default();
        let started = Instant::now();
        if let Some(input) = input {
            self.d.input(input);
        }
        self.d.tick(Instant::now());
        self.d.relayout();
        f.desktop = ms(started.elapsed());
        let started = Instant::now();
        let list = self.d.draw_list();
        f.draw_list = ms(started.elapsed());
        let started = Instant::now();
        let changed = self.damage.next_frame(&list, self.screen);
        if changed.as_ref().is_some_and(Vec::is_empty) {
            f.damage = ms(started.elapsed());
            f.skipped = true;
            return f;
        }
        let region = self.damage.region_for(self.buffer, self.screen);
        f.damage = ms(started.elapsed());
        let screen_area = f64::from(self.screen.0 * self.screen.1);
        f.area = region.as_ref().map_or(1.0, |rects| {
            rects.iter().map(|r| f64::from(r.w * r.h)).sum::<f64>().min(screen_area) / screen_area
        });
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.draw(&list, 1.0, Rgba::BLACK, region.as_deref()).expect("draws");
            f.encode = ms(gpu.timing.encode);
            f.gpu = ms(gpu.timing.gpu);
        }
        self.damage.drew(self.buffer);
        self.buffer = (self.buffer + 1) % self.buffers;
        self.d.scene.clear_dirty();
        f
    }
}

/// Print one scenario's line: median and 99th percentile of each part.
fn report(name: &str, frames: &[Frame]) {
    let drawn: Vec<Frame> = frames.iter().copied().filter(|f| !f.skipped).collect();
    let col = |get: fn(&Frame) -> f64| {
        let v: Vec<f64> = drawn.iter().map(get).collect();
        format!("{:>6.2} {:>6.2}", percentile(&v, 0.5), percentile(&v, 0.99))
    };
    let totals: Vec<f64> = drawn.iter().map(Frame::total).collect();
    let area = drawn.iter().map(|f| f.area).sum::<f64>() / drawn.len().max(1) as f64;
    let full = drawn.iter().filter(|f| f.area >= 1.0).count();
    println!(
        "{name:<8} {:>5}  {}  {}  {}  {}  {}  {}  {:>6.2}  {:>5.0}%  {:>4}",
        drawn.len(),
        col(|f| f.desktop),
        col(|f| f.draw_list),
        col(|f| f.damage),
        col(|f| f.encode),
        col(|f| f.gpu),
        col(Frame::total),
        percentile(&totals, 1.0),
        area * 100.0,
        full,
    );
}

fn main() {
    let a = args();
    let mut gpu = match Offscreen::new(a.w as u32, a.h as u32, wgpu::TextureFormat::Rgba8UnormSrgb) {
        Ok(o) => {
            println!("renderer: {} ({:?})", o.adapter.name, o.adapter.backend);
            Some(o)
        }
        Err(e) => {
            println!("renderer: none ({e}); timing the desktop only");
            None
        }
    };
    println!(
        "screen {}x{}, {} demo windows, {} frames, {} buffers",
        a.w, a.h, a.windows, a.frames, a.buffers
    );
    println!(
        "{:<8} {:>5}  {:>13}  {:>13}  {:>13}  {:>13}  {:>13}  {:>13}  {:>6}  {:>6}  {:>4}",
        "drag", "drawn", "desktop", "draw list", "damage", "encode", "gpu", "frame", "max", "redrew", "full"
    );

    // Move: grab the title bar, bring the window to the middle, then trace a figure
    // eight around it.
    let (d, window) = desktop(&a);
    let frame = d.apps.frame_of(window).expect("the window's frame");
    let f = d.scene.local_rect(frame).expect("on screen");
    let grab = (f.x + 120.0, f.y + 18.0);
    let mut run = Run::new(d, &mut gpu, &a);
    run.frame(Some(Input::MotionTo { x: grab.0, y: grab.1 }));
    run.frame(Some(Input::Button { pressed: true }));
    assert_eq!(run.d.holding(), Some("move"), "the press grabbed the title bar");
    let centre = (a.w / 2.0, a.h / 3.0);
    run.frame(Some(Input::MotionTo { x: centre.0, y: centre.1 }));
    let (rx, ry) = (a.w * 0.2, a.h * 0.15);
    let frames: Vec<Frame> = (1..=a.frames)
        .map(|i| {
            let t = i as f32 / a.frames as f32 * TAU;
            run.frame(Some(Input::MotionTo {
                x: centre.0 + rx * t.sin(),
                y: centre.1 + ry * (2.0 * t).sin(),
            }))
        })
        .collect();
    let moved = run.d.scene.local_rect(frame).expect("on screen");
    assert!((moved.x - (centre.0 - 120.0)).abs() < 1.0, "the window followed the pointer to {moved:?}");
    run.frame(Some(Input::Button { pressed: false }));
    report("move", &frames);

    // Resize: hold the bottom right corner and swing it out and back, twice.
    let (d, window) = desktop(&a);
    let frame = d.apps.frame_of(window).expect("the window's frame");
    let f = d.scene.local_rect(frame).expect("on screen");
    let corner = (f.x + f.w - 2.0, f.y + f.h - 2.0);
    let size = d.apps.size_of(window).expect("a size");
    let mut run = Run::new(d, &mut gpu, &a);
    run.frame(Some(Input::MotionTo { x: corner.0, y: corner.1 }));
    run.frame(Some(Input::Button { pressed: true }));
    assert_eq!(run.d.holding(), Some("resize"), "the press grabbed the corner");
    let text_width = |d: &Desktop| {
        let area = d.scene.ids().find(|&id| d.scene.node(id).is_some_and(|n| n.kind == NodeKind::TextArea));
        d.scene.screen_rects()[&area.expect("the text area")].0.w
    };
    let before = text_width(&run.d);
    let mut narrowest = before;
    let frames: Vec<Frame> = (1..=a.frames)
        .map(|i| {
            let s = (i as f32 / a.frames as f32 * 2.0 * TAU).sin();
            let f = run.frame(Some(Input::MotionTo { x: corner.0 - 300.0 * s, y: corner.1 - 200.0 * s }));
            narrowest = narrowest.min(text_width(&run.d));
            f
        })
        .collect();
    assert!(
        (before - narrowest - 300.0).abs() < 2.0,
        "the text reflowed to the window: {before} -> {narrowest}"
    );
    let end = run.d.apps.size_of(window).expect("a size");
    assert!(
        end.0.abs_diff(size.0) <= 1 && end.1.abs_diff(size.1) <= 1,
        "two whole swings end at the start: {end:?}"
    );
    run.frame(Some(Input::Button { pressed: false }));
    report("resize", &frames);

    println!(
        "(milliseconds, median and 99th percentile; redrew: mean share of the screen redrawn; full: full redraws)"
    );
}
