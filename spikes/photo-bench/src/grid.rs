//! A grid of thumbnails in the compositor, scrolled: what a Photos library costs per
//! frame, and how much GPU memory its images hold.
//!
//! One window (as an app would open it) holds a `scroll` with a `grid` of `--count`
//! image nodes, each `--tile` pixels square, each naming a blob of its own. The
//! blobs are the JPEG thumbnails in `--thumbs` (used again, under new hashes, when
//! there are fewer than `--count`), handed to the desktop as dbd would, so the
//! compositor decodes each as it does any image. Then the pointer sits over the grid
//! and the wheel scrolls it down and back up, a step a frame, while each frame goes
//! through what the KMS backend does (layout, draw list, damage over three buffers,
//! the GPU drawing the damage, waited on), as `drag-bench` does.
//!
//! GPU memory is what the renderer keeps: a texture (RGBA, 4 bytes a pixel) for every
//! image drawn this frame, dropped once it isn't drawn.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use compositor::damage::DamageTracker;
use compositor::desktop::{Call, Desktop, Out};
use compositor::headless::Offscreen;
use compositor::input::Input;
use compositor::scene::Rgba;
use compositor::stats::percentile;
use protocol::Sender;
use serde_json::{Value, json};

use crate::thumb::ms;

struct Args {
    thumbs: String,
    count: usize,
    w: f32,
    h: f32,
    tile: u32,
    frames: usize,
    step: f32,
    shot: Option<String>,
    /// Never load the thumbnails: every tile stays a placeholder box.
    placeholders: bool,
    /// The compositor's upload budget a frame, if not its own: KB and images.
    upload_kb: Option<usize>,
    uploads: Option<usize>,
    /// The compositor's decoding threads, if not its own choice.
    decoders: Option<usize>,
}

fn args(mut it: impl Iterator<Item = String>) -> Args {
    let mut a = Args {
        thumbs: String::new(),
        count: 120,
        w: 3440.0,
        h: 1440.0,
        tile: 180,
        frames: 240,
        step: 40.0,
        shot: None,
        placeholders: false,
        upload_kb: None,
        uploads: None,
        decoders: None,
    };
    while let Some(flag) = it.next() {
        let mut value = || it.next().unwrap_or_else(|| crate::usage(&format!("{flag} needs a value")));
        match flag.as_str() {
            "--thumbs" => a.thumbs = value(),
            "--count" => a.count = value().parse().unwrap_or_else(|_| crate::usage("bad --count")),
            "--tile" => a.tile = value().parse().unwrap_or_else(|_| crate::usage("bad --tile")),
            "--frames" => a.frames = value().parse().unwrap_or_else(|_| crate::usage("bad --frames")),
            "--step" => a.step = value().parse().unwrap_or_else(|_| crate::usage("bad --step")),
            "--shot" => a.shot = Some(value()),
            "--placeholders" => a.placeholders = true,
            "--upload-kb" => {
                a.upload_kb = Some(value().parse().unwrap_or_else(|_| crate::usage("bad --upload-kb")))
            }
            "--decoders" => {
                a.decoders = Some(value().parse().unwrap_or_else(|_| crate::usage("bad --decoders")))
            }
            "--uploads" => {
                a.uploads = Some(value().parse().unwrap_or_else(|_| crate::usage("bad --uploads")))
            }
            "--size" => {
                let v = value();
                let (w, h) = v.split_once('x').unwrap_or_else(|| crate::usage("--size is WxH"));
                a.w = w.parse().unwrap_or_else(|_| crate::usage("bad --size"));
                a.h = h.parse().unwrap_or_else(|_| crate::usage("bad --size"));
            }
            _ => crate::usage(&format!("unknown {flag}")),
        }
    }
    if a.thumbs.is_empty() {
        crate::usage("grid needs --thumbs DIR");
    }
    a
}

const APP: &str = "org.idealos.photobench";
const GAP: u32 = 4;
const PAD: u32 = 12;

