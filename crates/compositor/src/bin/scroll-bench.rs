//! What scrolling a window that fills the screen costs, drawn whole each step and
//! with what scrolls on a display plane (see `compositor::scroll_plane`, #1240).
//! Run with `make scroll-bench`; on the Pi 4 under an exclusive lease:
//! `tools/pi-bench scroll-bench HOST --size 3440x1440`.
//!
//! - **tiles**: Photos' grid with no photos in it: rounded tiles and a label each.
//! - **list**: a striped list of 28 px rows, five labels in each, one hovered.
//! - **page**: paragraphs of text, a heading now and then.
//!
//! Each step is a wheel notch (48 px): the input, the draw list, and drawing it.
//! It needs no display: the plane's picture and the frame's damage are drawn as
//! the KMS backend does, three buffers in turn, each part into a target of its own
//! size, as the aliases it draws through are. What moving the plane costs (a
//! commit) isn't in it. Steps that drew a new picture are timed apart, and so is
//! getting the next one ready, which is done once a step is on its way (`after`).
//!
//! `--late-rows` has the app make and drop a list's rows in a frame of their own, after
//! the step's, as it does on a real desktop: it hears of the step first (#1306). Then
//! it says what those frames cost, and how many drew anything.
//!
//! `--shots DIR` saves each scene's last frame as it's drawn whole.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use compositor::alias::{self, PxRect};
use compositor::canvas_plane::{self, Lift, Picture, Plan};
use compositor::damage::DamageTracker;
use compositor::desktop::{Call, Desktop, Out};
use compositor::headless::Offscreen;
use compositor::input::Input;
use compositor::pictures::{Buffers, Choice, choose, next};
use compositor::render::{Alias, scissor};
use compositor::scene::{DrawList, Rgba};
use compositor::scroll_plane;
use protocol::Sender;
use serde_json::{Value, json};

/// A wheel notch, as the KMS backend scrolls one.
const NOTCH: f32 = 48.0;
/// As many buffers as the KMS backend draws the frame, and a picture, into.
const BUFFERS: usize = 3;
/// How much taller than its view a picture is (the KMS backend's `SCROLL_AHEAD`).
const AHEAD: f32 = 1.6;

