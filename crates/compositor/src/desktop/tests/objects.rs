//! Editing a canvas's objects: selected, moved, scaled, turned and reshaped by
//! the pointer and the keyboard.

use super::*;

const STAR: &str = "M50 0 L61 35 H98 L68 57 L79 91 L50 70 L21 91 L32 57 L2 35 H39 Z";

/// A window with a 400 by 260 canvas being edited (`extra` props added), at zoom 1:
/// "box", a 40 by 20 rect at (100, 50); "card", an 80 by 40 group at (200, 100)
/// with a rect filling it; and "star", a path at (20, 120).
fn drawing(d: &mut Desktop, extra: Value) -> (u64, NodeId) {
    let mut canvas = json!({"x": 0, "y": 0, "w": 400, "h": 260, "edit": true});
    canvas.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let ops = json!([
        {"op": "create", "id": 2, "type": "canvas", "props": canvas},
        {"op": "create", "id": 3, "type": "rect", "props":
            {"object": "box", "x": 100, "y": 50, "w": 40, "h": 20, "color": "#ff0000"}},
        {"op": "create", "id": 4, "type": "group", "props":
            {"object": "card", "x": 200, "y": 100, "w": 80, "h": 40}},
        {"op": "create", "id": 5, "type": "rect", "props": {"x": 0, "y": 0, "w": 80, "h": 40, "color": "#00ff00"}},
        {"op": "create", "id": 6, "type": "path", "props": {"object": "star", "x": 20, "y": 120, "d": STAR}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1},
        {"op": "insert", "parent": 4, "child": 5, "index": 0},
        {"op": "insert", "parent": 2, "child": 6, "index": 2}
    ]);
    let w = open(d, 7, ops);
    d.relayout();
    (w, global(d, w, 2))
}

/// Document point (`x`, `y`) of the canvas on screen, at the home view.
fn at(d: &Desktop, canvas: NodeId, x: f32, y: f32) -> (f32, f32) {
    let r = d.scene.screen_rects()[&canvas].0;
    (r.x + x, r.y + y)
}

/// Press at `from`, go to `to` in two steps, and let go. Mod is held, so nothing
/// snaps, unless `snap`.
fn pull(d: &mut Desktop, c: NodeId, from: (f32, f32), to: (f32, f32), mods: Mods) -> Vec<Out> {
    let (from, to) = (at(d, c, from.0, from.1), at(d, c, to.0, to.1));
    let mut out = press_at(d, from);
    d.input(Input::Modifiers(mods));
    out.extend(move_to(d, ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0)));
    out.extend(move_to(d, to));
    out.extend(d.input(Input::Button { pressed: false }).1);
    d.input(Input::Modifiers(Mods::default()));
    out
}

const FREE: Mods = Mods { ctrl: true, logo: true, alt: false, shift: false };

fn heard(out: &[Out], event: &str) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == event).map(|(_, _, v)| v).collect()
}

/// The one change the one finished edit in `out` made.
fn edited(out: &[Out]) -> Value {
    let all = heard(out, "edit");
    let [e] = &all[..] else { panic!("not one edit: {all:?}") };
    assert_eq!(e["phase"], "end");
    let changes = e["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{e}");
    changes[0].clone()
}

fn selected(d: &Desktop, c: NodeId) -> Vec<String> {
    d.scene.selected_objects(c).into_iter().map(|(n, _)| n).collect()
}

fn key_mods(d: &mut Desktop, key: Key, mods: Mods) -> Vec<Out> {
    d.input(Input::Key { key, mods }).1
}

fn click_at(d: &mut Desktop, c: NodeId, x: f32, y: f32) -> Vec<Out> {
    let p = at(d, c, x, y);
    click(d, p)
}

