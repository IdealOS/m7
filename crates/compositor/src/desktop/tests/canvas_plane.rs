//! A big canvas on a display plane of its own (see [`crate::canvas_plane`]): what
//! the screen shows, the frame with the plane's picture over it, must be what
//! drawing it all on the GPU shows. A [`Plane`] here does what the KMS backend's
//! does, into a texture, and lays the picture over the frame on the CPU.

use super::*;
use crate::canvas_plane::{self, Picture, Plan};
use crate::headless::Offscreen;
use crate::scene::Rgba;

/// Children in the test canvas: enough for a plane.
const CHILDREN: usize = 600;
/// The desktop's size.
const SCREEN: (u32, u32) = (1280, 800);
/// The picture's buffer: about one and a half times what's shown each way.
const BUFFER: (u32, u32) = (896, 640);

/// A window holding a 600 by 400 canvas at zoom 0.5 with [`CHILDREN`] children
/// in a grid 40 wide, 60 apart: rounded rects of a few colours, every seventh a
/// label, and a path after them. Returns the window, the canvas and the first
/// child.
fn big_canvas(d: &mut Desktop) -> (u64, NodeId, NodeId) {
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "canvas", "props": {
            "x": 0, "y": 0, "w": 600, "h": 400, "color": "#f8fafc",
            "view": {"x": 0, "y": 0, "zoom": 0.5}}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
    ];
    let colours = ["#334155", "#b91c1c", "#15803d", "#1d4ed8"];
    for i in 0..CHILDREN {
        let id = 10 + i as u64;
        let (x, y) = ((i % 40) as f32 * 60.0, (i / 40) as f32 * 60.0);
        let node = if i % 7 == 0 {
            json!({"op": "create", "id": id, "type": "label", "props": {
                "x": x, "y": y, "w": 50, "h": 24, "text": format!("N{i}"), "size": 18}})
        } else {
            json!({"op": "create", "id": id, "type": "rect", "props": {
                "x": x, "y": y, "w": 44, "h": 44, "radius": 10, "color": colours[i % 4]}})
        };
        ops.push(node);
        ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
    }
    ops.push(json!({"op": "create", "id": 1000, "type": "path", "props": {
        "x": 30, "y": 30, "w": 300, "h": 200, "d": "M0 0 L300 200 L0 200 Z", "fill": "#f59e0b"}}));
    ops.push(json!({"op": "insert", "parent": 2, "child": 1000, "index": CHILDREN}));
    let w = open(d, 7, Value::Array(ops));
    d.relayout();
    settle(d);
    let (c, first) = (global(d, w, 2), global(d, w, 10));
    // The pointer over the canvas, for scrolling and pinching it.
    let at = d.scene.screen_rects()[&c].0;
    d.input(Input::MotionTo { x: at.x + 300.0, y: at.y + 200.0 });
    (w, c, first)
}

/// The desktop drawn on the GPU alone, and as the screen shows it with the
/// canvas on its plane.
struct Plane {
    gpu: Offscreen,
    frame: Offscreen,
    buffer: Offscreen,
    picture: Option<Picture>,
}

/// What a frame did with the canvas.
#[derive(Debug)]
struct Frame {
    /// The plan, if a canvas was lifted.
    plan: Option<Plan>,
    /// Pixels differing from drawing it all on the GPU.
    differ: usize,
    /// The source rectangle's size, and the destination's, if on the plane.
    scaled: Option<([f32; 4], [i32; 4])>,
}