fn main() {
    let (mut size, mut frames, mut shots) = ((3440u32, 1440u32), 60usize, None::<std::path::PathBuf>);
    let mut late = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("{a} needs a value"));
        match a.as_str() {
            "--size" => {
                let v = value();
                let (w, h) = v.split_once('x').expect("--size WxH");
                size = (w.parse().expect("width"), h.parse().expect("height"));
            }
            "--frames" => frames = value().parse().expect("--frames N"),
            "--late-rows" => late = true,
            "--shots" => shots = Some(value().into()),
            other => panic!("unknown argument {other}"),
        }
    }
    println!("scrolling {}x{}, {frames} notches of {NOTCH} px; ms", size.0, size.1);
    println!(
        "{:<7} {:<6} {:>6} {:>6} {:>6} {:>6} {:>7} {:>7} {:>8} {:>6} {:>6}  new pictures",
        "scene", "way", "mean", "p90", "worst", "list", "encode", "gpu", "redrawn", "after", "worst"
    );
    for scene in [Scene::Tiles, Scene::List, Scene::Page] {
        for plane in [false, true] {
            let name = scene.name();
            let mut d = desktop(size, scene);
            d.desktop.scene.set_scroll_plane(plane);
            let mut s = Screen::new(size);
            // Fonts loaded, text shaped, pictures made, as on a desktop in use.
            for _ in 0..6 {
                d.scroll();
                s.frame(&mut d.desktop, plane);
            }
            // The title bar's fade as the window came to the front is over.
            std::thread::sleep(Duration::from_millis(500));
            d.scroll();
            s.frame(&mut d.desktop, plane);
            d.late = late;
            let (mut steps, mut rows) = (Vec::new(), Vec::new());
            for _ in 0..frames {
                d.scroll();
                steps.push(s.frame(&mut d.desktop, plane));
                if late && d.make_rows() {
                    rows.push(s.frame(&mut d.desktop, plane));
                }
            }
            let fresh: Vec<f64> = steps.iter().filter(|s| s.fresh).map(|s| s.total).collect();
            let kept: Vec<&Step> = steps.iter().filter(|s| !s.fresh).collect();
            let mean = |f: fn(&Step) -> f64| kept.iter().map(|s| f(s)).sum::<f64>() / kept.len() as f64;
            let mut totals: Vec<f64> = kept.iter().map(|s| s.total).collect();
            totals.sort_by(f64::total_cmp);
            println!(
                "{name:<7} {:<6} {:>6.2} {:>6.2} {:>6.2} {:>6.2} {:>7.2} {:>7.2} {:>7.1}% {:>6.2} {:>6.2}  {}",
                if plane { "plane" } else { "whole" },
                mean(|s| s.total),
                totals[totals.len() * 9 / 10],
                totals[totals.len() - 1],
                mean(|s| s.list),
                mean(|s| s.encode),
                mean(|s| s.gpu),
                mean(|s| s.area) * 100.0 / (f64::from(size.0) * f64::from(size.1)),
                mean(|s| s.ready),
                kept.iter().map(|s| s.ready).fold(0.0, f64::max),
                if fresh.is_empty() {
                    String::new()
                } else {
                    format!("{}, mean {:.1}", fresh.len(), fresh.iter().sum::<f64>() / fresh.len() as f64)
                }
            );
            if !rows.is_empty() {
                let n = rows.len() as f64;
                println!(
                    "{:<14} {:>6.2} mean of {} frames for rows out of sight, {} drew something, {:.1}% redrawn",
                    "",
                    rows.iter().map(|s| s.total).sum::<f64>() / n,
                    rows.len(),
                    rows.iter().filter(|s| s.area > 0.0).count(),
                    rows.iter().map(|s| s.area).sum::<f64>() / n * 100.0
                        / (f64::from(size.0) * f64::from(size.1)),
                );
            }
            if let (Some(dir), false) = (&shots, plane) {
                let image = compositor::headless::render(&d.desktop.draw_list(), size.0, size.1, 1.0)
                    .expect("renders");
                image.save_png(&dir.join(format!("scroll-{name}.png"))).expect("saves");
            }
        }
    }
}

/// What a step cost, ms, and the pixels drawn.
struct Step {
    total: f64,
    list: f64,
    encode: f64,
    gpu: f64,
    area: f64,
    fresh: bool,
    /// Getting the next picture ready, after the step.
    ready: f64,
}

/// The display's buffers and the plane's, as far as drawing into them goes.
struct Screen {
    size: (u32, u32),
    target: Offscreen,
    damage: DamageTracker,
    pictures: [Option<Picture>; BUFFERS],
    at: usize,
    /// The picture on screen, and the part of it shown.
    on: Option<(usize, PxRect)>,
    /// How far down it was scrolled.
    was: f32,
    /// Targets as big as each part drawn, made once.
    parts: HashMap<(usize, u32, u32), wgpu::TextureView>,
}

impl Screen {
    fn new(size: (u32, u32)) -> Screen {
        Screen {
            size,
            target: Offscreen::new(size.0, size.1, wgpu::TextureFormat::Bgra8UnormSrgb).expect("a GPU"),
            damage: DamageTracker::new(BUFFERS),
            pictures: [None, None, None],
            at: 0,
            on: None,
            was: 0.0,
            parts: HashMap::new(),
        }
    }

