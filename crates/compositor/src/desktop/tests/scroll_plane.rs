//! A scroll view on a display plane (see [`crate::scroll_plane`]): what the screen
//! shows, the frame with the plane's picture over it, must be what drawing it all
//! on the GPU shows. The frame is drawn as the KMS backend draws it: only its
//! damage, and never what the plane covers, so what's under the plane is stale.

use super::*;
use crate::canvas_plane::{self, Picture, Plan};
use crate::damage::DamageTracker;
use crate::headless::Offscreen;
use crate::scene::Rgba;
use crate::scroll_plane;

const SCREEN: (u32, u32) = (1280, 800);
/// The picture's buffer: as wide as what's shown, and about 1.6 times as tall.
const BUFFER: (u32, u32) = (960, 1088);
/// The view's height in these tests is a little under this.
const VIEW: f32 = 640.0;

/// A window of 940 by 700 holding `ops` (node 2 fills it), the pointer over it.
fn big_window(d: &mut Desktop, ops: Value) -> (u64, NodeId) {
    d.scene.set_scroll_plane(true);
    let out = d.call(request(7, "open_window", json!({"title": "T", "width": 940, "height": 700}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    commit(d, 8, window, ops);
    let frame = d.apps.frame_of(window).unwrap();
    d.scene.end_window_animation(frame);
    d.relayout();
    settle(d);
    let view = global(d, window, 2);
    let at = d.scene.screen_rects()[&view].0;
    d.input(Input::MotionTo { x: at.x + 300.0, y: at.y + 200.0 });
    (window, view)
}

/// A scroll view of `rows` rows, each a coloured tile, a label and a button.
fn tiles(rows: u64) -> Value {
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "scroll", "props": {"grow": 1, "gap": 8, "padding": 12}}),
        json!({"op": "create", "id": 3, "type": "vstack", "props": {"w": 940, "h": 700}}),
        json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 2, "index": 0}),
    ];
    let colours = ["#334155", "#b91c1c", "#15803d", "#1d4ed8"];
    for i in 0..rows {
        let id = 100 + i * 10;
        ops.extend([
            json!({"op": "create", "id": id, "type": "hstack", "props": {"gap": 10}}),
            json!({"op": "create", "id": id + 1, "type": "rect", "props": {
                "w": 90, "h": 40, "radius": 9, "color": colours[i as usize % 4]}}),
            json!({"op": "create", "id": id + 2, "type": "label", "props": {"text": format!("Row {i}")}}),
            json!({"op": "create", "id": id + 3, "type": "button", "props": {"label": format!("Go {i}")}}),
            json!({"op": "insert", "parent": id, "child": id + 1, "index": 0}),
            json!({"op": "insert", "parent": id, "child": id + 2, "index": 1}),
            json!({"op": "insert", "parent": id, "child": id + 3, "index": 2}),
            json!({"op": "insert", "parent": 2, "child": id, "index": i}),
        ]);
    }
    Value::Array(ops)
}

/// A virtual list with `props`, its first 100 rows made.
fn rows(props: Value) -> Value {
    let mut p = json!({"count": 400, "row_height": 28, "grow": 1, "selectable": "multiple"});
    p.as_object_mut().unwrap().extend(props.as_object().unwrap().clone());
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "vlist", "props": p}),
        json!({"op": "create", "id": 3, "type": "vstack", "props": {"w": 940, "h": 700}}),
        json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 2, "index": 0}),
    ];
    for i in 0..100 {
        let id = 100 + i;
        ops.push(json!({"op": "create", "id": id, "type": "label", "props": {
            "index": i, "text": format!("Song number {i}")}}));
        ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
    }
    Value::Array(ops)
}

struct Screen {
    gpu: Offscreen,
    frame: Offscreen,
    buffer: Offscreen,
    picture: Option<Picture>,
    damage: DamageTracker,
}

/// What a frame did.
#[derive(Debug)]
struct Frame {
    /// The area drawn into the picture, and whether it was a new one; or why the
    /// GPU drew it all.
    plane: Result<(bool, f32), &'static str>,
    /// The area of the frame's damage (all of it, if it was drawn whole).
    drawn: f32,
    /// Pixels differing from drawing it all on the GPU.
    differ: usize,
}