impl Plane {
    /// `None` (the test skips) without a GPU.
    fn new() -> Option<Plane> {
        let make = |(w, h)| Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb);
        let gpu = match make(SCREEN) {
            Ok(t) => t,
            Err(e) if e.starts_with("no GPU adapter") => {
                eprintln!("skipping: {e}");
                return None;
            }
            Err(e) => panic!("{e}"),
        };
        Some(Plane { gpu, frame: make(SCREEN).unwrap(), buffer: make(BUFFER).unwrap(), picture: None })
    }

    fn frame(&mut self, d: &mut Desktop) -> Frame {
        let list = d.draw_list();
        let mut want = Vec::new();
        self.gpu.render(&list, 1.0, Rgba::BLACK, None, |r| want.extend_from_slice(r)).unwrap();
        let mut frame_list = list.clone();
        let mut out = Frame { plan: None, differ: 0, scaled: None };
        let lift = canvas_plane::take(&mut frame_list, 1.0);
        let mut over = None;
        if let Some(lift) = lift {
            let plan = canvas_plane::plan(self.picture.as_ref(), &lift, 1.0, BUFFER);
            out.plan = Some(plan.clone());
            if let Plan::Draw { origin, zoom, fresh, rects } = &plan {
                let fresh_pic = Picture {
                    size: BUFFER,
                    origin: *origin,
                    zoom: *zoom,
                    fill: lift.fill,
                    valid: Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
                    layers: Vec::new(),
                };
                let at = if *fresh { fresh_pic } else { self.picture.clone().unwrap() };
                // As the Pi draws it, through aliases of the buffer: each part is
                // cleared whole, then drawn. With nothing to draw, it's only read
                // back (with the whole list, as an empty one is a new frame).
                let (list, parts) = at.drawing(&lift.layers, rects, true);
                let nothing = parts.as_ref().is_some_and(Vec::is_empty);
                let list = if nothing { at.list(&lift.layers) } else { list };
                let damage = parts.map(|parts| {
                    if nothing {
                        return vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }];
                    }
                    parts.iter().map(|&p| crate::alias::logical(p, 1.0)).collect()
                });
                let mut pixels = Vec::new();
                self.buffer
                    .render(&list, 1.0, lift.fill, damage.as_deref(), |r| pixels.extend_from_slice(r))
                    .unwrap();
                self.picture = canvas_plane::drawn(self.picture.take(), &plan, &lift, BUFFER);
                let shown = canvas_plane::show(self.picture.as_ref().unwrap(), &lift, 1.0);
                out.scaled = Some(shown);
                over = Some((pixels, shown));
            } else {
                lift.restore(&mut frame_list);
            }
        }
        let mut got = Vec::new();
        self.frame.render(&frame_list, 1.0, Rgba::BLACK, None, |r| got.extend_from_slice(r)).unwrap();
        if let Some((pixels, (src, dest))) = over {
            if src[2] as i32 != dest[2] || src[3] as i32 != dest[3] {
                // Scaled up: not compared pixel for pixel.
                return out;
            }
            let (bw, sw) = (BUFFER.0 as usize, SCREEN.0 as usize);
            for row in 0..dest[3] as usize {
                let from = ((src[1] as usize + row) * bw + src[0] as usize) * 4;
                let to = ((dest[1] as usize + row) * sw + dest[0] as usize) * 4;
                let n = dest[2] as usize * 4;
                got[to..to + n].copy_from_slice(&pixels[from..from + n]);
            }
        }
        out.differ = differ(&got, &want);
        out
    }
}

/// How many pixels differ by more than rounding.
fn differ(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    a.chunks(4)
        .zip(b.chunks(4))
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 3))
        .count()
}

/// Rects drawn into the picture this frame, and their area.
fn drawn_area(f: &Frame) -> (bool, f32) {
    match &f.plan {
        Some(Plan::Draw { fresh, rects, .. }) => (*fresh, rects.iter().map(Rect::area).sum()),
        _ => panic!("not on its plane: {f:?}"),
    }
}