#[test]
fn where_a_node_is_found_from_below_is_where_the_scene_draws_it() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({"view": {"x": 30, "y": -20, "zoom": 1.7}}));
    let card = d.scene.object_named(c, "card").unwrap();
    d.scene.override_props(card, props(json!({"rotate": 25, "scale_x": 2})));
    let (_, list) = scrolling(&mut d);
    song_table(&mut d);
    d.set(list, json!({"_scroll": 30}));
    d.relayout();
    let mut seen = 0;
    for top in d.scene.top_level().to_vec() {
        for (id, rect, _, xf) in d.scene.paint_order_through(top) {
            let at = d.scene.placed(id).unwrap_or_else(|| panic!("{:?}", d.kind(id)));
            assert_eq!((at.rect, at.through()), (rect, xf), "{:?}", d.kind(id));
            seen += 1;
        }
    }
    assert!(seen > 30, "{seen}");
}

#[test]
fn an_app_can_put_the_keyboard_on_its_canvas() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({}));
    assert_ne!(d.focus, Some(c));
    let ops = json!([{"op": "set", "id": 2, "props": {"focus": true}}]);
    d.call(request(9, "commit", json!({"window": w, "ops": ops}), false));
    assert_eq!(d.focus, Some(c));
}

#[test]
fn a_click_selects_by_the_true_shape_and_shift_adds() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({}));
    let out = click_at(&mut d, c, 110.0, 60.0);
    assert_eq!(heard(&out, "objects"), [json!({"selected": ["box"]})]);
    // In the star's box but between its points: nothing's there.
    click_at(&mut d, c, 24.0, 125.0);
    assert!(selected(&d, c).is_empty());
    click_at(&mut d, c, 70.0, 165.0);
    assert_eq!(selected(&d, c), ["star"]);
    // What's in a group is picked as the group.
    d.input(Input::Modifiers(Mods { shift: true, ..Mods::default() }));
    click_at(&mut d, c, 240.0, 120.0);
    assert_eq!(selected(&d, c), ["star", "card"]);
    click_at(&mut d, c, 70.0, 165.0);
    assert_eq!(selected(&d, c), ["card"], "again takes it away");
}

#[test]
fn a_turned_objects_corner_outside_its_box_can_be_clicked() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({}));
    commit(&mut d, 9, w, json!([{"op": "set", "id": 4, "props": {"rotate": 90}}]));
    d.relayout();
    // Its middle's (240, 120); turned, it's 40 across and 80 down.
    click_at(&mut d, c, 240.0, 85.0);
    assert_eq!(selected(&d, c), ["card"]);
    click_at(&mut d, c, 205.0, 120.0);
    assert!(selected(&d, c).is_empty(), "where it isn't any more");
}

#[test]
fn a_clip_path_cuts_what_can_be_clicked() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({}));
    commit(&mut d, 9, w, json!([{"op": "set", "id": 4, "props": {"clip_path": "M0 0 H20 V40 H0 Z"}}]));
    click_at(&mut d, c, 260.0, 120.0);
    assert!(selected(&d, c).is_empty());
    click_at(&mut d, c, 210.0, 120.0);
    assert_eq!(selected(&d, c), ["card"]);
}

#[test]
fn dragging_an_object_moves_it_at_once_and_tells_the_app_at_the_end() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({}));
    let node = d.scene.object_named(c, "box").unwrap();
    let from = at(&d, c, 110.0, 60.0);
    press_at(&mut d, from);
    d.input(Input::Modifiers(FREE));
    let out = move_to(&mut d, (from.0 + 30.0, from.1 + 11.0));
    assert!(heard(&out, "edit").is_empty(), "nothing till it's let go");
    assert_eq!((prop(&d, node, "x"), prop(&d, node, "y")), (json!(130.0), json!(61.0)));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(edited(&out), json!({"object": "box", "x": 130.0, "y": 61.0}));
    // It stays there till the app says the same, whatever else it sets.
    commit(&mut d, 10, w, json!([{"op": "set", "id": 5, "props": {"color": "#0000ff"}}]));
    assert_eq!(prop(&d, node, "x"), json!(130.0));
    assert!(d.settling.is_some());
    commit(&mut d, 11, w, json!([{"op": "set", "id": 3, "props": {"x": 130, "y": 61}}]));
    assert!(d.settling.is_none() && d.scene.overridden(node).is_none_or(|o| o.is_empty()));
    assert_eq!(prop(&d, node, "x"), json!(130));
}

