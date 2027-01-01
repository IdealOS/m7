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

/// Screen point for (`x`, `y`) in `node`'s own coordinates.
fn on_screen(d: &Desktop, node: NodeId, x: f32, y: f32) -> (f32, f32) {
    d.scene.transform_of(node).apply(x, y)
}

#[test]
fn a_slider_in_a_turned_group_follows_the_pointer_along_its_turned_track() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "group", "props": {"x": 100, "y": 60, "w": 216, "h": 24, "rotate": 90}},
        {"op": "create", "id": 3, "type": "slider", "props": {"w": 216, "h": 24, "min": 0, "max": 100, "step": 1, "value": 0}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0}
    ]);
    let w = open(&mut d, 7, ops);
    let slider = global(&d, w, 3);
    d.relayout();
    let r = rect_of(&d, slider);
    let along = |k: f32| (r.x + 8.0 + k * (r.w - 16.0), r.y + r.h / 2.0);
    // Turned a quarter clockwise, the track runs down the screen.
    let (a, b) = (
        on_screen(&d, slider, along(0.25).0, along(0.25).1),
        on_screen(&d, slider, along(0.75).0, along(0.75).1),
    );
    assert!((a.0 - b.0).abs() < 0.5 && b.1 > a.1 + 50.0, "{a:?} {b:?}");
    let out = press_at(&mut d, a);
    assert_eq!(prop(&d, slider, "value"), 25.0, "{:?}", events(&out));
    move_to(&mut d, b);
    assert_eq!(prop(&d, slider, "value"), 75.0);
    d.input(Input::Button { pressed: false });
}

#[test]
fn a_click_in_a_text_field_on_a_zoomed_canvas_puts_the_caret_where_it_lands() {
    let mut d = desk();
    let (w, _, _) = canvas(&mut d, json!({"view": {"x": 0, "y": 0, "zoom": 2}}));
    let ops = json!([
        {"op": "create", "id": 4, "type": "text_field", "props": {"x": 10, "y": 10, "w": 180, "h": 32, "value": "hello world"}},
        {"op": "insert", "parent": 2, "child": 4, "index": 1}
    ]);
    commit(&mut d, 9, w, ops);
    let field = global(&d, w, 4);
    d.relayout();
    let r = rect_of(&d, field);
    // Far right of the field, in its own coordinates: past the text's end.
    let end = on_screen(&d, field, r.x + r.w - 4.0, r.y + r.h / 2.0);
    click(&mut d, end);
    // The caret's place across the text: past its last letter.
    let caret = |d: &Desktop| prop(d, field, "_caret")[0].as_f64().unwrap();
    assert!(caret(&d) > 60.0, "at the end: {}", caret(&d));
    // Near its left edge: before the first letter.
    let start = on_screen(&d, field, r.x + 2.0, r.y + r.h / 2.0);
    click(&mut d, start);
    assert!(caret(&d) < 1.0, "at the start: {}", caret(&d));
}

#[test]
fn the_wheel_over_a_scroll_view_on_a_canvas_scrolls_it_not_the_canvas() {
    let mut d = desk();
    let (w, c, _) = canvas(&mut d, json!({"view": {"x": 0, "y": 0, "zoom": 2}}));
    let mut ops = vec![
        json!({"op": "create", "id": 5, "type": "scroll", "props": {"x": 150, "y": 20, "w": 40, "h": 40, "gap": 0}}),
        json!({"op": "insert", "parent": 2, "child": 5, "index": 1}),
    ];
    for i in 0..10u64 {
        ops.push(
            json!({"op": "create", "id": 20 + i, "type": "rect", "props": {"h": 20, "color": "#888888"}}),
        );
        ops.push(json!({"op": "insert", "parent": 5, "child": 20 + i, "index": i}));
    }
    commit(&mut d, 9, w, Value::Array(ops));
    let scroll = global(&d, w, 5);
    d.relayout();
    let r = rect_of(&d, scroll);
    // Its middle is at (170, 40) in the document: (340, 80) on the canvas at 2x,
    // which upright would be outside it.
    let middle = on_screen(&d, scroll, r.x + r.w / 2.0, r.y + r.h / 2.0);
    assert!(!r.contains(middle.0, middle.1));
    d.input(Input::MotionTo { x: middle.0, y: middle.1 });
    let out = d.input(Input::Scroll { dx: 0.0, dy: 30.0 }).1;
    assert!(views(&out).is_empty(), "the canvas stays put");
    assert!(prop(&d, scroll, "_scroll").as_f64().unwrap_or(0.0) > 0.0, "the scroll view scrolled");
    assert!(prop(&d, c, "_view").is_null());
}

