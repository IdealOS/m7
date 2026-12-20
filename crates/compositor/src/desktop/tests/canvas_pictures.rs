//! Canvases' pictures (see [`crate::canvas_cache`]): a canvas with many children
//! is shown from a picture kept between frames, which must show what drawing it
//! whole would.

use super::*;
use crate::headless::Offscreen;
use crate::render::FrameStats;
use crate::scene::Rgba;

/// Children in the test canvas: enough for it to be kept as a picture.
const CHILDREN: usize = 600;

/// A window holding a 600 by 400 canvas at zoom 0.5 with [`CHILDREN`] children
/// in a grid 40 wide, 60 apart (2,400 by 900, more than the 1,200 by 800 shown): rounded rects of a few colours, every seventh
/// a label, and a path after them (a path over text starts a part of its own).
/// Returns the window, the canvas and the first child.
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

/// A renderer keeping pictures, and one drawing every canvas whole, the size of
/// the desktop. `None` (the test skips) without a GPU.
fn renderers() -> Option<(Offscreen, Offscreen)> {
    let make = || Offscreen::new(1280, 800, wgpu::TextureFormat::Rgba8UnormSrgb);
    let kept = match make() {
        Ok(t) => t,
        Err(e) if e.starts_with("no GPU adapter") => {
            eprintln!("skipping: {e}");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let mut whole = make().unwrap();
    whole.set_keep_canvases(false);
    Some((kept, whole))
}

/// The desktop drawn by `t`: its pixels and what drawing it cost.
fn shot(t: &mut Offscreen, d: &mut Desktop) -> (Vec<u8>, FrameStats) {
    let list = d.draw_list();
    let mut pixels = Vec::new();
    let stats = t.render(&list, 1.0, Rgba::BLACK, None, |row| pixels.extend_from_slice(row)).unwrap();
    (pixels, stats)
}

/// How many pixels differ by more than rounding (a picture keeps premultiplied
/// colour in 8 bits, so soft edges can come out a level or two off).
fn differ(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    a.chunks(4)
        .zip(b.chunks(4))
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 3))
        .count()
}

/// Draw the desktop both ways and check they match; returns what the kept one
/// cost.
fn same_both_ways(kept: &mut Offscreen, whole: &mut Offscreen, d: &mut Desktop, what: &str) -> FrameStats {
    let (got, stats) = shot(kept, d);
    let (want, _) = shot(whole, d);
    let n = differ(&got, &want);
    assert_eq!(n, 0, "{what}: {n} pixels differ from drawing it whole");
    stats
}

#[test]
fn a_panned_canvas_shows_what_drawing_it_whole_does_drawing_only_the_strips() {
    let mut d = desk();
    big_canvas(&mut d);
    let Some((mut kept, mut whole)) = renderers() else { return };
    let first = same_both_ways(&mut kept, &mut whole, &mut d, "first frame");
    assert!(first.pictures > 0, "the picture is drawn the first time");
    let mut most = 0;
    // Each pan further than the children drawn past the edge (culling keeps 64
    // document units, 32 px at this zoom), so each brings new ones into view.
    for step in 0..6 {
        d.input(Input::Scroll { dx: 45.0, dy: 10.0 });
        let stats = same_both_ways(&mut kept, &mut whole, &mut d, &format!("pan {step}"));
        most = most.max(stats.pictures);
    }
    // A pan draws the children in the strip it brings into view, not all of them.
    assert!(most < first.pictures / 2, "pans drew {most}, the first frame {}", first.pictures);
    // Sideways too, and back.
    for (dx, dy) in [(50.0, 0.0), (-50.0, -45.0)] {
        d.input(Input::Scroll { dx, dy });
        same_both_ways(&mut kept, &mut whole, &mut d, &format!("pan by {dx}, {dy}"));
    }
}

#[test]
fn a_view_still_in_the_picture_draws_nothing_into_it() {
    let mut d = desk();
    big_canvas(&mut d);
    let Some((mut kept, mut whole)) = renderers() else { return };
    same_both_ways(&mut kept, &mut whole, &mut d, "first frame");
    // Away and back: what's shown again is still in the picture.
    d.input(Input::Scroll { dx: 0.0, dy: 30.0 });
    shot(&mut kept, &mut d);
    d.input(Input::Scroll { dx: 0.0, dy: -30.0 });
    let back = same_both_ways(&mut kept, &mut whole, &mut d, "back");
    assert!(back.pictures > 0, "the strip that left was let go, so it's drawn again");
    // Drawn again with nothing changed: the picture is shown as it is.
    let (got, stats) = shot(&mut kept, &mut d);
    assert_eq!(stats.pictures, 0, "the same view again draws nothing");
    let (want, _) = shot(&mut whole, &mut d);
    assert_eq!(differ(&got, &want), 0);
}