#[test]
fn an_app_that_refuses_an_edit_gets_its_object_back_where_it_was() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({}));
    let node = d.scene.object_named(c, "box").unwrap();
    pull(&mut d, c, (110.0, 60.0), (150.0, 60.0), FREE);
    assert_eq!(prop(&d, node, "x"), json!(140.0));
    d.settling.as_mut().unwrap().until = Instant::now();
    d.tick(Instant::now());
    assert_eq!(prop(&d, node, "x"), json!(100));
}

#[test]
fn escape_puts_back_a_drag_and_then_lets_go_of_the_selection() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({}));
    let node = d.scene.object_named(c, "box").unwrap();
    let from = at(&d, c, 110.0, 60.0);
    press_at(&mut d, from);
    move_to(&mut d, (from.0 + 50.0, from.1 + 50.0));
    let out = key(&mut d, Key::Escape);
    assert!(heard(&out, "edit").is_empty());
    assert_eq!((prop(&d, node, "x"), prop(&d, node, "y")), (json!(100), json!(50)));
    assert!(heard(&d.input(Input::Button { pressed: false }).1, "edit").is_empty());
    assert_eq!(selected(&d, c), ["box"]);
    let out = key(&mut d, Key::Escape);
    assert_eq!(heard(&out, "objects"), [json!({"selected": []})]);
}

#[test]
fn a_drag_follows_the_pointer_on_a_zoomed_canvas_and_in_a_scaled_group() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({"view": {"x": 0, "y": 0, "zoom": 2}}));
    // The box is at (200, 100) on screen, 80 by 40.
    let out = pull(&mut d, c, (220.0, 120.0), (260.0, 120.0), FREE);
    assert_eq!(edited(&out), json!({"object": "box", "x": 120.0}));
    // One in a group twice the size moves half as far again there.
    commit(
        &mut d,
        10,
        w,
        json!([
            {"op": "create", "id": 20, "type": "group", "props":
                {"x": 0, "y": 0, "w": 10, "h": 10, "scale": 2, "origin_x": 0, "origin_y": 0}},
            {"op": "create", "id": 21, "type": "rect", "props":
                {"object": "dot", "x": 0, "y": 0, "w": 5, "h": 5, "color": "#000000"}},
            {"op": "insert", "parent": 2, "child": 20, "index": 9},
            {"op": "insert", "parent": 20, "child": 21, "index": 0}
        ]),
    );
    d.relayout();
    let out = pull(&mut d, c, (10.0, 10.0), (50.0, 10.0), FREE);
    assert_eq!(edited(&out), json!({"object": "dot", "x": 10.0}));
}

#[test]
fn handles_scale_and_turn_what_is_selected() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({}));
    click_at(&mut d, c, 110.0, 60.0);
    // A rect is resized, by its bottom right corner.
    let out = pull(&mut d, c, (140.0, 70.0), (160.0, 90.0), FREE);
    assert_eq!(edited(&out), json!({"object": "box", "w": 60.0, "h": 40.0}));
    let e = &heard(&out, "edit")[0];
    assert_eq!(e["by"], "scale");
    // A group is scaled, by its left side: its right one stays.
    click_at(&mut d, c, 240.0, 120.0);
    let out = pull(&mut d, c, (200.0, 120.0), (160.0, 120.0), FREE);
    let e = edited(&out);
    assert_eq!(e["scale_x"], 1.5);
    assert!(e.get("scale_y").is_none());
    let card = d.scene.object_named(c, "card").unwrap();
    let (pose, _) = d.scene.pose(card).unwrap();
    let r = d.scene.placed(c).unwrap().rect;
    let left = pose.corners()[0].0 - r.x;
    assert!((left - 160.0).abs() < 0.01 && (pose.corners()[1].0 - r.x - 280.0).abs() < 0.01, "{left}");
}