/// Panning a canvas looks for a table row to hover (rows that moved under the
/// pointer) only if the canvas holds a table, even inside a group: that look
/// walks all the canvas's children, most of a pan's input time with thousands.
#[test]
fn a_canvas_holds_a_table_only_if_one_is_among_its_children() {
    let mut d = desk();
    let columns = json!([{"key": "title", "title": "Title", "width": 200}]);
    let ops = json!([
        {"op": "create", "id": 2, "type": "canvas", "props": {"x": 0, "y": 0, "w": 400, "h": 260}},
        {"op": "create", "id": 3, "type": "group", "props": {"x": 0, "y": 100, "w": 300, "h": 140}},
        {"op": "create", "id": 4, "type": "vlist", "props": {
            "x": 0, "y": 0, "w": 300, "h": 140, "count": 20, "row_height": 20, "columns": columns}},
        {"op": "create", "id": 5, "type": "canvas", "props": {"x": 0, "y": 0, "w": 400, "h": 260}},
        {"op": "create", "id": 6, "type": "vlist", "props": {"x": 0, "y": 0, "w": 300, "h": 140, "count": 20}},
        {"op": "create", "id": 7, "type": "rect", "props": {"x": 10, "y": 10, "w": 40, "h": 20}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 4, "index": 0},
        {"op": "insert", "parent": 1, "child": 5, "index": 1},
        {"op": "insert", "parent": 5, "child": 6, "index": 0},
        {"op": "insert", "parent": 5, "child": 7, "index": 1}
    ]);
    let w = open(&mut d, 7, ops);
    d.relayout();
    assert!(d.holds_table(global(&d, w, 2)), "a table in a group in it");
    assert!(!d.holds_table(global(&d, w, 5)), "a plain list and a rect aren't tables");
}

#[test]
fn a_canvas_with_bounds_stops_at_their_edges() {
    let mut d = desk();
    let (_, c, _) = canvas(&mut d, json!({"bounds": [1000, 300]}));
    let at = rect_of(&d, c);
    d.input(Input::MotionTo { x: at.x + 50.0, y: at.y + 50.0 });
    let mut pan = |dx, dy| views(&d.input(Input::Scroll { dx, dy }).1);
    assert!(pan(-30.0, -30.0).is_empty(), "nothing's before its origin");
    // 400 by 260 shows of 1000 by 300.
    assert_eq!(pan(900.0, 900.0), vec![json!({"x": 600.0, "y": 40.0, "zoom": 1.0})]);
    assert!(pan(1.0, 1.0).is_empty(), "nor past its far edges");
    assert_eq!(pan(-5.0, 0.0), vec![json!({"x": 595.0, "y": 40.0, "zoom": 1.0})]);
}

#[test]
fn bounds_smaller_than_their_canvas_stay_at_its_corner() {
    let mut d = desk();
    let (_, c, _) = canvas(&mut d, json!({"bounds": [100, 100], "view": {"x": 50, "y": 50}}));
    let at = rect_of(&d, c);
    assert!(near(red_corner(&mut d).unwrap(), (at.x + 100.0, at.y + 50.0)));
}

