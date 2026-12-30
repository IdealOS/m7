//! A scroll view on a display plane (see [`crate::scroll_plane`]): what the screen
//! shows, the frame with the plane's picture over it, must be what drawing it all
//! on the GPU shows. The frame is drawn as the KMS backend draws it: only its
//! damage, and never what the plane covers, so what's under the plane is stale.

use super::*;
use crate::alias::PxRect;
use crate::canvas_plane::{self, Lift, Picture, Plan};
use crate::damage::DamageTracker;
use crate::headless::Offscreen;
use crate::pictures::{Buffers, Choice, choose, free, next};
use crate::scene::{DrawList, Layer, Rgba};
use crate::scroll_plane;

const SCREEN: (u32, u32) = (1280, 800);
/// The picture's buffer: as wide as what's shown, and about 1.6 times as tall.
const BUFFER: (u32, u32) = (960, 1088);
/// The view's height in these tests is a little under this.
const VIEW: f32 = 640.0;

/// A window of 940 by 700 holding `ops` (node 2 fills it), the pointer over it.
pub(super) fn big_window(d: &mut Desktop, ops: Value) -> (u64, NodeId) {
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
pub(super) fn tiles(rows: u64) -> Value {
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
    /// The plane's, what each holds, and the one on screen with the part shown.
    buffers: [Offscreen; 3],
    pictures: [Option<Picture>; 3],
    on: Option<(usize, PxRect)>,
    /// The one shown before it, and whether the last frame took that off: as on the
    /// Pi, that frame's flip is always still pending.
    previous: Option<usize>,
    left: bool,
    /// How far down it was scrolled.
    was: f32,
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
    /// The area drawn into the next picture.
    ready: f32,
    /// It went on to another picture, which may not have been whole yet.
    switched: bool,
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
        let frame = make(SCREEN).unwrap();
        let buffers = [0; 3].map(|_| make(BUFFER).unwrap());
        let (pictures, damage) = ([None, None, None], DamageTracker::new(1));
        Some(Screen {
            gpu,
            frame,
            buffers,
            pictures,
            on: None,
            previous: None,
            left: false,
            was: 0.0,
            damage,
        })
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
        let (mut ready, was) = (0.0, self.on.map(|(i, _)| i));
        let plane = lift.map(|lift| {
            let (i, plan) = match self.with_buffers(|b| choose(b, &lift, 1.0)) {
                Choice::Show(i) => (i, None),
                Choice::Draw(i, plan) => (i, Some(plan)),
                Choice::Fallback => panic!("a scroll view never zooms out"),
            };
            let drawn = plan.map(|plan| self.picture(i, &plan, &lift));
            let shown = canvas_plane::show(self.pictures[i].as_ref().unwrap(), &lift, 1.0);
            // What's on screen, read back before the next picture's piece is drawn.
            let mut pixels = Vec::new();
            let nothing = DrawList { layers: vec![Layer::default()], ..DrawList::default() };
            self.buffers[i]
                .render(&nothing, 1.0, lift.fill, Some(&none), |r| pixels.extend_from_slice(r))
                .unwrap();
            self.left = was.is_some_and(|w| w != i);
            if self.left {
                self.previous = was;
            }
            self.on = Some((i, shown.0.map(|v| v as u32)));
            over = Some((lift.inner, pixels, shown));
            let y = lift.shown().y;
            let moved = y - std::mem::replace(&mut self.was, y);
            if let Some((i, plan)) = self.with_buffers(|b| next(b, &lift, moved)) {
                ready = self.picture(i, &plan, &lift).1;
            }
            drawn.unwrap_or((false, 0.0))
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
        let switched = self.on.map(|(i, _)| i) != was;
        Frame { plane, drawn, differ, ready, switched }
    }

    fn with_buffers<T>(&self, f: impl FnOnce(&Buffers) -> T) -> T {
        let pictures: Vec<Option<&Picture>> = self.pictures.iter().map(Option::as_ref).collect();
        let showing = self.on.map(|(i, _)| i);
        let free = free(3, showing, self.previous, self.previous.filter(|_| self.left));
        let seen: Vec<PxRect> = self.on.iter().map(|&(_, r)| r).collect();
        f(&Buffers { pictures: &pictures, showing, free: &free, seen: &seen, aliased: true, size: BUFFER })
    }

    /// Draw `plan` into buffer `i`: whether it's a new picture, and the area drawn.
    fn picture(&mut self, i: usize, plan: &Plan, lift: &Lift) -> (bool, f32) {
        let Plan::Draw { origin, zoom, fresh, rects, .. } = plan else { panic!("{plan:?}") };
        let at = match &self.pictures[i] {
            Some(p) if !fresh => p.clone(),
            _ => Picture::blank(lift, BUFFER, *origin, *zoom),
        };
        let (part, parts) = at.drawing(&lift.layers, rects, true);
        if parts.as_ref().is_none_or(|p| !p.is_empty()) {
            let damage: Option<Vec<Rect>> =
                parts.map(|parts| parts.iter().map(|&p| crate::alias::logical(p, 1.0)).collect());
            self.buffers[i].render(&part, 1.0, lift.fill, damage.as_deref(), |_| {}).unwrap();
        }
        self.pictures[i] = canvas_plane::drawn(self.pictures[i].take(), plan, lift, BUFFER);
        (*fresh, rects.iter().map(Rect::area).sum())
    }
}

pub(super) fn wheel(d: &mut Desktop, dy: f32) {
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
        assert!(fresh || f.switched || area <= strip, "step {i} by {dy} drew {area} px into its picture");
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

/// Scrolling steadily, down then back up past where it began, only the first step
/// draws a view's worth: the next picture is drawn a piece a step, and is whole by
/// the time it's shown.
#[test]
fn no_step_of_a_steady_scroll_draws_a_whole_picture() {
    let mut d = desk();
    big_window(&mut d, tiles(120));
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    let view = 940.0 * VIEW;
    let mut switches = 0;
    for (i, dy) in [48.0; 60].into_iter().chain([-48.0; 70]).enumerate() {
        wheel(&mut d, dy);
        let f = s.frame(&mut d);
        assert_eq!(f.differ, 0, "step {i}: {f:?}");
        let (fresh, area) = f.plane.unwrap_or_else(|why| panic!("step {i}: {why}"));
        assert!(i == 0 || (!fresh && area < view * 0.25), "step {i} drew {area} px: {f:?}");
        assert!(f.ready < view * 0.45, "step {i} got {} px ready", f.ready);
        switches += usize::from(f.switched);
    }
    assert!(switches > 10, "it went through {switches} pictures");
}

/// Scrolling back and forth over the end of a picture goes back to the one just left,
/// though a flip is always pending.
#[test]
fn turning_back_draws_no_whole_picture() {
    let mut d = desk();
    big_window(&mut d, tiles(120));
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    check_steps(&mut d, &mut s, &[160.0; 6]);
    let mut switches = 0;
    for i in 0..54 {
        wheel(&mut d, if i / 9 % 2 == 0 { 72.0 } else { -72.0 });
        let f = s.frame(&mut d);
        assert_eq!(f.differ, 0, "step {i}: {f:?}");
        let (fresh, area) = f.plane.unwrap_or_else(|why| panic!("step {i}: {why}"));
        assert!(!fresh && area < 940.0 * VIEW * 0.25, "step {i} drew {area} px: {f:?}");
        switches += usize::from(f.switched);
    }
    assert!(switches >= 5, "it went to another picture {switches} times");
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

/// An app makes and drops a list's rows past its ends as it scrolls: nothing to draw.
#[test]
fn rows_made_and_dropped_out_of_sight_draw_nothing() {
    let mut d = desk();
    let (w, _) = big_window(&mut d, rows(json!({})));
    let Some(mut s) = Screen::new() else { return };
    s.frame(&mut d);
    check_steps(&mut d, &mut s, &[48.0, 480.0, 48.0]);
    let ops = json!([
        {"op": "destroy", "id": 100}, {"op": "destroy", "id": 101},
        {"op": "create", "id": 300, "type": "label", "props": {"text": "Another", "index": 120}},
        {"op": "insert", "parent": 2, "child": 300, "index": 0},
    ]);
    commit(&mut d, 20, w, ops);
    d.relayout();
    let f = s.frame(&mut d);
    assert_eq!((f.differ, f.plane, f.drawn), (0, Ok((false, 0.0)), 0.0));
}

/// Mail's list as the SDK's `virtualList` keeps it: rows are made three past each end
/// of what shows and dropped past that, a commit after the wheel step that moved it,
/// and a new row goes in before the others.
struct MailList {
    window: u64,
    made: std::collections::BTreeSet<u64>,
    /// The next commit's request id.
    request: u64,
}

const MAIL_ROW: f32 = 56.0;

impl MailList {
    /// The list, with `more` props.
    fn open(d: &mut Desktop, plane: bool, more: Value) -> (MailList, NodeId) {
        let mut p = json!({"count": 400, "row_height": MAIL_ROW, "grow": 1, "selectable": "multiple"});
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let ops = json!([
            {"op": "create", "id": 2, "type": "vlist", "props": p},
            {"op": "create", "id": 3, "type": "vstack", "props": {"w": 940, "h": 700}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]);
        let (window, view) = big_window(d, ops);
        d.scene.set_scroll_plane(plane);
        let mut list = MailList { window, made: Default::default(), request: 100 };
        list.make_rows(d, view);
        (list, view)
    }

    /// Make and drop rows for where the list is. Returns whether it had to.
    fn make_rows(&mut self, d: &mut Desktop, view: NodeId) -> bool {
        let first = (prop(d, view, "_scroll").as_f64().unwrap_or(0.0) as f32 / MAIL_ROW) as u64;
        let shows = (VIEW / MAIL_ROW).ceil() as u64 + 1;
        let want: std::collections::BTreeSet<u64> =
            (first.saturating_sub(3)..=(first + shows + 3).min(399)).collect();
        let id = |i: u64| 1000 + i * 10;
        let mut ops: Vec<Value> =
            self.made.difference(&want).map(|&i| json!({"op": "destroy", "id": id(i)})).collect();
        for &i in want.difference(&self.made) {
            let row = id(i);
            let kids = [
                json!({"op": "create", "id": row + 1, "type": "rect", "props": {
                    "w": 32, "h": 32, "radius": 16, "color": "#1d4ed8"}}),
                json!({"op": "create", "id": row + 2, "type": "label", "props": {"text": format!("Sender {i}"), "w": 180}}),
                json!({"op": "create", "id": row + 3, "type": "label", "props": {"text": format!("About matter {i}")}}),
            ];
            ops.push(json!({"op": "create", "id": row, "type": "hstack", "props": {"gap": 10, "padding": 8, "index": i}}));
            for (n, kid) in kids.into_iter().enumerate() {
                ops.push(json!({"op": "insert", "parent": row, "child": kid["id"], "index": n}));
                let at = ops.len() - 1;
                ops.insert(at, kid);
            }
            ops.push(json!({"op": "insert", "parent": 2, "child": row, "index": 0}));
        }
        if ops.is_empty() {
            return false;
        }
        self.made = want;
        self.request += 1;
        commit(d, self.request, self.window, Value::Array(ops));
        d.relayout();
        true
    }
}

/// Drawn on the GPU or on the plane, the app making and dropping rows out of sight
/// after a wheel step draws nothing more (#1306), and what does change still shows.
#[test]
fn rows_made_and_dropped_past_a_mail_lists_ends_draw_nothing() {
    for plane in [false, true] {
        let mut d = desk();
        let (mut list, view) = MailList::open(&mut d, plane, json!({}));
        let Some(mut s) = Screen::new() else { return };
        s.frame(&mut d);
        let (mut commits, mut redraws) = (0, 0);
        for (i, dy) in [48.0; 40].into_iter().chain([-48.0; 32]).enumerate() {
            wheel(&mut d, dy);
            let f = s.frame(&mut d);
            assert_eq!((f.differ, f.plane.is_ok()), (0, plane), "step {i}: {f:?}");
            if list.make_rows(&mut d, view) {
                let f = s.frame(&mut d);
                assert_eq!(f.differ, 0, "step {i}'s rows: {f:?}");
                commits += 1;
                redraws += usize::from(f.drawn > 0.0);
            }
        }
        assert!(commits > 50, "{commits} commits");
        assert_eq!(redraws, 0, "of {commits} commits past the ends (plane: {plane})");
    }
}

/// With rows made and dropped out of sight in the same frame, what changed in sight
/// is drawn: a row's text, the selection, the header, and the scrollbar when the list
/// gets shorter.
#[test]
fn changes_in_sight_are_drawn_with_rows_made_out_of_it() {
    fn columns(title: &str) -> Value {
        json!([{"key": "a", "title": "", "width": 60}, {"key": "b", "title": "From", "width": 200},
            {"key": "c", "title": title, "grow": 1}])
    }
    for plane in [false, true] {
        let mut d = desk();
        let (mut list, view) = MailList::open(&mut d, plane, json!({"columns": columns("Subject")}));
        let Some(mut s) = Screen::new() else { return };
        s.frame(&mut d);
        for _ in 0..12 {
            wheel(&mut d, 48.0);
            list.make_rows(&mut d, view);
            let f = s.frame(&mut d);
            assert_eq!(f.differ, 0, "{f:?}");
        }
        let at = d.scene.screen_rects()[&view].0;
        // An unseen row goes and another comes with each change.
        let swap = |d: &mut Desktop, list: &mut MailList, n: u64| {
            let gone = list.made.pop_first().unwrap();
            commit(
                d,
                900 + n,
                list.window,
                json!([
                    {"op": "destroy", "id": 1000 + gone * 10},
                    {"op": "create", "id": 9000 + n, "type": "label", "props": {"text": "Unseen", "index": 300 + n}},
                    {"op": "insert", "parent": 2, "child": 9000 + n, "index": 0},
                ]),
            );
            d.relayout();
        };
        type Change = fn(&mut Desktop, u64, NodeId, Rect);
        let changes: [(&str, Change); 4] = [
            ("text", |d, w, _, _| {
                commit(d, 950, w, json!([{"op": "set", "id": 1152, "props": {"text": "Someone else"}}]))
            }),
            ("selection", |d, _, _, at| {
                click(d, (at.x + 300.0, at.y + 300.0));
            }),
            ("header", |d, w, _, _| {
                commit(d, 951, w, json!([{"op": "set", "id": 2, "props": {"columns": columns("Matter")}}]));
                d.relayout();
            }),
            ("scrollbar", |d, _, view, _| {
                d.scene.apply(SceneOp::Set { id: view, props: props(json!({"count": 60})) });
                d.relayout();
            }),
        ];
        for (n, (what, change)) in changes.into_iter().enumerate() {
            swap(&mut d, &mut list, n as u64);
            change(&mut d, list.window, view, at);
            let f = s.frame(&mut d);
            assert_eq!(f.differ, 0, "{what} (plane: {plane}): {f:?}");
            let into_picture = f.plane.map_or(0.0, |(_, area)| area);
            let drawn = f.drawn + into_picture;
            assert!(drawn > 0.0, "{what} (plane: {plane}) drew nothing");
            // Nothing near a whole redraw for one row's text.
            assert!(n > 0 || drawn < 940.0 * VIEW * 0.2, "{what} (plane: {plane}) drew {drawn} px");
        }
    }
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