#[test]
fn the_turning_handle_turns_a_group_by_steps_with_shift() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({}));
    click_at(&mut d, c, 240.0, 120.0);
    // From straight up to straight right of its middle.
    let out = pull(&mut d, c, (240.0, 76.0), (290.0, 120.0), FREE);
    assert_eq!(edited(&out), json!({"object": "card", "rotate": 90.0}));
    d.settle();
    let shift = Mods { shift: true, ..Mods::default() };
    let out = pull(&mut d, c, (240.0, 76.0), (290.0, 116.0), shift);
    assert_eq!(edited(&out), json!({"object": "card", "rotate": 90.0}));
    // A rect has no such handle.
    d.settle();
    click_at(&mut d, c, 110.0, 60.0);
    click_at(&mut d, c, 120.0, 26.0);
    assert!(selected(&d, c).is_empty());
}

#[test]
fn several_move_scale_and_go_together_in_one_edit() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({"selected": ["box", "card"]}));
    assert_eq!(selected(&d, c), ["box", "card"]);
    let out = pull(&mut d, c, (110.0, 60.0), (120.0, 60.0), FREE);
    let e = heard(&out, "edit");
    assert_eq!(e.len(), 1);
    assert_eq!(e[0]["changes"], json!([{"object": "box", "x": 110.0}, {"object": "card", "x": 210.0}]));
    d.settle();
    // Their box is (100, 50) to (280, 140): half as big again from its top left.
    let out = pull(&mut d, c, (280.0, 140.0), (370.0, 185.0), FREE);
    let e = &heard(&out, "edit")[0]["changes"];
    assert_eq!(e[0], json!({"object": "box", "w": 60.0, "h": 30.0}));
    assert_eq!((e[1]["scale_x"].clone(), e[1]["scale_y"].clone()), (json!(1.5), json!(1.5)));
    d.settle();
    // A click on one of them is that one alone.
    click_at(&mut d, c, 110.0, 60.0);
    assert_eq!(selected(&d, c), ["box"]);
}

#[test]
fn keys_do_what_the_pointer_does() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({}));
    click_at(&mut d, c, 110.0, 60.0);
    let shift = Mods { shift: true, ..Mods::default() };
    let alt = Mods { alt: true, ..Mods::default() };
    assert_eq!(edited(&key(&mut d, Key::Right)), json!({"object": "box", "x": 101.0}));
    // Again before the app has answered: on from where it's shown.
    assert_eq!(edited(&key(&mut d, Key::Right)), json!({"object": "box", "x": 102.0}));
    assert_eq!(edited(&key_mods(&mut d, Key::Down, shift)), json!({"object": "box", "y": 60.0}));
    d.settle();
    assert_eq!(edited(&key_mods(&mut d, Key::Right, alt)), json!({"object": "box", "w": 41.0}));
    d.settle();
    click_at(&mut d, c, 240.0, 120.0);
    assert_eq!(edited(&key(&mut d, Key::Char(']'))), json!({"object": "card", "rotate": 1.0}));
    d.settle();
    assert_eq!(edited(&key_mods(&mut d, Key::Char('{'), shift)), json!({"object": "card", "rotate": -15.0}));
}

#[test]
fn an_answer_to_an_earlier_key_doesnt_undo_a_later_one() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({}));
    let node = d.scene.object_named(c, "box").unwrap();
    click_at(&mut d, c, 110.0, 60.0);
    key(&mut d, Key::Right);
    key(&mut d, Key::Right);
    commit(&mut d, 10, w, json!([{"op": "set", "id": 3, "props": {"x": 101}}]));
    assert_eq!(prop(&d, node, "x"), json!(102.0));
    assert_eq!(edited(&key(&mut d, Key::Right)), json!({"object": "box", "x": 103.0}));
}