    /// Draw `list`'s `parts` of a target `size` big, each into one of its own size.
    /// Returns its encode and GPU times.
    fn draw(
        &mut self,
        list: &DrawList,
        clear: Rgba,
        size: (u32, u32),
        parts: &[PxRect],
        made: &mut Duration,
    ) -> (f64, f64) {
        let started = Instant::now();
        for (i, r) in parts.iter().enumerate() {
            let device = self.target.device();
            self.parts.entry((i, r[2], r[3])).or_insert_with(|| {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("a part"),
                    size: wgpu::Extent3d { width: r[2], height: r[3], depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Bgra8UnormSrgb,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                });
                texture.create_view(&wgpu::TextureViewDescriptor::default())
            });
        }
        // The display's aliases are made once too; not part of a step.
        *made += started.elapsed();
        let through: Vec<Alias> = parts
            .iter()
            .enumerate()
            .map(|(i, &rect)| Alias { rect, view: &self.parts[&(i, rect[2], rect[3])] })
            .collect();
        self.target.render_aside_aliased(&through, size, list, 1.0, clear).expect("draws");
        let t = self.target.aside_timing;
        (ms(t.encode), ms(t.gpu))
    }

    /// Draw the desktop's next frame, on the plane if `plane`.
    fn frame(&mut self, d: &mut Desktop, plane: bool) -> Step {
        let started = Instant::now();
        let mut made = Duration::ZERO;
        let list = d.draw_list();
        let listed = ms(started.elapsed());
        let (mut encode, mut gpu, mut area, mut fresh_one) = (0.0, 0.0, 0.0, false);
        self.at = (self.at + 1) % BUFFERS;
        let (mut cover, mut scrolling) = (None, None);
        if plane {
            let (node, why) = d.scene.scrolled().expect("scrolled");
            let lift = scroll_plane::lift(&list, node).unwrap_or_else(|w| panic!("{:?}", w.or(why)));
            let tall = |v: f32| ((v * AHEAD) as u32).next_multiple_of(64);
            let size = ((lift.inner.w as u32).next_multiple_of(64), tall(lift.inner.h));
            // As the KMS backend chooses (every commit here flips before the next).
            let (i, plan) = match self.with_buffers(size, |b| choose(b, &lift, 1.0)) {
                Choice::Show(i) => (i, None),
                Choice::Draw(i, plan) => (i, Some(plan)),
                Choice::Fallback => panic!("a scroll view never zooms out"),
            };
            if let Some(plan) = &plan {
                let (e, g, a) = self.picture(i, plan, &lift, size, &mut made);
                (encode, gpu, area) = (encode + e, gpu + g, area + a);
                fresh_one = matches!(plan, Plan::Draw { fresh: true, .. });
            }
            let (src, _) = canvas_plane::show(self.pictures[i].as_ref().expect("drawn"), &lift, 1.0);
            self.on = Some((i, src.map(|v| v as u32)));
            cover = Some(lift.inner);
            scrolling = Some((lift, size));
        }
        let screen = (self.size.0 as f32, self.size.1 as f32);
        let damage = self.damage.next_frame_under(&list, screen, cover);
        if damage.is_none_or(|r| !r.is_empty()) {
            let region = self.damage.region_for(self.at, screen);
            let parts = region.and_then(|rects| {
                let px: Vec<PxRect> = rects.iter().filter_map(|r| scissor(*r, 1.0, self.size)).collect();
                alias::plan(&px, self.size)
            });
            let parts = parts.unwrap_or(vec![[0, 0, self.size.0, self.size.1]]);
            let (e, g) = self.draw(&list, Rgba::BLACK, self.size, &parts, &mut made);
            (encode, gpu, area) = (encode + e, gpu + g, area + area_of(&parts));
            self.damage.drew(self.at);
        }
        let total = ms(started.elapsed().saturating_sub(made));
        // Then, with the step on its way to the screen, a piece of the next picture.
        let (started, mut made, mut ready) = (Instant::now(), Duration::ZERO, 0.0);
        if let Some((lift, size)) = scrolling {
            let y = lift.shown().y;
            let moved = y - std::mem::replace(&mut self.was, y);
            if let Some((i, plan)) = self.with_buffers(size, |b| next(b, &lift, moved)) {
                self.picture(i, &plan, &lift, size, &mut made);
            }
            ready = ms(started.elapsed().saturating_sub(made));
        }
        Step { total, list: listed, encode, gpu, area, fresh: fresh_one, ready }
    }

    /// Ask `f` about the buffers, none waiting for a flip.
    fn with_buffers<T>(&self, size: (u32, u32), f: impl FnOnce(&Buffers) -> T) -> T {
        let pictures: Vec<Option<&Picture>> = self.pictures.iter().map(Option::as_ref).collect();
        let showing = self.on.map(|(i, _)| i);
        let free: Vec<usize> = (0..BUFFERS).filter(|&i| Some(i) != showing).collect();
        let seen: Vec<PxRect> = self.on.iter().map(|&(_, r)| r).collect();
        f(&Buffers { pictures: &pictures, showing, free: &free, seen: &seen, aliased: true, size })
    }

    /// Draw `plan` into buffer `i`: the encode and GPU times, and the pixels drawn.
    fn picture(
        &mut self,
        i: usize,
        plan: &Plan,
        lift: &Lift,
        size: (u32, u32),
        made: &mut Duration,
    ) -> (f64, f64, f64) {
        let Plan::Draw { origin, zoom, fresh, rects, .. } = plan else { panic!("{plan:?}") };
        let old = self.pictures[i].take();
        let into = match &old {
            Some(p) if !fresh => p.clone(),
            _ => Picture::blank(lift, size, *origin, *zoom),
        };
        let (part, parts) = into.drawing(&lift.layers, rects, true);
        let parts = parts.unwrap_or(vec![[0, 0, size.0, size.1]]);
        let (mut encode, mut gpu) = (0.0, 0.0);
        if !parts.is_empty() {
            (encode, gpu) = self.draw(&part, lift.fill, size, &parts, made);
        }
        self.pictures[i] = canvas_plane::drawn(old, plan, lift, size);
        (encode, gpu, area_of(&parts))
    }
}