impl Screen {
    /// `None` (the test skips) without a GPU.
    fn new() -> Option<Screen> {
        let make = |(w, h)| Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb);
        let gpu = match make(SCREEN) {
            Ok(t) => t,
            Err(e) if e.starts_with("no GPU adapter") => {
                eprintln!("skipping: {e}");
                return None;
            }
            Err(e) => panic!("{e}"),
        };
        let (frame, buffer) = (make(SCREEN).unwrap(), make(BUFFER).unwrap());
        Some(Screen { gpu, frame, buffer, picture: None, damage: DamageTracker::new(1) })
    }

    fn frame(&mut self, d: &mut Desktop) -> Frame {
        let list = d.draw_list();
        let mut want = Vec::new();
        // Drawn with no plane in mind: the frame's list has the view's items made
        // from the picture's.
        let mut plain = d.scene.draw_list_without_plane();
        for i in plain.layers.iter_mut().flat_map(|l| &mut l.images) {
            i.pixels = d.images.get(&i.blob).and_then(|c| c.image.clone());
        }
        self.gpu.render(&plain, 1.0, Rgba::BLACK, None, |r| want.extend_from_slice(r)).unwrap();
        // Nothing to draw: read back what's there.
        let none = [Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }];
        let lift = match d.scene.scrolled() {
            Some((node, why)) => {
                scroll_plane::lift(&list, node).map_err(|w| w.or(why).unwrap_or("not shown"))
            }
            None => Err("nothing scrolled"),
        };
        let mut over = None;
        let plane = lift.map(|lift| {
            let plan = canvas_plane::plan(self.picture.as_ref(), &lift, 1.0, BUFFER);
            let Plan::Draw { origin, zoom, fresh, rects } = &plan else { panic!("{plan:?}") };
            let at = match &self.picture {
                Some(p) if !fresh => p.clone(),
                _ => Picture::blank(&lift, BUFFER, *origin, *zoom),
            };
            let (part, parts) = at.drawing(&lift.layers, rects, true);
            let damage: Option<Vec<Rect>> = parts.map(|parts| {
                if parts.is_empty() {
                    none.to_vec()
                } else {
                    parts.iter().map(|&p| crate::alias::logical(p, 1.0)).collect()
                }
            });
            let mut pixels = Vec::new();
            self.buffer
                .render(&part, 1.0, lift.fill, damage.as_deref(), |r| pixels.extend_from_slice(r))
                .unwrap();
            let area = rects.iter().map(Rect::area).sum();
            self.picture = canvas_plane::drawn(self.picture.take(), &plan, &lift, BUFFER);
            let shown = canvas_plane::show(self.picture.as_ref().unwrap(), &lift, 1.0);
            over = Some((lift.inner, pixels, shown));
            (*fresh, area)
        });
        let screen = (SCREEN.0 as f32, SCREEN.1 as f32);
        let cover = over.as_ref().map(|(inner, ..)| *inner);
        let damage = self.damage.next_frame_under(&list, screen, cover);
        let drawn = damage.as_ref().map_or(screen.0 * screen.1, |r| r.iter().map(Rect::area).sum());
        let region = damage.map(|r| if r.is_empty() { none.to_vec() } else { r });
        let mut got = Vec::new();
        self.frame.render(&list, 1.0, Rgba::BLACK, region.as_deref(), |r| got.extend_from_slice(r)).unwrap();
        if let Some((_, pixels, (src, dest))) = over {
            assert_eq!((src[2] as i32, src[3] as i32), (dest[2], dest[3]), "never scaled");
            let (bw, sw) = (BUFFER.0 as usize, SCREEN.0 as usize);
            for row in 0..dest[3] as usize {
                let from = ((src[1] as usize + row) * bw + src[0] as usize) * 4;
                let to = ((dest[1] as usize + row) * sw + dest[0] as usize) * 4;
                let n = dest[2] as usize * 4;
                got[to..to + n].copy_from_slice(&pixels[from..from + n]);
            }
        }
        let differ = got
            .chunks(4)
            .zip(want.chunks(4))
            .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 3))
            .count();
        Frame { plane, drawn, differ }
    }
}

fn wheel(d: &mut Desktop, dy: f32) {
    d.input(Input::Scroll { dx: 0.0, dy });
}

