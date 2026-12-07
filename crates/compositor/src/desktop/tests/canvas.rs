//! Canvases: panned and zoomed by the compositor, drawn through one view.

use super::*;
use crate::scene::{DrawList, Layer};
use crate::transform::Affine;

/// A window holding a 400 by 260 canvas (props `extra` added) with a 40 by 20
/// rect at (100, 50) in its document. Returns the window, the canvas and the rect.
fn canvas(d: &mut Desktop, extra: Value) -> (u64, NodeId, NodeId) {
    let mut props = json!({"x": 0, "y": 0, "w": 400, "h": 260});
    props.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let ops = json!([
        {"op": "create", "id": 2, "type": "canvas", "props": props},
        {"op": "create", "id": 3, "type": "rect", "props": {"x": 100, "y": 50, "w": 40, "h": 20, "color": "#ff0000"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0}
    ]);
    let w = open(d, 7, ops);
    let (c, r) = (global(d, w, 2), global(d, w, 3));
    d.relayout();
    (w, c, r)
}

fn rect_of(d: &Desktop, node: NodeId) -> Rect {
    d.scene.screen_rects()[&node].0
}

/// The layer the canvas's children draw in (when the view isn't the home one,
/// where they draw like a group's).
fn canvas_layer(list: &DrawList) -> &Layer {
    list.layers.iter().find(|l| l.transform.is_some()).expect("a layer drawn through the view")
}

/// Where the 40 by 20 red rect's corner lands on screen, if it's drawn.
fn red_corner(d: &mut Desktop) -> Option<(f32, f32)> {
    let list = d.draw_list();
    list.layers.iter().find_map(|l| {
        let q = l.quads.iter().find(|q| q.rect.w == 40.0 && q.rect.h == 20.0)?;
        Some(l.transform.unwrap_or(Affine::IDENTITY).apply(q.rect.x, q.rect.y))
    })
}

fn near(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
}

fn views(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "view").map(|(_, _, v)| v).collect()
}

#[test]
fn a_canvas_pans_with_scrolling_and_zooms_about_the_pointer() {
    let mut d = desk();
    let (_, c, _) = canvas(&mut d, json!({}));
    let at = rect_of(&d, c);
    assert!(near(red_corner(&mut d).unwrap(), (at.x + 100.0, at.y + 50.0)), "at zoom 1, where it says");
    let pointer = (at.x + 200.0, at.y + 100.0);
    d.input(Input::MotionTo { x: pointer.0, y: pointer.1 });

    // Scrolling pans, and the app hears where to.
    let out = d.input(Input::Scroll { dx: 10.0, dy: 20.0 }).1;
    assert_eq!(views(&out), vec![json!({"x": 10.0, "y": 20.0, "zoom": 1.0})]);
    assert!(near(red_corner(&mut d).unwrap(), (at.x + 90.0, at.y + 30.0)));

    // A pinch zooms about the pointer: the document point under it stays put.
    let out = d.input(Input::Pinch { scale: 2.0 }).1;
    let [v] = &views(&out)[..] else { panic!("{out:?}") };
    assert_eq!(v["zoom"], 2.0);
    // The rect's corner was 110, 70 left of and above the pointer; twice that now.
    assert!(near(red_corner(&mut d).unwrap(), (pointer.0 - 220.0, pointer.1 - 140.0)));

    // So does Ctrl+scroll: away from you zooms in, toward you out.
    d.input(Input::Modifiers(Mods { ctrl: true, ..Mods::default() }));
    let out = d.input(Input::Scroll { dx: 0.0, dy: 48.0 }).1;
    let [v] = &views(&out)[..] else { panic!("{out:?}") };
    let zoom = v["zoom"].as_f64().unwrap();
    assert!(zoom < 2.0 && zoom > 1.5, "{zoom}");
    let out = d.input(Input::Scroll { dx: 0.0, dy: -48.0 }).1;
    assert!((views(&out)[0]["zoom"].as_f64().unwrap() - 2.0).abs() < 0.01);
}

#[test]
fn zoom_keeps_to_the_canvas_limits() {
    let mut d = desk();
    let (_, c, _) = canvas(&mut d, json!({"zoom_max": 4}));
    let at = rect_of(&d, c);
    d.input(Input::MotionTo { x: at.x + 10.0, y: at.y + 10.0 });
    d.input(Input::Pinch { scale: 3.0 });
    d.input(Input::Pinch { scale: 3.0 });
    assert_eq!(prop(&d, c, "_view")["zoom"], 4.0);
    // At the limit, more says nothing.
    assert!(views(&d.input(Input::Pinch { scale: 3.0 }).1).is_empty());
}