#[test]
fn a_canvas_with_a_grid_nudges_by_it() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({"edit": {"grid": 5}}));
    click_at(&mut d, c, 110.0, 60.0);
    assert_eq!(edited(&key(&mut d, Key::Left)), json!({"object": "box", "x": 95.0}));
}

#[test]
fn tab_goes_from_object_to_object_and_then_on() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({}));
    commit(
        &mut d,
        10,
        w,
        json!([
            {"op": "create", "id": 30, "type": "button", "props": {"label": "OK", "x": 0, "y": 270, "w": 60, "h": 24}},
            {"op": "insert", "parent": 1, "child": 30, "index": 9}
        ]),
    );
    d.relayout();
    let button = global(&d, w, 30);
    for name in ["box", "card", "star"] {
        key(&mut d, Key::Tab);
        assert_eq!(selected(&d, c), [name]);
        assert_eq!(d.focus, Some(c));
    }
    key(&mut d, Key::Tab);
    assert_eq!(d.focus, Some(button));
    let back = Mods { shift: true, ..Mods::default() };
    key_mods(&mut d, Key::Tab, back);
    assert_eq!(d.focus, Some(c));
}

#[test]
fn tab_brings_an_object_out_of_view_into_it() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({"view": {"x": 1000, "y": 0, "zoom": 1}}));
    let out = key(&mut d, Key::Tab);
    let v = &heard(&out, "view")[0];
    // The box's middle, (120, 60), is in the middle across; down, it was in view.
    assert_eq!((v["x"].clone(), v["y"].clone()), (json!(-80.0), json!(0.0)));
    assert_eq!(selected(&d, c), ["box"]);
}

#[test]
fn a_drag_snaps_to_other_objects_guides_and_the_grid() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({"edit": {"grid": 50, "guides": {"y": [33]}}}));
    let none = Mods::default();
    let from = at(&d, c, 110.0, 60.0);
    press_at(&mut d, from);
    // Its left edge within 6 of the card's (at 200); its top within 6 of the guide.
    move_to(&mut d, (from.0 + 97.0, from.1 - 14.0));
    assert_eq!(prop(&d, c, "_snap"), json!([200.0, 33.0]));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(edited(&out), json!({"object": "box", "x": 200.0, "y": 33.0}));
    assert_eq!(prop(&d, c, "_snap"), Value::Null);
    d.settle();
    // Nothing else near: the grid, by its top left.
    let out = pull(&mut d, c, (110.0, 60.0), (57.0, 109.0), none);
    assert_eq!(edited(&out), json!({"object": "box", "x": 50.0, "y": 100.0}));
}

#[test]
fn a_live_canvas_hears_a_drag_as_it_goes_and_if_its_cancelled() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({"edit": {"live": true, "snap": false}}));
    let from = at(&d, c, 110.0, 60.0);
    press_at(&mut d, from);
    let mut out = Vec::new();
    for i in 1..=10 {
        out.extend(move_to(&mut d, (from.0 + 10.0 * i as f32, from.1)));
    }
    let heard_moves = heard(&out, "edit");
    assert!(!heard_moves.is_empty() && heard_moves.len() < 10, "{}", heard_moves.len());
    assert_eq!(heard_moves[0]["phase"], "move");
    let out = key(&mut d, Key::Escape);
    assert_eq!(heard(&out, "edit")[0]["phase"], "cancel");
}