fn area_of(parts: &[PxRect]) -> f64 {
    parts.iter().map(|r| f64::from(r[2]) * f64::from(r[3])).sum()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[derive(Clone, Copy, PartialEq)]
enum Scene {
    Tiles,
    List,
    Page,
}

impl Scene {
    fn name(self) -> &'static str {
        match self {
            Scene::Tiles => "tiles",
            Scene::List => "list",
            Scene::Page => "page",
        }
    }

    /// How tall a virtual list's rows are.
    fn row_height(self) -> f32 {
        if self == Scene::Tiles { 240.0 } else { 28.0 }
    }
}

/// A desktop with one window filling the screen, and its app: it makes a list's
/// rows as they come near, three past each end, as the SDK does.
struct App {
    desktop: Desktop,
    window: u64,
    scene: Scene,
    size: (u32, u32),
    scrolled: f32,
    /// The rows made: from, to.
    rows: (u64, u64),
    /// Scrolling leaves making rows for later.
    late: bool,
}

fn sender() -> Option<Sender> {
    Some(Sender::App { app: "org.moxon-os.scrollbench".into(), conn: 1 })
}

fn desktop((w, h): (u32, u32), scene: Scene) -> App {
    let (sw, sh) = (w as f32, h as f32);
    let mut d = Desktop::with_fonts(sw, sh, compositor::fonts::ui_only());
    d.scene.apply_all(compositor::demo::build(sw, sh, 0));
    d.set_screen(sw, sh);
    let out = d.call(Call::Request {
        id: 1,
        from: sender(),
        method: "open_window".into(),
        params: json!({"title": "Scroll", "width": w, "height": h}),
        stream: true,
    });
    let window = out.iter().find_map(|o| match o {
        Out::Part { data, .. } => data.get("window").and_then(Value::as_u64),
        _ => None,
    });
    let window = window.expect("a window");
    let mut app = App { desktop: d, window, scene, size: (w, h), scrolled: 0.0, rows: (0, 0), late: false };
    let mut ops = Ops(Vec::new());
    // The body, filled by a column (room for the title bar), which node 3 fills.
    ops.add(1, 2, "vstack", json!({"w": w, "h": h.saturating_sub(40)}));
    match scene {
        Scene::Page => page(&mut ops),
        _ => {
            let striped = scene == Scene::List;
            let props = json!({"grow": 1, "count": 1000, "row_height": scene.row_height(),
                "striped": striped, "selectable": if striped { json!("multiple") } else { Value::Null }});
            ops.add(2, 3, "vlist", props);
        }
    }
    app.commit(ops);
    let frame = app.desktop.apps.frame_of(window).expect("the window's frame");
    app.desktop.scene.end_window_animation(frame);
    app.make_rows();
    app.desktop.input(Input::MotionTo { x: sw * 0.5, y: sh * 0.5 });
    app
}