/// Scroll `d` by each of `steps` and check every frame, and that those that kept
/// their picture drew about the strip that came into view and little else.
fn check_steps(d: &mut Desktop, s: &mut Screen, steps: &[f32]) {
    for (i, &dy) in steps.iter().enumerate() {
        wheel(d, dy);
        let f = s.frame(d);
        assert_eq!(f.differ, 0, "step {i} by {dy}: {f:?}");
        let (fresh, area) = f.plane.unwrap_or_else(|why| panic!("step {i}: {why}"));
        // Rows of 28 px may be drawn twice more: one hovered, and one left.
        let strip = 960.0 * (dy.abs() + 80.0);
        assert!(fresh || area <= strip, "step {i} by {dy} drew {area} px into its picture");
        assert!(f.drawn < 940.0 * VIEW * 0.2, "step {i} by {dy} drew {} px of the frame", f.drawn);
    }
}

#[test]
fn a_scroll_view_on_the_plane_shows_what_drawing_it_does() {
    let mut d = desk();
    big_window(&mut d, tiles(80));
    let Some(mut s) = Screen::new() else { return };
    let f = s.frame(&mut d);
    assert_eq!((f.differ, f.plane), (0, Err("nothing scrolled")), "only once it's scrolled");
    // Down, back up past where it began, and far enough at once for a new picture.
    let steps = [48.0, 48.0, 48.0, -48.0, 144.0, -96.0, 700.0, 48.0, 48.0, -900.0, 48.0];
    check_steps(&mut d, &mut s, &steps);
    // Still: nothing drawn.
    let f = s.frame(&mut d);
    assert_eq!((f.differ, f.plane, f.drawn), (0, Ok((false, 0.0)), 0.0));
}

/// Each row has a picture of its own, so ones past the view are first drawn into
/// the plane's: the GPU hasn't them from the frame.
#[test]
fn images_coming_into_a_scrolled_view_are_drawn_into_its_picture() {
    let mut d = desk();
    let mut ops = tiles(80);
    for op in ops.as_array_mut().unwrap() {
        if op["type"] == "rect" {
            let blob = format!("{:064x}", op["id"].as_u64().unwrap());
            op["type"] = json!("image");
            op["props"] = json!({"w": 90, "h": 40, "blob": blob});
        }
    }
    for i in 0..80u64 {
        let rgba = [(i * 3) as u8, 200, (255 - i * 3) as u8, 255].repeat(8);
        let image = crate::image::Image { width: 4, height: 2, rgba };
        let blob = format!("{:064x}", 101 + i * 10);
        d.images.insert(blob, Cached::frame(Some(std::sync::Arc::new(image)), None, (4, 2), 0));
    }
    let (w, _) = big_window(&mut d, ops);
    for i in 0..80 {
        // As when it has loaded.
        d.set(global(&d, w, 101 + i * 10), json!({"_iw": 4, "_ih": 2, "_px": true}));
    }
    d.relayout();
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    let shown: usize = d.draw_list().layers.iter().map(|l| l.images.len()).sum();
    assert!(shown > 5, "{shown} pictures shown");
    check_steps(&mut d, &mut s, &[48.0, 48.0, 144.0, 48.0, 700.0, 48.0, -900.0, 48.0]);
}

#[test]
fn a_list_on_the_plane_keeps_its_stripes_selection_and_hover() {
    let mut d = desk();
    let (_, list) = big_window(&mut d, rows(json!({"striped": true, "selected": [[3, 5]]})));
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    check_steps(&mut d, &mut s, &[48.0, 48.0, 20.0, -48.0, 600.0, 48.0, -700.0, 48.0]);
    // A click selects a row: only it, and the ones selected before, are drawn.
    let at = d.scene.screen_rects()[&list].0;
    click(&mut d, (at.x + 300.0, at.y + 300.0));
    let f = s.frame(&mut d);
    assert_eq!(f.differ, 0, "{f:?}");
    assert!(matches!(f.plane, Ok((false, area)) if area > 0.0 && area < 940.0 * VIEW * 0.6), "{f:?}");
}