#[test]
fn a_canvas_on_its_plane_shows_what_drawing_it_on_the_gpu_does() {
    let mut d = desk();
    big_canvas(&mut d);
    let Some(mut p) = Plane::new() else { return };
    let first = p.frame(&mut d);
    assert_eq!(first.differ, 0, "first frame");
    assert!(drawn_area(&first).0, "a new picture");
    for step in 0..6 {
        d.input(Input::Scroll { dx: 45.0, dy: 10.0 });
        let f = p.frame(&mut d);
        assert_eq!(f.differ, 0, "pan {step}");
        let (fresh, area) = drawn_area(&f);
        // Only the strips coming into view (a sliver of the 1,200 by 800 shown,
        // in items' coordinates), unless it passed the picture's edge.
        assert!(fresh || area < 1200.0 * 800.0 * 0.2, "pan {step}: {area}");
    }
    // Still: nothing drawn.
    let f = p.frame(&mut d);
    assert_eq!((f.differ, drawn_area(&f)), (0, (false, 0.0)));
}

#[test]
fn panning_past_the_pictures_edge_draws_a_new_one_that_still_matches() {
    let mut d = desk();
    big_canvas(&mut d);
    let Some(mut p) = Plane::new() else { return };
    p.frame(&mut d);
    let mut fresh = 0;
    for step in 0..8 {
        d.input(Input::Scroll { dx: 90.0, dy: 0.0 });
        let f = p.frame(&mut d);
        assert_eq!(f.differ, 0, "pan {step}");
        fresh += usize::from(drawn_area(&f).0);
    }
    assert!(fresh > 0, "720 px of panning passes a margin of about 150");
}

#[test]
fn panning_both_ways_at_once_keeps_whats_between_the_strips() {
    // The strips on two sides meet in a corner, so their aliases overlap and are
    // made one, over most of the picture: all of that is cleared, so it all has to
    // be drawn again, not only what's in the strips.
    let mut d = desk();
    big_canvas(&mut d);
    let Some(mut p) = Plane::new() else { return };
    p.frame(&mut d);
    for (step, (dx, dy)) in [(7.0, 5.0), (9.0, 3.0), (-20.0, 4.0), (3.0, -14.0)].into_iter().enumerate() {
        d.input(Input::Scroll { dx, dy });
        let f = p.frame(&mut d);
        assert_eq!(f.differ, 0, "pan {step}");
        assert!(!drawn_area(&f).0, "pan {step} keeps its picture");
    }
}

#[test]
fn dragging_its_window_moves_the_plane_and_draws_nothing_into_it() {
    let mut d = desk();
    let (w, c, _) = big_canvas(&mut d);
    // Type Lab's fitted zoom, no power of two: where the canvas shows then comes
    // out a rounding error apart from one window position to the next.
    d.set(c, json!({"_view": {"x": -40, "y": -40, "zoom": 900.0 / 1680.0}}));
    let Some(mut p) = Plane::new() else { return };
    p.frame(&mut d);
    let frame = d.apps.frame_of(w).unwrap();
    let at = d.scene.screen_rects()[&frame].0;
    let from = (at.x + 200.0, at.y + 12.0);
    d.input(Input::MotionTo { x: from.0, y: from.1 });
    d.input(Input::Button { pressed: true });
    let mut places = HashSet::new();
    let (mut wiped, mut drew, mut scaled) = (Vec::new(), Vec::new(), Vec::new());
    for step in 1..60 {
        let t = step as f32;
        d.input(Input::MotionTo { x: from.0 + (t * 7.0) % 311.0, y: from.1 + (t * 5.0) % 97.0 });
        let f = p.frame(&mut d);
        if f.differ > 0 {
            wiped.push((step, f.differ));
        }
        if drawn_area(&f) != (false, 0.0) {
            drew.push(step);
        }
        // Exactly unscaled, from whole pixels: a source a hair narrower than
        // where it goes has the display scale it.
        let (src, dest) = f.scaled.expect("on its plane");
        if (src[2], src[3]) != (dest[2] as f32, dest[3] as f32) || src[0].fract() + src[1].fract() != 0.0 {
            scaled.push((step, src));
        }
        places.insert((dest[0], dest[1]));
    }
    assert_eq!(wiped, [], "steps, and pixels that aren't what the GPU draws");
    assert_eq!(drew, [0; 0], "steps that drew, though nothing in the canvas changed");
    assert_eq!(scaled, [], "steps shown scaled");
    d.input(Input::Button { pressed: false });
    assert!(places.len() > 40, "it moved: {}", places.len());
}