impl App {
    fn commit(&mut self, ops: Ops) {
        self.desktop.call(Call::Request {
            id: 2,
            from: sender(),
            method: "commit".into(),
            params: json!({"window": self.window, "ops": ops.0}),
            stream: false,
        });
        self.desktop.relayout();
    }

    /// Scroll a notch, and have the app make and drop rows, unless it does that later.
    fn scroll(&mut self) {
        self.desktop.input(Input::Scroll { dx: 0.0, dy: NOTCH });
        self.scrolled += NOTCH;
        if !self.late {
            self.make_rows();
        }
    }

    /// Make and drop rows for where the list is. Returns whether any were.
    fn make_rows(&mut self) -> bool {
        if self.scene == Scene::Page {
            return false;
        }
        let h = self.scene.row_height();
        let first = (self.scrolled / h) as u64;
        let (from, to) = (first.saturating_sub(3), first + (self.size.1 as f32 / h).ceil() as u64 + 3);
        let mut ops = Ops(Vec::new());
        for i in self.rows.0..from.min(self.rows.1) {
            ops.0.push(json!({"op": "destroy", "id": row_id(i)}));
        }
        for i in self.rows.1.max(from)..to {
            match self.scene {
                Scene::Tiles => tiles(&mut ops, i, self.size.0),
                _ => row(&mut ops, i, self.size.0),
            }
        }
        self.rows = (from, to);
        let any = !ops.0.is_empty();
        if any {
            self.commit(ops);
        }
        any
    }
}

/// Row `i`'s node; those in it have the 99 ids after.
fn row_id(i: u64) -> u64 {
    100 + i * 100
}

/// Makes nodes and puts them in their parents.
struct Ops(Vec<Value>);

impl Ops {
    fn add(&mut self, parent: u64, id: u64, kind: &str, props: Value) {
        self.0.push(json!({"op": "create", "id": id, "type": kind, "props": props}));
        self.0.push(json!({"op": "insert", "parent": parent, "child": id, "index": 1_000_000}));
    }
}

fn tiles(ops: &mut Ops, row: u64, width: u32) {
    let line = row_id(row);
    ops.add(3, line, "hstack", json!({"index": row, "gap": 16, "padding": 8}));
    for i in 0..u64::from(width / 216) {
        let tile = line + 1 + i * 3;
        ops.add(line, tile, "vstack", json!({"gap": 6}));
        let shade = 150 + (row * 7 + i * 13) % 60;
        let color = format!("#{shade:02x}{shade:02x}{shade:02x}");
        ops.add(tile, tile + 1, "rect", json!({"w": 200, "h": 200, "radius": 8, "color": color}));
        ops.add(tile, tile + 2, "label", json!({"text": format!("IMG_{row:02}{i:02}.jpg"), "size": 12}));
    }
}

fn row(ops: &mut Ops, i: u64, width: u32) {
    let row = row_id(i);
    ops.add(3, row, "hstack", json!({"index": i, "gap": 24}));
    let cells = ["Rosa Whitfield", "Minutes of the harbour meeting", "Tuesday", "12 KB", "Inbox"];
    for (n, text) in cells.into_iter().enumerate() {
        let props = json!({"text": format!("{text} {i}"), "w": width / 6, "truncate": true});
        ops.add(row, row + 1 + n as u64, "label", props);
    }
}

fn page(ops: &mut Ops) {
    ops.add(2, 3, "scroll", json!({"grow": 1, "padding": 32, "gap": 12}));
    let prose = "The light over the harbour was thin and grey when she walked down to the water. ";
    for i in 0..120 {
        if i % 6 == 0 {
            ops.add(3, 100 + i * 2, "label", json!({"text": format!("Part {}", i / 6 + 1), "size": 28}));
        }
        ops.add(3, 101 + i * 2, "label", json!({"text": prose.repeat(12), "wrap": true, "size": 15}));
    }
}