#[test]
fn a_tables_header_stays_in_the_frame() {
    let mut d = desk();
    let columns =
        json!([{"key": "a", "title": "Name", "grow": 1}, {"key": "b", "title": "Time", "width": 90}]);
    big_window(&mut d, rows(json!({"columns": columns})));
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    check_steps(&mut d, &mut s, &[48.0, 48.0, -48.0, 300.0, 48.0]);
}

#[test]
fn a_change_in_a_scrolled_view_is_drawn_into_its_picture() {
    let mut d = desk();
    let (w, _) = big_window(&mut d, tiles(80));
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    check_steps(&mut d, &mut s, &[48.0, 48.0]);
    commit(&mut d, 20, w, json!([{"op": "set", "id": 141, "props": {"color": "#f59e0b"}}]));
    let f = s.frame(&mut d);
    assert_eq!(f.differ, 0, "{f:?}");
    assert!(matches!(f.plane, Ok((false, area)) if area > 0.0 && area < 10_000.0), "only the tile: {f:?}");
    // Rows gone above it move all the rest.
    commit(&mut d, 21, w, json!([{"op": "destroy", "id": 100}, {"op": "destroy", "id": 110}]));
    d.relayout();
    let f = s.frame(&mut d);
    assert_eq!(f.differ, 0, "{f:?}");
}

#[test]
fn a_window_over_a_scrolled_view_puts_it_back_in_the_frame() {
    let mut d = desk();
    let (_, view) = big_window(&mut d, tiles(80));
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    check_steps(&mut d, &mut s, &[48.0, 48.0, 48.0]);
    // Its frame is stale under the plane: all of it is drawn as the plane goes.
    let over = open(&mut d, 30, json!([]));
    settle(&mut d);
    let f = s.frame(&mut d);
    assert_eq!((f.differ, f.plane), (0, Err("something is drawn over it")));
    let frame = d.apps.frame_of(over).unwrap();
    d.scene.apply(SceneOp::Destroy { id: frame });
    // Scrolled on, it's on the plane again.
    let at = d.scene.screen_rects()[&view].0;
    d.input(Input::MotionTo { x: at.x + 300.0, y: at.y + 200.0 });
    wheel(&mut d, 48.0);
    let f = s.frame(&mut d);
    assert_eq!(f.differ, 0, "{f:?}");
    assert!(f.plane.is_ok(), "{f:?}");
}

#[test]
fn a_moved_window_takes_its_plane_along_and_draws_nothing_into_it() {
    let mut d = desk();
    let (w, _) = big_window(&mut d, tiles(80));
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    check_steps(&mut d, &mut s, &[48.0, 48.0]);
    let frame = d.apps.frame_of(w).unwrap();
    for dx in [30.0, 31.0, 90.0] {
        let x = prop(&d, frame, "x").as_f64().unwrap();
        d.scene.apply(SceneOp::Set { id: frame, props: props(json!({"x": x + dx})) });
        let f = s.frame(&mut d);
        assert_eq!((f.differ, f.plane), (0, Ok((false, 0.0))), "moved by {dx}");
    }
}

#[test]
fn what_a_plane_cant_show_stays_on_the_gpu() {
    let Some(mut s) = Screen::new() else { return };
    // A turned group in it draws through a transform.
    let mut d = desk();
    let mut ops = tiles(40);
    let more = json!([
        {"op": "create", "id": 5000, "type": "group", "props": {"w": 80, "h": 80, "rotate": 20}},
        {"op": "create", "id": 5001, "type": "rect", "props": {"x": 5, "y": 5, "w": 20, "h": 20, "color": "#b91c1c"}},
        {"op": "insert", "parent": 5000, "child": 5001, "index": 0},
        {"op": "insert", "parent": 2, "child": 5000, "index": 1},
    ]);
    ops.as_array_mut().unwrap().extend(more.as_array().unwrap().clone());
    big_window(&mut d, ops);
    wheel(&mut d, 48.0);
    let f = s.frame(&mut d);
    assert_eq!((f.differ, f.plane), (0, Err("what's in it has effects, live pictures or a canvas")));
    // Off, nothing is marked.
    d.scene.set_scroll_plane(false);
    wheel(&mut d, 48.0);
    assert_eq!(d.scene.scrolled(), None);
    assert!(d.draw_list().layers.iter().all(|l| l.scroll.is_none()));
}