#[test]
fn a_paths_points_are_edited_by_pointer_and_keys() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({}));
    let star = d.scene.object_named(c, "star").unwrap();
    // A double click opens it.
    click_at(&mut d, c, 70.0, 165.0);
    let out = click_at(&mut d, c, 70.0, 165.0);
    assert_eq!(heard(&out, "points"), [json!({"object": "star"})]);
    // Its top point, (50, 0) in the path, is at (70, 120).
    let out = pull(&mut d, c, (70.0, 120.0), (80.0, 110.0), FREE);
    let e = edited(&out);
    assert!(e["d"].as_str().unwrap().starts_with("M60 -10 L61 35 L98 35"), "{e}");
    assert_eq!(prop(&d, star, "d"), e["d"]);
    assert_eq!(heard(&out, "edit")[0]["by"], "points");
    // The next, with keys.
    key(&mut d, Key::Tab);
    let e = edited(&key(&mut d, Key::Down));
    assert!(e["d"].as_str().unwrap().starts_with("M60 -10 L61 36 L98 35"), "{e}");
    // Escape closes it, and Enter opens it again.
    let out = key(&mut d, Key::Escape);
    assert_eq!(heard(&out, "points"), [json!({"object": null})]);
    assert_eq!(selected(&d, c), ["star"]);
    let out = key(&mut d, Key::Enter);
    assert_eq!(heard(&out, "points"), [json!({"object": "star"})]);
}

#[test]
fn a_deleted_object_ends_its_drag_and_leaves_the_selection() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({}));
    let from = at(&d, c, 110.0, 60.0);
    press_at(&mut d, from);
    move_to(&mut d, (from.0 + 20.0, from.1));
    commit(&mut d, 10, w, json!([{"op": "destroy", "id": 3}]));
    let out = move_to(&mut d, (from.0 + 40.0, from.1));
    assert!(heard(&out, "edit").is_empty() && d.drag.is_none());
    assert!(selected(&d, c).is_empty());
    // And so does the canvas.
    click_at(&mut d, c, 240.0, 120.0);
    let from = at(&d, c, 240.0, 120.0);
    press_at(&mut d, from);
    move_to(&mut d, (from.0 + 20.0, from.1));
    commit(&mut d, 11, w, json!([{"op": "destroy", "id": 2}]));
    assert!(d.drag.is_none());
}

#[test]
fn a_control_over_the_canvas_still_works_and_a_canvas_not_edited_is_as_before() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({}));
    commit(
        &mut d,
        10,
        w,
        json!([
            {"op": "create", "id": 30, "type": "button", "props": {"label": "Undo", "x": 100, "y": 50, "w": 60, "h": 24}},
            {"op": "listen", "id": 30, "events": ["click"]},
            {"op": "insert", "parent": 1, "child": 30, "index": 9}
        ]),
    );
    d.relayout();
    let out = click_at(&mut d, c, 110.0, 60.0);
    assert_eq!(heard(&out, "click").len(), 1);
    assert!(selected(&d, c).is_empty());
    commit(&mut d, 11, w, json!([{"op": "set", "id": 2, "props": {"edit": false}}]));
    let out = click_at(&mut d, c, 240.0, 120.0);
    assert!(events(&out).is_empty(), "{out:?}");
    assert_eq!(d.focus, None);
}

#[test]
fn what_is_selected_is_drawn_over_the_canvas_and_under_other_windows() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({}));
    let quads = |d: &mut Desktop| {
        d.scene.mark_dirty();
        d.draw_list().layers.iter().map(|l| l.quads.len()).sum::<usize>()
    };
    let before = quads(&mut d);
    click_at(&mut d, c, 240.0, 120.0);
    // Four sides, the turning handle and its stalk, and eight others.
    let with = quads(&mut d);
    assert!(with >= before + 14, "{before} {with}");
    let list = d.draw_list();
    let window = list.layers.iter().filter(|l| !l.quads.is_empty()).map(|l| l.key.0).collect::<Vec<_>>();
    let frame = d.scene.top_level().iter().rev().copied().find(|&id| wm::is_window(&d.scene, id)).unwrap();
    assert!(window.contains(&frame));
    key(&mut d, Key::Escape);
    assert_eq!(quads(&mut d), before + usize::from(prop(&d, c, "_focus") == json!(true)));
}

