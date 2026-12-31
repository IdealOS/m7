//! Filming a scene's `film` steps as a video: the desktop as the steps play out,
//! with a pointer that glides to what it clicks, rings where it clicks, typing at a
//! person's pace, and captions.
//!
//! The film keeps its own time: each frame is 1/fps after the last, however long
//! it took, so none is dropped and the video plays smoothly. The apps' timers run
//! in real time, so filming has to keep up with them or they'd seem to hurry: it
//! only notes what each frame shows (its draw list), and a thread behind it draws
//! them and hands them to ffmpeg, taking as long as it takes.

use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

use compositor::bus::Bridge;
use compositor::cursor::Shape;
use compositor::desktop::Desktop;
use compositor::headless::Offscreen;
use compositor::layout::Layout;
use compositor::scene::{DrawList, Effect, ROOT, Rect, Rgba, Scene};
use protocol::{NodeId, NodeKind, SceneOp};
use serde_json::{Value, json};

use crate::{HELD_SECONDS, NOW};

/// How long a click's ring takes to grow and fade.
const RING: f32 = 0.45;
/// How long a caption takes to fade in, and out.
const FADE: f32 = 0.25;
/// The space below a caption, px.
const CAPTION_BOTTOM: f32 = 22.0;

/// How the caption's box looks.
const CAPTION_STYLE: &str = ".caption { background: #14161ce6; border-radius: 22px; }";

/// The overlay's nodes, each a root child of its own scene, so each a layer.
const CAPTION: NodeId = 1;
const RINGS: NodeId = 10;
const POINTER: NodeId = 20;
/// Where the overlay's layers' keys start, clear of the desktop's nodes.
const KEYS: NodeId = NodeId::MAX - 1000;

/// The scene's `video`: how many pixels wide, and frames a second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoSpec {
    pub width: u32,
    pub fps: f32,
}

impl VideoSpec {
    /// The scene's `"video": {"width": 1920, "fps": 60}`, both optional.
    pub fn of(v: Option<&Value>) -> VideoSpec {
        let num = |k: &str, d: f64| {
            v.and_then(|v| v.get(k)).and_then(Value::as_f64).filter(|n| *n > 0.0).unwrap_or(d)
        };
        VideoSpec { width: num("width", 1920.0) as u32, fps: num("fps", 60.0) as f32 }
    }
}

/// The video's height for a screen `size`, even as H.264 wants, with the width
/// made even too.
fn pixels(width: u32, size: (f32, f32)) -> (u32, u32) {
    let even = |n: f32| ((n / 2.0).round() as u32 * 2).max(2);
    (even(width as f32), even(width as f32 * size.1 / size.0))
}

/// How many frames may wait to be drawn before filming waits for them.
const BACKLOG: usize = 2400;

pub struct Camera {
    /// Frames on their way to be drawn, and the thread that draws them.
    film: SyncSender<Arc<DrawList>>,
    lab: JoinHandle<Result<(), String>>,
    fps: f32,
    size: (f32, f32),
    overlay: Scene,
    layout: Layout,
    started: Instant,
    /// Frames filmed.
    frame: u64,
    /// When the last one was, really.
    last: Instant,
    /// The last frame, sent again while nothing changes.
    shot: Option<Arc<DrawList>>,
    pub pointer: (f32, f32),
    shape: Shape,
    /// Clicks whose rings still show: where, and when (seconds into the film).
    clicks: Vec<(f32, f32, f32)>,
    /// The caption, when it came, and when it goes.
    caption: Option<(f32, Option<f32>)>,
}