#[test]
fn a_child_changing_is_drawn_again_where_it_is_only() {
    let mut d = desk();
    let (w, _, _) = big_canvas(&mut d);
    let Some(mut p) = Plane::new() else { return };
    p.frame(&mut d);
    let child = global(&d, w, 11);
    d.set(child, json!({"color": "#f0abfc"}));
    let f = p.frame(&mut d);
    assert_eq!(f.differ, 0);
    let (fresh, area) = drawn_area(&f);
    assert!(!fresh && area > 0.0 && area < 80.0 * 80.0, "{area}");
}

#[test]
fn a_pinch_in_scales_the_plane_up_a_pinch_out_falls_back_and_a_settled_zoom_is_drawn_sharp() {
    let mut d = desk();
    big_canvas(&mut d);
    let Some(mut p) = Plane::new() else { return };
    p.frame(&mut d);
    d.input(Input::Pinch { scale: 1.25 });
    let f = p.frame(&mut d);
    let (src, dest) = f.scaled.expect("on its plane");
    assert!(src[2] < dest[2] as f32, "scaled up: {src:?} to {dest:?}");
    assert!(!drawn_area(&f).0);
    // Settled: drawn again at the new zoom, unscaled, matching.
    d.tick(Instant::now() + ZOOM_SETTLES + Duration::from_millis(10));
    let f = p.frame(&mut d);
    assert_eq!(f.differ, 0);
    assert!(drawn_area(&f).0, "a new picture at the new zoom");
    // Zooming out: never shown scaled down; on the GPU, the same pixels but for its
    // text, soft until it settles (see `stills`).
    d.input(Input::Pinch { scale: 0.8 });
    let f = p.frame(&mut d);
    assert_eq!(f.plan, Some(Plan::Fallback));
    assert!(f.differ < 2000, "{}", f.differ);
    d.tick(Instant::now() + ZOOM_SETTLES + Duration::from_millis(10));
    let f = p.frame(&mut d);
    assert_eq!(f.differ, 0);
    assert!(drawn_area(&f).0);
}

#[test]
fn a_canvas_with_something_over_it_stays_in_the_frame() {
    let mut d = desk();
    let (w, _, _) = big_canvas(&mut d);
    let mut list = d.draw_list();
    let inner = canvas_plane::take(&mut list, 1.0).expect("alone, it goes on its plane").inner;
    // A second window, moved over it.
    let w2 = open(&mut d, 8, json!([]));
    let (f1, f2) = (d.apps.frame_of(w).unwrap(), d.apps.frame_of(w2).unwrap());
    let at = d.scene.screen_rects()[&f2].0;
    drag(&mut d, (at.x + 200.0, at.y + 12.0), (inner.x + 250.0, inner.y + 100.0));
    settle(&mut d);
    let moved = d.scene.screen_rects()[&f2].0;
    assert!(!moved.intersect(&inner).is_empty(), "{moved:?} over {inner:?}");
    let _ = f1;
    let mut list = d.draw_list();
    assert!(canvas_plane::take(&mut list, 1.0).is_none(), "covered, it stays in the frame");
    // Moved off again: taken, and put back, a list is as it was.
    let at = d.scene.screen_rects()[&f2].0;
    drag(&mut d, (at.x + 200.0, at.y + 12.0), (900.0, 500.0));
    settle(&mut d);
    let mut alone = d.draw_list();
    let before = alone.clone();
    let lift = canvas_plane::take(&mut alone, 1.0).expect("uncovered again");
    assert_ne!(alone.layers, before.layers);
    lift.restore(&mut alone);
    assert_eq!(alone.layers, before.layers);
}