#[test]
fn a_clickable_path_is_clicked_only_on_its_shape() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "path", "props": {"x": 0, "y": 0, "w": 100, "h": 100, "d": STAR}},
        {"op": "listen", "id": 2, "events": ["click"]},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let w = open(&mut d, 7, ops);
    d.relayout();
    let r = d.scene.screen_rects()[&global(&d, w, 2)].0;
    assert_eq!(heard(&click(&mut d, (r.x + 50.0, r.y + 45.0)), "click").len(), 1);
    assert!(heard(&click(&mut d, (r.x + 5.0, r.y + 5.0)), "click").is_empty());
}

const SHIFT: Mods = Mods { ctrl: false, logo: false, alt: false, shift: true };
const ALT: Mods = Mods { ctrl: false, logo: false, alt: true, shift: false };

/// Use a profile whose `pointer` is this.
fn pointer_keys(d: &mut Desktop, pointer: Value) {
    let (own, problems) = protocol::keymap::Profile::read("Mine", &json!({"pointer": pointer}));
    assert!(problems.is_empty(), "{problems:?}");
    d.call(Call::Keymaps { chosen: Some("Mine".into()), doc: None, profiles: vec![own] });
}

/// How many nodes canvas `c` holds.
fn count(d: &Desktop, c: NodeId) -> usize {
    d.scene.node(c).unwrap().children.len()
}

#[test]
fn constraining_a_drag_is_the_same_whichever_key_asks_for_it() {
    let drag = |pointer: Value, mods: Mods| {
        let mut d = desk();
        let (_, c) = drawing(&mut d, json!({"edit": {"snap": false}}));
        pointer_keys(&mut d, pointer);
        let moved = edited(&pull(&mut d, c, (110.0, 60.0), (150.0, 70.0), mods));
        d.settle();
        click_at(&mut d, c, 240.0, 120.0);
        let turned = edited(&pull(&mut d, c, (240.0, 76.0), (290.0, 116.0), mods));
        (moved, turned)
    };
    let usual = drag(json!({}), SHIFT);
    assert_eq!(usual.0, json!({"object": "box", "x": 140.0}));
    assert_eq!(usual.1, json!({"object": "card", "rotate": 90.0}));
    let own = json!({"constrain": "Alt", "duplicate": "Shift"});
    assert_eq!(drag(own.clone(), ALT), usual);
    assert_eq!(drag(own, Mods::default()).0, json!({"object": "box", "x": 140.0, "y": 60.0}));
    assert_eq!(drag(json!({"constrain": "Mod"}), Mods { logo: true, ..Mods::default() }), usual);
}

#[test]
fn adding_to_the_selection_goes_by_its_key_and_can_be_a_drag() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({"selected": ["box", "card"], "edit": {"snap": false}}));
    // Held on one that's selected already, and dragged: the drag's constrained, and
    // both are still selected.
    d.input(Input::Modifiers(SHIFT));
    let out = pull(&mut d, c, (110.0, 60.0), (150.0, 65.0), SHIFT);
    let e = heard(&out, "edit");
    assert_eq!(e[0]["changes"], json!([{"object": "box", "x": 140.0}, {"object": "card", "x": 240.0}]));
    assert_eq!(selected(&d, c), ["box", "card"]);
    d.settle();
    pointer_keys(&mut d, json!({"add-to-selection": "Mod"}));
    d.input(Input::Modifiers(Mods { logo: true, ..Mods::default() }));
    click_at(&mut d, c, 110.0, 60.0);
    assert_eq!(selected(&d, c), ["card"], "taken away, once let go");
    d.input(Input::Modifiers(SHIFT));
    click_at(&mut d, c, 110.0, 60.0);
    assert_eq!(selected(&d, c), ["box"], "Shift's a plain click now");
}