#[test]
fn panning_past_the_pictures_margin_moves_it_and_still_matches() {
    let mut d = desk();
    big_canvas(&mut d);
    let Some((mut kept, mut whole)) = renderers() else { return };
    same_both_ways(&mut kept, &mut whole, &mut d, "first frame");
    // Well past the 256 px margin, in steps: the picture moves round the view.
    for step in 0..8 {
        d.input(Input::Scroll { dx: 70.0, dy: 50.0 });
        same_both_ways(&mut kept, &mut whole, &mut d, &format!("step {step}"));
    }
    // And a jump far beyond it.
    d.input(Input::Scroll { dx: -900.0, dy: -700.0 });
    same_both_ways(&mut kept, &mut whole, &mut d, "jump back");
}

#[test]
fn a_child_changing_is_drawn_again_in_the_picture() {
    let mut d = desk();
    let (w, _, _) = big_canvas(&mut d);
    let Some((mut kept, mut whole)) = renderers() else { return };
    same_both_ways(&mut kept, &mut whole, &mut d, "first frame");
    // A child set, one removed and one added, with no pan.
    commit(&mut d, 8, w, json!([{"op": "set", "id": 11, "props": {"color": "#a21caf"}}]));
    same_both_ways(&mut kept, &mut whole, &mut d, "a child's colour");
    commit(&mut d, 9, w, json!([{"op": "destroy", "id": 12}]));
    same_both_ways(&mut kept, &mut whole, &mut d, "a child removed");
    commit(
        &mut d,
        10,
        w,
        json!([
            {"op": "create", "id": 5000, "type": "rect", "props": {"x": 90, "y": 10, "w": 30, "h": 30, "color": "#0e7490"}},
            {"op": "insert", "parent": 2, "child": 5000, "index": 3}
        ]),
    );
    same_both_ways(&mut kept, &mut whole, &mut d, "a child added");
    // And a label's text, while panning.
    commit(&mut d, 11, w, json!([{"op": "set", "id": 17, "props": {"text": "changed"}}]));
    d.input(Input::Scroll { dx: 0.0, dy: 20.0 });
    same_both_ways(&mut kept, &mut whole, &mut d, "a label's text, panned");
}

#[test]
fn a_child_animating_shows_each_step_not_a_stale_one() {
    let mut d = desk();
    let (_, _, first) = big_canvas(&mut d);
    let Some((mut kept, mut whole)) = renderers() else { return };
    let second = first + 1;
    same_both_ways(&mut kept, &mut whole, &mut d, "first frame");
    d.scene.animate_from(
        second,
        "color",
        crate::anim::Val::Color(Rgba([255, 255, 0, 255])),
        Duration::from_millis(400),
        crate::anim::Ease::Linear,
    );
    let start = Instant::now();
    for ms in [0, 100, 200, 300, 500] {
        d.tick(start + Duration::from_millis(ms));
        same_both_ways(&mut kept, &mut whole, &mut d, &format!("{ms} ms in"));
    }
}

#[test]
fn a_pinch_shows_the_picture_scaled_then_sharp_once_it_settles() {
    let mut d = desk();
    let (_, c, _) = big_canvas(&mut d);
    let Some((mut kept, mut whole)) = renderers() else { return };
    same_both_ways(&mut kept, &mut whole, &mut d, "first frame");
    // Zooming in: the picture shown scaled, nothing drawn into it.
    d.input(Input::Pinch { scale: 1.25 });
    assert_eq!(prop(&d, c, "_zooming"), json!(true));
    let (_, stats) = shot(&mut kept, &mut d);
    assert_eq!(stats.pictures, 0, "zooming in shows the picture scaled");
    d.input(Input::Pinch { scale: 1.2 });
    shot(&mut kept, &mut d);
    // Stopped: drawn sharp at the new zoom, as drawing it whole does.
    d.tick(Instant::now() + ZOOM_SETTLES + Duration::from_millis(10));
    assert_eq!(prop(&d, c, "_zooming"), json!(false));
    let settled = same_both_ways(&mut kept, &mut whole, &mut d, "settled");
    assert!(settled.pictures > 0, "drawn again at the new zoom");
    // Zooming out draws only what comes into view round the picture.
    d.input(Input::Pinch { scale: 0.9 });
    let (_, stats) = shot(&mut kept, &mut d);
    assert!(stats.pictures < settled.pictures, "{} against {}", stats.pictures, settled.pictures);
    // Past twice the picture's zoom it's drawn again, without waiting.
    d.input(Input::Pinch { scale: 3.0 });
    let (_, stats) = shot(&mut kept, &mut d);
    assert!(stats.pictures > 0, "drawn again past the drift");
    d.tick(Instant::now() + ZOOM_SETTLES + Duration::from_millis(10));
    same_both_ways(&mut kept, &mut whole, &mut d, "settled again");
}