#[test]
fn a_canvas_whose_children_are_in_a_list_qualifies_and_matches() {
    // `each` puts a canvas's children in a column: one child, many under it.
    let mut d = desk();
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "canvas", "props": {
            "x": 0, "y": 0, "w": 600, "h": 400, "color": "#f8fafc",
            "view": {"x": 0, "y": 0, "zoom": 0.5}}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        json!({"op": "create", "id": 3, "type": "vstack", "props": {}}),
        json!({"op": "insert", "parent": 2, "child": 3, "index": 0}),
    ];
    for i in 0..200 {
        let id = 10 + i as u64;
        ops.push(json!({"op": "create", "id": id, "type": "rect", "props": {
            "x": (i % 20) as f32 * 60.0, "y": 0, "w": 44, "h": 20, "radius": 6, "color": "#1d4ed8"}}));
        ops.push(json!({"op": "insert", "parent": 3, "child": id, "index": i}));
    }
    let w = open(&mut d, 7, Value::Array(ops));
    d.relayout();
    settle(&mut d);
    let c = global(&d, w, 2);
    let at = d.scene.screen_rects()[&c].0;
    d.input(Input::MotionTo { x: at.x + 300.0, y: at.y + 200.0 });
    assert!(canvas_plane::take(&mut d.draw_list(), 1.0).is_some(), "on its plane");
    let Some(mut p) = Plane::new() else { return };
    assert_eq!(p.frame(&mut d).differ, 0, "first frame");
    d.input(Input::Scroll { dx: 30.0, dy: 20.0 });
    let f = p.frame(&mut d);
    assert_eq!(f.differ, 0, "panned");
    assert!(!drawn_area(&f).0);
}

#[test]
fn a_zooming_canvass_layers_say_so_until_it_settles_then_all_of_it_is_drawn_again() {
    let mut d = desk();
    big_canvas(&mut d);
    let zooming = |l: &crate::scene::DrawList| l.layers.iter().filter(|l| l.zooming > 0).count();
    assert_eq!(zooming(&d.draw_list()), 0);
    d.input(Input::Pinch { scale: 1.1 });
    let moving = d.draw_list();
    assert!(zooming(&moving) > 0);
    // Only what's drawn through the canvas.
    assert!(moving.layers.iter().all(|l| l.zooming == 0 || l.transform.is_some()));
    d.tick(Instant::now() + ZOOM_SETTLES + Duration::from_millis(10));
    let still = d.draw_list();
    assert_eq!(zooming(&still), 0);
    let mut out = Vec::new();
    for (a, b) in moving.layers.iter().zip(&still.layers).filter(|(a, _)| a.zooming > 0) {
        crate::damage::layer_diff(a, b, &mut out);
    }
    assert!(out.iter().any(|r| r.w > 400.0 && r.h > 300.0), "{out:?}");
}

#[test]
fn a_canvas_that_stops_zooming_is_drawn_again_until_none_of_it_is_soft() {
    let mut d = desk();
    big_canvas(&mut d);
    d.input(Input::Pinch { scale: 1.1 });
    let zooming = |d: &mut Desktop| d.draw_list().layers.iter().map(|l| l.zooming).max().unwrap();
    assert_eq!(zooming(&mut d), 1);
    // Counted from the zoom itself: on a slow machine, now is some way past it.
    let start = *d.zooming.values().next().unwrap();
    let at = |ms| start + Duration::from_millis(ms);
    d.set_soft(true);
    d.tick(at(20));
    assert_eq!(zooming(&mut d), 1, "still moving, for all it knows");
    // Stopped: each frame differs from the last, past when it would settle.
    for (n, ms) in [(2, 60), (3, 76), (4, 200), (5, 216)] {
        d.tick(at(ms));
        assert_eq!(zooming(&mut d), n);
        assert!(d.next_wake(at(ms)) <= at(ms + 16));
    }
    d.set_soft(false);
    d.tick(at(232));
    assert_eq!(zooming(&mut d), 0);
    // One that never gets sharp settles anyway.
    d.input(Input::Pinch { scale: 1.1 });
    d.set_soft(true);
    d.tick(Instant::now() + Duration::from_secs(3));
    assert_eq!(zooming(&mut d), 0);
}