impl Camera {
    /// Film a `size` desktop to the MP4 `out`.
    pub fn open(out: &Path, size: (f32, f32), spec: VideoSpec) -> Result<Camera, String> {
        let (w, h) = pixels(spec.width, size);
        let ffmpeg = Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pixel_format", "rgba"])
            .args(["-video_size", &format!("{w}x{h}"), "-framerate", &spec.fps.to_string(), "-i", "-"])
            // HD players take the colours to be BT.709's, so make them that.
            .args(["-vf", "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p"])
            .args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"])
            .args(["-c:v", "libx264", "-crf", "18", "-preset", "medium", "-movflags", "+faststart"])
            .arg(out)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("ffmpeg: {e}"))?;
        let mut overlay = Scene::new();
        let sheet = compositor::style::Sheet::parse(CAPTION_STYLE).sheet;
        overlay.set_system_edits(Some(std::sync::Arc::new(sheet)));
        overlay.apply_all(overlay_nodes(size));
        let (film, frames) = sync_channel(BACKLOG);
        let target = Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb)?;
        let scale = w as f32 / size.0;
        let lab = std::thread::spawn(move || develop(&frames, target, scale, ffmpeg));
        Ok(Camera {
            film,
            lab,
            fps: spec.fps,
            size,
            overlay,
            layout: Layout::new(compositor::fonts::ui_only()),
            started: Instant::now(),
            frame: 0,
            last: Instant::now(),
            shot: None,
            pointer: (size.0 / 2.0, size.1 * 0.6),
            shape: Shape::Arrow,
            clicks: Vec::new(),
            caption: None,
        })
    }

    /// Seconds into the film.
    pub fn at(&self) -> f32 {
        self.frame as f32 / self.fps
    }

    /// A ring where the pointer is.
    pub fn clicked(&mut self) {
        self.clicks.push((self.pointer.0, self.pointer.1, self.at()));
    }

    /// Show `text` as the caption, or with none, let the one showing go.
    pub fn caption(&mut self, text: &str) {
        let at = self.at();
        if text.is_empty() {
            if let Some((_, gone @ None)) = &mut self.caption {
                *gone = Some(at);
            }
            return;
        }
        self.set(CAPTION + 2, json!({ "text": text }));
        self.caption = Some((at, None));
    }

    fn set(&mut self, id: NodeId, props: Value) {
        let props = props.as_object().cloned().unwrap_or_default();
        self.overlay.apply(SceneOp::Set { id, props });
    }

    /// Film one frame, the apps running meanwhile. Whether one asked for anything.
    pub fn shoot(&mut self, desktop: &mut Desktop, bridge: &Bridge) -> Result<bool, String> {
        let due = self.last + Duration::from_secs_f32(1.0 / self.fps);
        let mut busy = false;
        loop {
            for call in bridge.calls().collect::<Vec<_>>() {
                busy = true;
                bridge.send(desktop.call(call));
            }
            if Instant::now() >= due {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.last = Instant::now();
        let at = self.at();
        let wall = UNIX_EPOCH + Duration::from_millis(NOW as u64) + Duration::from_secs_f32(at);
        desktop.hold_time(wall, HELD_SECONDS + at);
        desktop.tick(self.started + Duration::from_secs_f64(self.frame as f64 / f64::from(self.fps)));
        let mut list = desktop.draw_list();
        desktop.frames_done();
        self.shape = desktop.cursor_shape();
        self.draw_over(&mut list);
        self.frame += 1;
        let shot = match self.shot.take() {
            Some(last) if *last == list => last,
            _ => Arc::new(list),
        };
        self.shot = Some(shot.clone());
        // Why drawing stopped, `finish` says.
        self.film.send(shot).map_err(|_| "the film can't be drawn")?;
        Ok(busy)
    }

    /// Put the caption, the clicks' rings and the pointer over the desktop.
    fn draw_over(&mut self, list: &mut DrawList) {
        let at = self.at();
        self.clicks.retain(|c| at - c.2 < RING);
        for i in 0..4 {
            let ring = self.clicks.iter().rev().nth(i).copied();
            self.set(RINGS + i as NodeId, ring.map_or_else(|| json!({"hidden": true}), |c| ring_at(c, at)));
        }
        let (x, y) = self.pointer;
        for (i, shape) in SHAPES.iter().enumerate() {
            self.set(POINTER + i as NodeId, json!({"x": x, "y": y, "hidden": *shape != self.shape}));
        }
        let shown = self.caption.map_or(0.0, |(came, gone)| {
            gone.map_or(((at - came) / FADE).min(1.0), |g| 1.0 - (at - g) / FADE).clamp(0.0, 1.0)
        });
        self.set(CAPTION, json!({"hidden": shown <= 0.0}));
        self.layout.run(&mut self.overlay);
        let all = Rect { x: 0.0, y: 0.0, w: self.size.0, h: self.size.1 };
        for mut layer in self.overlay.draw_list().layers {
            if layer.key.0 == CAPTION && shown < 1.0 {
                layer.effect = Some(Effect { opacity: shown, from: all, to: all, warp: None });
            }
            layer.key.0 += KEYS;
            list.layers.push(layer);
        }
    }

    /// Finish the video: how long it is, in seconds.
    pub fn finish(self) -> Result<f32, String> {
        let (seconds, took) = (self.at(), self.started.elapsed().as_secs_f32());
        if took > seconds * 1.1 {
            log::warn!("filming {seconds:.1} s took {took:.1} s, so the apps' timers look quick");
        }
        drop(self.film);
        self.lab.join().map_err(|_| "drawing the film panicked")??;
        Ok(seconds)
    }
}

/// Draw each of `frames` at `scale` into `target`, and have `ffmpeg` make the video.
fn develop(
    frames: &Receiver<Arc<DrawList>>,
    mut target: Offscreen,
    scale: f32,
    mut ffmpeg: Child,
) -> Result<(), String> {
    let mut to = ffmpeg.stdin.take().ok_or("ffmpeg has no input")?;
    let mut pixels = Vec::new();
    let mut last: Option<Arc<DrawList>> = None;
    for list in frames {
        // The same frame again: its pixels do.
        if last.as_ref().is_none_or(|l| !Arc::ptr_eq(l, &list)) {
            pixels.clear();
            target.render(&list, scale, Rgba::BLACK, None, |row| pixels.extend_from_slice(row))?;
            last = Some(list);
        }
        to.write_all(&pixels).map_err(|e| format!("ffmpeg stopped taking frames: {e}"))?;
    }
    drop(to);
    let status = ffmpeg.wait().map_err(|e| format!("ffmpeg: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("ffmpeg: {status}")) }
}

/// The pointer's shapes, each a node of its own.
const SHAPES: [Shape; 9] = [
    Shape::Arrow,
    Shape::Text,
    Shape::ResizeEw,
    Shape::ResizeNs,
    Shape::ResizeNwse,
    Shape::ResizeNesw,
    Shape::Hand,
    Shape::Link,
    Shape::Cross,
];

/// `shape`'s outline about its hotspot, in px, and whether it's a line to stroke.
fn outline(shape: Shape) -> (&'static str, bool) {
    match shape {
        Shape::Arrow => ("M0 0 L0 19 L4.4 15 L7.3 21.8 L10.6 20.4 L7.7 13.8 L13.6 13.4 Z", false),
        // Films have no other computer to go to.
        Shape::Away => ("", false),
        Shape::Cross => ("M-9 0 L9 0 M0 -9 L0 9", true),
        Shape::Text => ("M-3.5 -9 L3.5 -9 M0 -9 L0 9 M-3.5 9 L3.5 9", true),
        Shape::ResizeEw => ("M-9 0 L9 0 M-5 -4 L-9 0 L-5 4 M5 -4 L9 0 L5 4", true),
        Shape::ResizeNs => ("M0 -9 L0 9 M-4 -5 L0 -9 L4 -5 M-4 5 L0 9 L4 5", true),
        Shape::ResizeNwse => ("M-6 -6 L6 6 M-6 -1 L-6 -6 L-1 -6 M6 1 L6 6 L1 6", true),
        Shape::ResizeNesw => ("M6 -6 L-6 6 M6 -1 L6 -6 L1 -6 M-6 1 L-6 6 L-1 6", true),
        // Four fingers, then the palm and the thumb.
        Shape::Hand => (
            "M-4.6 1 L-4.6 -6 A1.3 1.3 0 0 1 -2 -6 L-2 -1 L-1.2 -1 L-1.2 -8 A1.3 1.3 0 0 1 1.4 -8 L1.4 -1 \
             L2.2 -1 L2.2 -6.6 A1.3 1.3 0 0 1 4.8 -6.6 L4.8 -0.5 L5.6 -0.5 L5.6 -4 A1.1 1.1 0 0 1 7.8 -4 \
             L7.8 3 C7.8 7 5.5 9.5 1.5 9.5 C-2 9.5 -4 8 -5.5 5.5 L-8.6 1.2 C-9.6 -0.4 -7.6 -1.8 -6.4 -0.6 Z",
            false,
        ),
        // The pointing finger, the knuckles of the three beside it, the palm and the thumb.
        Shape::Link => (
            "M-1.3 0.8 A1.3 1.3 0 0 1 1.3 0.8 L1.3 6 L2.1 6 A1.25 1.25 0 0 1 4.6 6.4 L4.6 7 A1.25 1.25 0 0 1 7.1 7.4 \
             L7.1 8 A1.15 1.15 0 0 1 9.4 8.6 L9.4 13 C9.4 16.5 7.4 18.5 3.6 18.5 C0.4 18.5 -1.4 17.2 -2.8 15 \
             L-5.6 11 C-6.6 9.4 -4.6 8 -3.4 9.2 L-1.3 11.4 Z",
            false,
        ),
    }
}

fn overlay_nodes((w, h): (f32, f32)) -> Vec<SceneOp> {
    let mut ops = Vec::new();
    let mut node = |id: NodeId, parent: NodeId, kind: NodeKind, props: Value| {
        let props = props.as_object().cloned().unwrap_or_default();
        ops.push(SceneOp::Create { id, kind, props });
        ops.push(SceneOp::Insert { parent, child: id, index: usize::MAX });
    };
    let strip = 56.0;
    node(
        CAPTION,
        ROOT,
        NodeKind::Hstack,
        json!({"x": 0, "y": h - strip - CAPTION_BOTTOM, "w": w, "h": strip, "justify": "center", "align": "center", "hidden": true}),
    );
    node(
        CAPTION + 1,
        CAPTION,
        NodeKind::Hstack,
        json!({"padding": [11, 24], "align": "center", "class": "caption"}),
    );
    node(
        CAPTION + 2,
        CAPTION + 1,
        NodeKind::Label,
        json!({"text": "", "size": 21, "weight": "bold", "color": "#ffffff"}),
    );
    for i in 0..4 {
        node(RINGS + i, ROOT, NodeKind::Rect, json!({"hidden": true}));
    }
    for (i, shape) in SHAPES.iter().enumerate() {
        let (d, line) = outline(*shape);
        let shadow = json!({"dx": 0, "dy": 1.5, "blur": 3, "spread": 0, "color": "#00000066"});
        let props = if line {
            json!({"d": d, "stroke": "#000000", "stroke_width": 1.6, "stroke_cap": "round",
                   "outlines": [{"width": 1.3, "color": "#ffffff"}], "hidden": true})
        } else {
            json!({"d": d, "fill": "#000000", "outlines": [{"width": 1.4, "color": "#ffffff"}],
                   "shadow": shadow, "hidden": true})
        };
        node(POINTER + i as NodeId, ROOT, NodeKind::Path, props);
    }
    ops
}

/// The ring of a click at (`x`, `y`) made `t` seconds in, as it is `at` seconds in.
fn ring_at((x, y, t): (f32, f32, f32), at: f32) -> Value {
    let p = ((at - t) / RING).clamp(0.0, 1.0);
    let r = 5.0 + 19.0 * (1.0 - (1.0 - p) * (1.0 - p));
    let alpha = ((1.0 - p) * 230.0) as u8;
    json!({"x": x - r, "y": y - r, "w": 2.0 * r, "h": 2.0 * r, "radius": r, "hidden": false,
           "color": format!("#ffc400{:02x}", alpha / 3), "border_width": 2.5, "border_color": format!("#ffb300{alpha:02x}")})
}

/// How far along a glide is, `p` of its time in (both 0 to 1): it starts and
/// stops gently, as a hand does.
pub fn ease(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    p * p * p * (p * (p * 6.0 - 15.0) + 10.0)
}

/// How long the pointer takes to glide `distance` px, in seconds.
pub fn glide_time(distance: f32) -> f32 {
    if distance < 1.0 { 0.0 } else { (0.3 + distance / 1500.0).min(0.95) }
}

/// How long to wait after typing `c`, the `i`th character, in seconds: longer
/// after a word or a sentence, and a little uneven, the same every time.
pub fn key_time(c: char, i: usize) -> f32 {
    let base = match c {
        '.' | ',' | '?' | '!' | '\n' => 0.2,
        ' ' => 0.07,
        _ => 0.045,
    };
    base + [0.0, 0.02, 0.008, 0.03, 0.012][i % 5]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_is_full_hd_at_60_unless_it_says() {
        assert_eq!(VideoSpec::of(None), VideoSpec { width: 1920, fps: 60.0 });
        let v = json!({"width": 1280, "fps": 30});
        assert_eq!(VideoSpec::of(Some(&v)), VideoSpec { width: 1280, fps: 30.0 });
        assert_eq!(pixels(1920, (1440.0, 810.0)), (1920, 1080));
        assert_eq!(pixels(1001, (1000.0, 333.0)), (1002, 334), "both even, as H.264 wants");
    }

    #[test]
    fn a_glide_starts_and_ends_still_and_takes_longer_the_farther() {
        assert_eq!((ease(0.0), ease(0.5), ease(1.0)), (0.0, 0.5, 1.0));
        assert!(ease(0.05) < 0.01 && ease(0.95) > 0.99);
        assert_eq!(glide_time(0.0), 0.0);
        assert!(glide_time(100.0) < glide_time(600.0) && glide_time(9000.0) < 1.0);
    }

    #[test]
    fn a_ring_grows_and_fades() {
        let (new, old) = (ring_at((50.0, 50.0, 1.0), 1.0), ring_at((50.0, 50.0, 1.0), 1.4));
        assert!(new["w"].as_f64() < old["w"].as_f64());
        assert!(old["border_color"].as_str() < new["border_color"].as_str());
        assert_eq!(new["x"].as_f64().unwrap() + new["w"].as_f64().unwrap() / 2.0, 50.0);
    }
}