#[test]
fn the_desktop_wakes_to_settle_a_zoom() {
    let mut d = desk();
    let (_, c, _) = big_canvas(&mut d);
    let now = Instant::now();
    d.input(Input::Pinch { scale: 1.1 });
    assert!(d.next_wake(now) <= now + ZOOM_SETTLES + Duration::from_millis(5));
    d.tick(now + ZOOM_SETTLES + Duration::from_millis(5));
    assert_eq!(prop(&d, c, "_zooming"), json!(false));
}

/// A zoom settling changes no item, only how the canvas is drawn from its
/// picture: the screen still has to be redrawn there, or the sharp picture
/// never shows.
#[test]
fn a_zoom_settling_damages_the_canvas_on_screen() {
    let mut d = desk();
    let (_, c, _) = big_canvas(&mut d);
    let mut damage = crate::damage::DamageTracker::new(1);
    d.input(Input::Pinch { scale: 1.1 });
    damage.next_frame(&d.draw_list(), (1280.0, 800.0));
    assert_eq!(damage.next_frame(&d.draw_list(), (1280.0, 800.0)), Some(vec![]), "nothing changed yet");
    d.tick(Instant::now() + ZOOM_SETTLES + Duration::from_millis(10));
    // What shows of it: the window is smaller than the canvas.
    let (rect, clip) = d.scene.screen_rects()[&c];
    let at = rect.intersect(&clip);
    let region = damage.next_frame(&d.draw_list(), (1280.0, 800.0));
    let covers =
        |r: &Rect| r.x <= at.x && r.y <= at.y && r.x + r.w >= at.x + at.w && r.y + r.h >= at.y + at.h;
    assert!(region.as_ref().is_none_or(|rects| rects.iter().any(covers)), "{region:?} against {at:?}");
}

/// A picture not shown for a while (its window animating, say) is kept, and
/// what changed meanwhile is drawn again when it shows.
#[test]
fn a_picture_kept_while_not_shown_catches_up_when_it_shows_again() {
    let mut d = desk();
    let (w, _, _) = big_canvas(&mut d);
    let Some((mut kept, mut whole)) = renderers() else { return };
    same_both_ways(&mut kept, &mut whole, &mut d, "first frame");
    let empty = crate::scene::DrawList::default();
    for _ in 0..3 {
        kept.render(&empty, 1.0, Rgba::BLACK, None, |_| {}).unwrap();
    }
    commit(&mut d, 8, w, json!([{"op": "set", "id": 11, "props": {"color": "#a21caf"}}]));
    d.input(Input::Scroll { dx: 0.0, dy: 20.0 });
    let back = same_both_ways(&mut kept, &mut whole, &mut d, "shown again");
    assert!(back.pictures < 200, "kept, not drawn whole again: {}", back.pictures);
}

/// A canvas's picture is filled with the opaque colour under it (here the
/// window's body), so it hides that, which isn't drawn; round it (the window's
/// border and rounded corners) the canvas is drawn as before. The same pixels
/// shown as drawing it whole.
#[test]
fn an_opaque_picture_hides_the_background_under_it() {
    let mut d = desk();
    big_canvas(&mut d);
    let Some((mut kept, mut whole)) = renderers() else { return };
    same_both_ways(&mut kept, &mut whole, &mut d, "first frame");
    d.input(Input::Scroll { dx: 0.0, dy: 30.0 });
    let (got, stats) = shot(&mut kept, &mut d);
    let (want, all) = shot(&mut whole, &mut d);
    assert_eq!(differ(&got, &want), 0);
    // The window's body under the canvas isn't shaded: little more than one
    // screenful in all (the backdrop under the window, the window's chrome),
    // where with it a tenth more is.
    let screen = 1280.0 * 800.0;
    assert!(
        (stats.shaded as f64) < screen * 1.05,
        "shaded {} kept against {} whole",
        stats.shaded,
        all.shaded
    );
}