#[test]
fn a_drag_with_duplicate_moves_a_copy_and_leaves_what_was_there() {
    let mut d = desk();
    let (w, c) = drawing(&mut d, json!({"edit": {"snap": false}}));
    let card = d.scene.object_named(c, "card").unwrap();
    let from = at(&d, c, 240.0, 120.0);
    press_at(&mut d, from);
    d.input(Input::Modifiers(ALT));
    assert_eq!(count(&d, c), 3, "not a drag yet");
    move_to(&mut d, (from.0 + 30.0, from.1 + 10.0));
    // One stands where it was, under it, with what's in it.
    let kids = d.scene.node(c).unwrap().children.clone();
    assert_eq!((kids.len(), kids[2]), (4, card));
    assert_eq!((prop(&d, kids[1], "x"), prop(&d, card, "x")), (json!(200), json!(230.0)));
    assert_eq!(d.scene.node(kids[1]).unwrap().children.len(), 1);
    // The key let go and pressed again, without moving the pointer.
    d.input(Input::Modifiers(Mods::default()));
    assert_eq!(count(&d, c), 3);
    d.input(Input::Modifiers(ALT));
    assert_eq!(count(&d, c), 4);
    // The app changes something meanwhile: its places are its own, and it goes on.
    commit(&mut d, 9, w, json!([{"op": "insert", "parent": 2, "child": 6, "index": 0}]));
    assert_eq!(count(&d, c), 4);
    let out = d.input(Input::Button { pressed: false }).1;
    let e = heard(&out, "edit");
    let changes = json!([{"object": "card", "x": 230.0, "y": 110.0}]);
    assert_eq!(e, [json!({"phase": "end", "by": "move", "duplicate": true, "changes": changes})]);
    // Both are shown till the app makes the copy, and then it's all its own.
    assert_eq!((count(&d, c), prop(&d, card, "x")), (4, json!(230.0)));
    let made = json!([
        {"op": "create", "id": 30, "type": "group", "props": {"object": "card 2", "x": 230, "y": 110, "w": 80, "h": 40}},
        {"op": "insert", "parent": 2, "child": 30, "index": 3}
    ]);
    commit(&mut d, 10, w, made);
    assert_eq!((count(&d, c), prop(&d, card, "x"), prop(&d, card, "y")), (4, json!(200), json!(100)));
    let last = *d.scene.node(c).unwrap().children.last().unwrap();
    assert_eq!(prop(&d, last, "object"), json!("card 2"));
    assert!(d.settling.is_none() && d.scene.overridden_nodes().is_empty());
}

#[test]
fn a_copy_cancelled_refused_or_not_moved_leaves_nothing_behind() {
    let mut d = desk();
    let (_, c) = drawing(&mut d, json!({"edit": {"snap": false}}));
    let node = d.scene.object_named(c, "box").unwrap();
    let from = at(&d, c, 110.0, 60.0);
    d.input(Input::Modifiers(ALT));
    // A click is only a click.
    assert!(heard(&click(&mut d, from), "edit").is_empty());
    press_at(&mut d, from);
    move_to(&mut d, (from.0 + 30.0, from.1));
    assert_eq!(count(&d, c), 4);
    key(&mut d, Key::Escape);
    assert_eq!((count(&d, c), prop(&d, node, "x")), (3, json!(100)));
    d.input(Input::Button { pressed: false });
    // An app that knows nothing of copies.
    d.input(Input::Modifiers(ALT));
    pull(&mut d, c, (110.0, 60.0), (150.0, 60.0), ALT);
    assert_eq!(count(&d, c), 4);
    d.settling.as_mut().unwrap().until = Instant::now();
    d.tick(Instant::now());
    assert_eq!((count(&d, c), prop(&d, node, "x")), (3, json!(100)));
    // Back where it started, there's nothing to copy.
    d.input(Input::Modifiers(ALT));
    press_at(&mut d, from);
    move_to(&mut d, (from.0 + 30.0, from.1));
    move_to(&mut d, from);
    assert!(heard(&d.input(Input::Button { pressed: false }).1, "edit").is_empty());
    assert_eq!(count(&d, c), 3);
    assert!(d.scene.overridden_nodes().is_empty());
}