#[test]
fn moving_the_view_draws_the_same_items_through_a_new_transform() {
    let mut d = desk();
    let (_, c, _) = canvas(&mut d, json!({}));
    let at = rect_of(&d, c);
    d.input(Input::MotionTo { x: at.x + 50.0, y: at.y + 50.0 });
    d.input(Input::Scroll { dx: 5.0, dy: 7.0 });
    let before = d.draw_list();
    d.input(Input::Scroll { dx: -20.0, dy: 3.0 });
    d.input(Input::Pinch { scale: 1.5 });
    let after = d.draw_list();
    let (b, a) = (canvas_layer(&before), canvas_layer(&after));
    // Only what each is clipped to, in the document, moves with the view.
    let unclipped = |l: &Layer| {
        l.quads
            .iter()
            .map(|q| crate::scene::QuadItem { clip: Rect::INFINITE, ..q.clone() })
            .collect::<Vec<_>>()
    };
    assert_eq!(unclipped(a), unclipped(b), "the same geometry");
    assert_ne!(a.transform, b.transform, "seen another way");
}

#[test]
fn children_out_of_view_are_not_drawn() {
    let mut d = desk();
    let (w, c, _) = canvas(&mut d, json!({}));
    let mut ops = Vec::new();
    for i in 0..50u64 {
        let id = 100 + i;
        let at = json!({"x": 5000 + i * 50, "y": 5000, "w": 30, "h": 30, "color": "#00ff00"});
        ops.push(json!({"op": "create", "id": id, "type": "rect", "props": at}));
        ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i + 1}));
    }
    commit(&mut d, 9, w, Value::Array(ops));
    let drawn = |d: &mut Desktop| {
        let list = d.draw_list();
        list.layers.iter().flat_map(|l| &l.quads).filter(|q| q.rect.w == 30.0).count()
    };
    assert_eq!(drawn(&mut d), 0, "far off: culled");
    commit(
        &mut d,
        10,
        w,
        json!([{"op": "set", "id": 2, "props": {"view": {"x": 4900, "y": 4900, "zoom": 1}}}]),
    );
    // 400 px across shows the first few, and those within the margin past it.
    let n = drawn(&mut d);
    assert!((6..=12).contains(&n), "{n}");
    // Zoomed out, every one.
    commit(
        &mut d,
        11,
        w,
        json!([{"op": "set", "id": 2, "props": {"view": {"x": 4900, "y": 4900, "zoom": 0.1}}}]),
    );
    assert_eq!(drawn(&mut d), 50);
    assert_eq!(prop(&d, c, "_view")["zoom"], 0.1, "the app's view replaces the pointer's");
}

#[test]
fn a_page_fits_its_canvas_and_does_not_pan_or_zoom() {
    let mut d = desk();
    let (w, c, _) = canvas(&mut d, json!({"page": [1600, 900]}));
    let at = rect_of(&d, c);
    // 400 / 1600 is the tighter fit: a quarter, with bars above and below.
    let bar = (260.0 - 900.0 * 0.25) / 2.0;
    assert!(near(red_corner(&mut d).unwrap(), (at.x + 25.0, at.y + bar + 12.5)));
    d.input(Input::MotionTo { x: at.x + 50.0, y: at.y + 50.0 });
    assert!(views(&d.input(Input::Scroll { dx: 0.0, dy: 30.0 }).1).is_empty());
    assert!(views(&d.input(Input::Pinch { scale: 2.0 }).1).is_empty());
    // Grown, it still fits.
    commit(&mut d, 9, w, json!([{"op": "set", "id": 2, "props": {"w": 800, "h": 600}}]));
    d.relayout();
    let at = rect_of(&d, c);
    let bar = (600.0 - 900.0 * 0.5) / 2.0;
    assert!(near(red_corner(&mut d).unwrap(), (at.x + 50.0, at.y + bar + 25.0)));
}

#[test]
fn clicks_land_on_what_the_view_shows_there() {
    let mut d = desk();
    let (w, c, _) = canvas(&mut d, json!({"view": {"x": 50, "y": 0, "zoom": 2}}));
    let ops = json!([
        {"op": "create", "id": 4, "type": "button", "props": {"label": "Go", "x": 100, "y": 100, "w": 60, "h": 30}},
        {"op": "insert", "parent": 2, "child": 4, "index": 1},
        {"op": "listen", "id": 4, "events": ["click"]}
    ]);
    commit(&mut d, 9, w, ops);
    d.relayout();
    let at = rect_of(&d, c);
    // Document (130, 115), the button's middle, is at ((130 - 50) * 2, 115 * 2) on the canvas.
    let out = click(&mut d, (at.x + 160.0, at.y + 230.0));
    assert!(events(&out).iter().any(|(n, e, _)| *n == 4 && e == "click"), "{:?}", events(&out));
}