/// The desktop with the grid's window open and every thumbnail handed to it, as dbd
/// answers the blob fetches. Returns it, the window, and how long handing them over
/// held up the compositor's thread (all of the decoding, when it decodes there).
fn desktop(a: &Args, thumbs: &[Vec<u8>]) -> (Desktop, u64, Duration) {
    let mut d = Desktop::with_fonts(a.w, a.h, compositor::fonts::ui_only());
    d.set_screen(a.w, a.h);
    if let Some(n) = a.decoders {
        assert!(d.set_decode_threads(n), "before any image");
    }
    if a.upload_kb.is_some() || a.uploads.is_some() {
        d.set_upload_budget(
            a.upload_kb.map_or(compositor::decode::UPLOAD_BYTES, |kb| kb * 1024),
            a.uploads.unwrap_or(compositor::decode::MAX_UPLOADS),
        );
    }
    // As many columns as fit in most of the screen's width, and a window tall enough
    // for most of its height: a Photos window on the Pi's monitor.
    let columns = ((a.w * 0.6) as u32 - 2 * PAD) / (a.tile + GAP);
    let width = columns * (a.tile + GAP) + 2 * PAD + 16;
    let height = (a.h * 0.8) as u32;
    let app = Some(Sender::App { app: APP.into(), conn: 1 });
    let out = d.call(Call::Request {
        id: 1,
        from: app.clone(),
        method: "open_window".into(),
        params: json!({"title": "Photos", "width": width, "height": height}),
        stream: true,
    });
    let window = out
        .iter()
        .find_map(|o| match o {
            Out::Part { data, .. } => data.get("window").and_then(Value::as_u64),
            _ => None,
        })
        .expect("a window");
    let hashes: Vec<String> = (0..a.count).map(|i| format!("{:064x}", i + 1)).collect();
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "scroll", "props": {}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        json!({"op": "create", "id": 3, "type": "grid", "props": {"columns": columns, "gap": GAP, "padding": PAD}}),
        json!({"op": "insert", "parent": 2, "child": 3, "index": 0}),
    ];
    for (i, hash) in hashes.iter().enumerate() {
        let id = 10 + i as u64;
        ops.push(json!({"op": "create", "id": id, "type": "image", "props": {"blob": hash, "w": a.tile, "h": a.tile, "radius": 4}}));
        ops.push(json!({"op": "insert", "parent": 3, "child": id, "index": i}));
    }
    let out = d.call(Call::Request {
        id: 2,
        from: app,
        method: "commit".into(),
        params: json!({"window": window, "ops": ops}),
        stream: false,
    });
    let fetches: Vec<(String, Option<String>)> = out
        .into_iter()
        .filter_map(|o| match o {
            Out::FetchBlob { hash, app } => Some((hash, app)),
            _ => None,
        })
        .collect();
    assert_eq!(fetches.len(), a.count, "the compositor asks for each thumbnail");
    // The window has finished opening.
    d.relayout();
    d.tick(Instant::now() + Duration::from_secs(2));
    d.relayout();
    // Grant every blob, as dbd answering the fetch means it may read them.
    let started = Instant::now();
    for (hash, app) in fetches.into_iter().filter(|_| !a.placeholders) {
        let i = hashes.iter().position(|h| *h == hash).expect("ours");
        d.call(Call::Blob { hash, app, result: Ok(thumbs[i % thumbs.len()].clone()) });
    }
    let handed = started.elapsed();
    (d, window, handed)
}

/// Whether every image node in the scene has its pixels (its size is set).
fn all_loaded(d: &Desktop) -> bool {
    d.scene
        .ids()
        .filter_map(|id| d.scene.node(id))
        .filter(|n| n.kind == protocol::NodeKind::Image)
        .all(|n| n.props.get("_iw").and_then(Value::as_u64).unwrap_or(0) > 0)
}

/// A frame at 60 Hz, which loading frames are paced to, as the display would.
const VBLANK: Duration = Duration::from_micros(16_667);

#[derive(Default, Clone, Copy)]
struct Frame {
    desktop: f64,
    draw_list: f64,
    damage: f64,
    gpu: f64,
    area: f64,
    images: usize,
    /// Bytes of textures the renderer holds after this frame.
    gpu_bytes: usize,
    /// Images uploaded this frame (not drawn the frame before), and their bytes.
    uploads: usize,
    upload_bytes: usize,
    skipped: bool,
}

impl Frame {
    fn total(&self) -> f64 {
        self.desktop + self.draw_list + self.damage + self.gpu
    }
}