/// Cells (2) with column letters (3) over them and row numbers (4) beside them, and a
/// canvas (5) that's none of theirs.
fn linked(d: &mut Desktop) -> u64 {
    let bounds = |w, h| json!([w, h]);
    let ops = json!([
        {"op": "create", "id": 2, "type": "canvas", "props": {"x": 40, "y": 20, "w": 200, "h": 100, "bounds": bounds(1000, 1000), "link_x": "x", "link_y": "y"}},
        {"op": "create", "id": 3, "type": "canvas", "props": {"x": 40, "y": 0, "w": 200, "h": 20, "bounds": bounds(1000, 20), "link_x": "x"}},
        {"op": "create", "id": 4, "type": "canvas", "props": {"x": 0, "y": 20, "w": 40, "h": 100, "bounds": bounds(40, 1000), "link_y": "y"}},
        {"op": "create", "id": 5, "type": "canvas", "props": {"x": 0, "y": 130, "w": 100, "h": 20}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 1, "child": 3, "index": 1},
        {"op": "insert", "parent": 1, "child": 4, "index": 2},
        {"op": "insert", "parent": 1, "child": 5, "index": 3}
    ]);
    let w = open(d, 7, ops);
    d.relayout();
    w
}

#[test]
fn linked_canvases_scroll_as_one_the_ways_they_share() {
    let mut d = desk();
    let w = linked(&mut d);
    let [cells, letters, numbers, other] = [2, 3, 4, 5].map(|n| global(&d, w, n));
    let over = |d: &mut Desktop, n| {
        let r = rect_of(d, n);
        d.input(Input::MotionTo { x: r.x + 5.0, y: r.y + 5.0 });
    };
    let at = |d: &Desktop, n| {
        let v = prop(d, n, "_view");
        (v["x"].as_f64().unwrap_or(0.0), v["y"].as_f64().unwrap_or(0.0))
    };
    over(&mut d, cells);
    let out = d.input(Input::Scroll { dx: 30.0, dy: 50.0 }).1;
    assert_eq!(views(&out).len(), 3, "each that moved says so");
    assert_eq!(
        [cells, letters, numbers, other].map(|n| at(&d, n)),
        [(30.0, 50.0), (30.0, 0.0), (0.0, 50.0), (0.0, 0.0)]
    );

    // Over the letters the cells go sideways too, and only sideways.
    over(&mut d, letters);
    d.input(Input::Scroll { dx: 10.0, dy: 10.0 });
    assert_eq!([cells, letters, numbers].map(|n| at(&d, n)), [(40.0, 50.0), (40.0, 0.0), (0.0, 50.0)]);

    // One that's not linked goes alone.
    over(&mut d, other);
    d.input(Input::Scroll { dx: 7.0, dy: 7.0 });
    assert_eq!((at(&d, other), at(&d, cells)), ((7.0, 7.0), (40.0, 50.0)));
}

#[test]
fn a_canvas_scrolls_as_little_as_shows_what_its_app_asks_for() {
    let mut d = desk();
    let w = linked(&mut d);
    let cells = global(&d, w, 2);
    // 200 by 100 shows.
    let mut reveal = |area: Value| {
        let ops = json!([{"op": "set", "id": 2, "props": {"reveal": area}}]);
        let out = d.call(request(9, "commit", json!({"window": w, "ops": ops}), false));
        let v = prop(&d, cells, "_view");
        (views(&out).len(), v["x"].as_f64().unwrap_or(0.0), v["y"].as_f64().unwrap_or(0.0))
    };
    assert_eq!(reveal(json!([50, 20, 50, 20])), (0, 0.0, 0.0), "it's in sight already");
    assert_eq!(reveal(json!([180, 90, 50, 20])), (3, 30.0, 10.0), "and what's linked goes along");
    assert_eq!(reveal(json!([10, 40, 50, 20])), (2, 10.0, 10.0));
    assert_eq!(reveal(json!([300, 0, 500, 20])), (3, 300.0, 0.0), "one too wide shows its start");
}