pub fn main(it: impl Iterator<Item = String>) {
    let a = args(it);
    let mut files: Vec<_> = std::fs::read_dir(&a.thumbs)
        .unwrap_or_else(|e| crate::usage(&format!("{}: {e}", a.thumbs)))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("jpg")))
        .collect();
    files.sort();
    let thumbs: Vec<Vec<u8>> = files.iter().map(|p| std::fs::read(p).expect("reads")).collect();
    if thumbs.is_empty() {
        crate::usage("no .jpg thumbnails in --thumbs");
    }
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
    let (mut d, window, handed) = desktop(&a, &thumbs);
    let bytes: usize = thumbs.iter().map(Vec::len).sum::<usize>() / thumbs.len();
    println!(
        "screen {}x{}, {} thumbnails ({} distinct files, mean {:.0} KB) in {}-pixel tiles, {} frames scrolling {} px a frame",
        a.w,
        a.h,
        a.count,
        thumbs.len(),
        bytes as f64 / 1e3,
        a.tile,
        a.frames,
        a.step
    );
    println!(
        "handing the compositor the {} thumbnails held its thread for {:.0} ms ({:.2} ms each)",
        a.count,
        ms_of(handed),
        ms_of(handed) / a.count as f64
    );

    let frame_rect = d.scene.local_rect(d.apps.frame_of(window).expect("frame")).expect("on screen");
    let screen = (a.w, a.h);
    let mut damage = DamageTracker::new(3);
    let mut buffer = 0;
    let mut shown: HashSet<String> = HashSet::new();
    let mut step = |d: &mut Desktop, input: Option<Input>| -> Frame {
        let mut f = Frame::default();
        let t = Instant::now();
        if let Some(i) = input {
            d.input(i);
        }
        d.tick(Instant::now());
        d.relayout();
        f.desktop = ms(t);
        let t = Instant::now();
        let list = d.draw_list();
        f.draw_list = ms(t);
        let t = Instant::now();
        let changed = damage.next_frame(&list, screen);
        if changed.as_ref().is_some_and(Vec::is_empty) {
            f.damage = ms(t);
            f.skipped = true;
            return f;
        }
        let region = damage.region_for(buffer, screen);
        f.damage = ms(t);
        let area = f64::from(screen.0 * screen.1);
        f.area = region
            .as_ref()
            .map_or(1.0, |r| r.iter().map(|r| f64::from(r.w * r.h)).sum::<f64>().min(area) / area);
        let mut now = HashSet::new();
        for item in list.layers.iter().flat_map(|l| &l.images) {
            let Some(px) = &item.pixels else { continue };
            f.images += 1;
            let size = px.rgba.len();
            if now.insert(item.blob.clone()) {
                f.gpu_bytes += size;
                if !shown.contains(&item.blob) {
                    f.uploads += 1;
                    f.upload_bytes += size;
                }
            }
        }
        shown = now;
        if let Some(gpu) = gpu.as_mut() {
            gpu.draw(&list, 1.0, Rgba::BLACK, region.as_deref()).expect("draws");
            f.gpu = ms_of(gpu.timing.encode) + ms_of(gpu.timing.gpu);
        }
        damage.drew(buffer);
        buffer = (buffer + 1) % 3;
        d.scene.clear_dirty();
        f
    };
    // Draw frames, a vblank apart, until every thumbnail shows, and three more to
    // fill the buffers: the first frame draws everything, uploading every image
    // that's ready; any still decoding are uploaded in the frames after.
    let loading_from = Instant::now();
    let mut loading: Vec<Frame> = Vec::new();
    // The frame by which every thumbnail showed, and when that frame was done.
    let mut done: Option<(usize, Duration)> = None;
    while loading.len() < done.map_or(2000, |(n, _)| n + 3) {
        let started = Instant::now();
        d.scene.apply(compositor::demo::hud("loading"));
        loading.push(step(&mut d, None));
        if done.is_none() && (a.placeholders || all_loaded(&d)) {
            done = Some((loading.len(), loading_from.elapsed()));
        }
        if let Some(rest) = VBLANK.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    let first = loading[0];
    if let Some(path) = &a.shot {
        let img = compositor::headless::render(&d.draw_list(), a.w as u32, a.h as u32, 1.0).expect("renders");
        img.save_png(std::path::Path::new(path)).expect("saves");
        println!("saved the screen to {path}");
    }
    let over = Input::MotionTo { x: frame_rect.x + frame_rect.w / 2.0, y: frame_rect.y + frame_rect.h / 2.0 };
    step(&mut d, Some(over));
    // The wheel turns a step a frame, down to the bottom and back up, again and again.
    let extent = d
        .scene
        .ids()
        .filter_map(|id| d.scene.node(id).map(|n| (id, n)))
        .find(|(_, n)| n.kind == protocol::NodeKind::Scroll)
        .map(|(id, n)| {
            let content = n.props.get("_content").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            content - d.scene.layout_rect(id).map_or(0.0, |r| r.h)
        })
        .unwrap_or(0.0);
    println!("the grid scrolls {extent:.0} px past the window");
    let (mut at, mut dir) = (0.0f32, 1.0f32);
    let frames: Vec<Frame> = (0..a.frames)
        .map(|_| {
            if (at + dir * a.step > extent && dir > 0.0) || (at - a.step < 0.0 && dir < 0.0) {
                dir = -dir;
            }
            at += dir * a.step;
            step(&mut d, Some(Input::Scroll { dx: 0.0, dy: dir * a.step }))
        })
        .collect();
    let drawn: Vec<Frame> = frames.iter().copied().filter(|f| !f.skipped).collect();
    let col = |get: fn(&Frame) -> f64| {
        let v: Vec<f64> = drawn.iter().map(get).collect();
        format!("{:>6.2} {:>6.2}", percentile(&v, 0.5), percentile(&v, 0.99))
    };
    println!(
        "first frame: {} images drawn, {:.1} MB of textures, {:.1} ms on the GPU",
        first.images,
        first.gpu_bytes as f64 / 1e6,
        first.gpu
    );
    let (shown_in, shown_after) = done.unwrap_or((loading.len(), loading_from.elapsed()));
    let load: Vec<f64> = loading[..shown_in].iter().filter(|f| !f.skipped).map(Frame::total).collect();
    // The first frame draws the whole screen for the first time, images or not.
    let worst =
        loading[1..].iter().copied().max_by(|x, y| x.total().total_cmp(&y.total())).unwrap_or_default();
    println!(
        "loading: every thumbnail showed by frame {shown_in}, {:.0} ms after they arrived (counting the handover); those frames p50 {:.1} ms, max after the first {:.1} ms (that one {} uploads, {:.1} MB, {:.1} ms on the GPU); at most {} uploads a frame",
        ms_of(handed + shown_after),
        percentile(&load, 0.5),
        worst.total(),
        worst.uploads,
        worst.upload_bytes as f64 / 1e6,
        worst.gpu,
        loading.iter().map(|f| f.uploads).max().unwrap_or(0)
    );
    let each: Vec<String> = loading.iter().map(|f| format!("{:.0}/{}", f.total(), f.uploads)).collect();
    println!("loading frames, ms/uploads: {}", each.join(" "));
    println!(
        "{:>6}  {:>13}  {:>13}  {:>13}  {:>13}  {:>13}  {:>7}  {:>6}",
        "drawn", "desktop", "draw list", "damage", "gpu", "frame", "max", "redrew"
    );
    let totals: Vec<f64> = drawn.iter().map(Frame::total).collect();
    println!(
        "{:>6}  {}  {}  {}  {}  {}  {:>7.2}  {:>5.0}%",
        drawn.len(),
        col(|f| f.desktop),
        col(|f| f.draw_list),
        col(|f| f.damage),
        col(|f| f.gpu),
        col(Frame::total),
        percentile(&totals, 1.0),
        drawn.iter().map(|f| f.area).sum::<f64>() / drawn.len().max(1) as f64 * 100.0
    );
    let n = drawn.len().max(1) as f64;
    let max = |get: fn(&Frame) -> usize| drawn.iter().map(get).max().unwrap_or(0);
    println!(
        "images drawn a frame: mean {:.0}, max {}; textures held: mean {:.1} MB, max {:.1} MB",
        drawn.iter().map(|f| f.images).sum::<usize>() as f64 / n,
        max(|f| f.images),
        drawn.iter().map(|f| f.gpu_bytes).sum::<usize>() as f64 / n / 1e6,
        max(|f| f.gpu_bytes) as f64 / 1e6
    );
    println!(
        "uploads a frame: mean {:.1} ({:.2} MB), max {} ({:.1} MB); all {} decoded thumbnails: {:.1} MB",
        drawn.iter().map(|f| f.uploads).sum::<usize>() as f64 / n,
        drawn.iter().map(|f| f.upload_bytes).sum::<usize>() as f64 / n / 1e6,
        max(|f| f.uploads),
        max(|f| f.upload_bytes) as f64 / 1e6,
        a.count,
        all_decoded(&d) as f64 / 1e6
    );
}

fn ms_of(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Bytes of decoded pixels for every image in the scene (what the compositor's cache
/// holds for them), from the sizes it set on the nodes.
fn all_decoded(d: &Desktop) -> usize {
    let mut seen = HashSet::new();
    d.scene
        .ids()
        .filter_map(|id| d.scene.node(id))
        .filter(|n| n.kind == protocol::NodeKind::Image)
        .filter(|n| n.props.get("blob").and_then(Value::as_str).is_some_and(|b| seen.insert(b.to_owned())))
        .map(|n| {
            let get = |k| n.props.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
            get("_iw") * get("_ih") * 4
        })
        .sum()
}
