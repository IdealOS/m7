//! Scroll views and virtual lists.

use super::*;

#[test]
fn a_window_grows_to_show_all_of_its_scroll_view_and_the_app_hears_the_size() {
    let mut d = desk();
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "vstack", "props": {"padding": 8, "gap": 8}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        json!({"op": "create", "id": 3, "type": "label", "props": {"text": "Above"}}),
        json!({"op": "insert", "parent": 2, "child": 3, "index": 0}),
        json!({"op": "create", "id": 4, "type": "scroll", "props": {"grow": 1}}),
        json!({"op": "insert", "parent": 2, "child": 4, "index": 1}),
        // A scroll view with a set height inside: growing can't show its rows.
        json!({"op": "create", "id": 5, "type": "scroll", "props": {"height": 40}}),
        json!({"op": "insert", "parent": 4, "child": 5, "index": 0}),
    ];
    for i in 0..40u64 {
        let parent = if i < 5 { 5 } else { 4 };
        ops.push(
            json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
        );
        ops.push(json!({"op": "insert", "parent": parent, "child": 10 + i, "index": i + 1}));
    }
    let w = open(&mut d, 7, Value::Array(ops));
    let outer = global(&d, w, 4);
    d.relayout();
    let content = d.scene.scroll_content(outer).unwrap().1;
    assert!(content > d.scene.layout_rect(outer).unwrap().h, "it scrolls to start with");

    let out = d.fit_window_to_content(w);
    let (_, h) = d.apps.size_of(w).unwrap();
    assert!(h > 300, "taller: {h}");
    assert!(d.scene.layout_rect(outer).unwrap().h >= content, "the whole scroll view shows");
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let event: WindowEvent = serde_json::from_value(data.clone()).unwrap();
    assert_eq!(event, WindowEvent::Resized { width: 400, height: h });
    assert!(d.fit_window_to_content(w).is_empty(), "already fits: no change, no event");
}

#[test]
fn scroll_views_scroll_with_the_wheel_and_coast_after_a_drag() {
    let mut d = desk();
    // Dragging content scrolls it on a touchscreen only.
    d.touch = true;
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "scroll", "props": {"padding": 4}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
    ];
    for i in 0..40u64 {
        ops.push(
            json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
        );
        ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
    }
    let w = open(&mut d, 7, Value::Array(ops));
    let scroll = d.scene.parent(global(&d, w, 10)).unwrap();
    d.relayout();
    let content = prop(&d, scroll, "_content").as_f64().unwrap();
    assert!(content > 300.0, "40 rows: {content}");
    let at = center(&mut d, scroll);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
    assert_eq!(prop(&d, scroll, "_scroll"), 100.0);
    d.input(Input::Scroll { dx: 0.0, dy: -500.0 });
    assert_eq!(prop(&d, scroll, "_scroll"), 0.0, "clamped at the top");

    // Drag up quickly and let go: it keeps moving, slowing, then stops.
    d.input(Input::Button { pressed: true });
    for step in 1..=4 {
        d.input(Input::MotionTo { x: at.0, y: at.1 - 10.0 * step as f32 });
    }
    d.input(Input::Button { pressed: false });
    let after_drag = prop(&d, scroll, "_scroll").as_f64().unwrap();
    assert_eq!(after_drag, 40.0);
    let t0 = Instant::now();
    d.tick(t0);
    let mut t = t0;
    let mut moving = true;
    for _ in 0..200 {
        t += Duration::from_millis(16);
        moving = d.tick(t);
        if !moving {
            break;
        }
    }
    assert!(!moving, "it comes to rest");
    assert!(prop(&d, scroll, "_scroll").as_f64().unwrap() > after_drag + 20.0, "it coasted on");
}

#[test]
fn virtual_lists_report_their_visible_rows() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 2, "type": "vlist", "props": {"count": 100, "row_height": 20, "h": 100}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    // The commit's own answer carries the rows to make.
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let first = events(&out);
    assert_eq!(first, [(2, "range".into(), json!([0, 4, false]))]);
    let vlist = global(&d, window, 2);
    let at = center(&mut d, vlist);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    let out = d.input(Input::Scroll { dx: 0.0, dy: 210.0 }).1;
    assert_eq!(events(&out), [(2, "range".into(), json!([10, 15, false]))]);
}

#[test]
fn the_reverse_scroll_setting_turns_the_wheel_around() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 60.0 });
    let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
    d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
    assert_eq!(scrolled(&d), 100.0);
    d.call(Call::ReverseScroll { on: true });
    d.input(Input::Scroll { dx: 0.0, dy: 60.0 });
    assert_eq!(scrolled(&d), 40.0, "the same way down now scrolls up");
    d.call(Call::ReverseScroll { on: false });
    d.input(Input::Scroll { dx: 0.0, dy: 60.0 });
    assert_eq!(scrolled(&d), 100.0);
}

#[test]
fn the_scroll_speed_setting_scales_each_turn_of_the_wheel() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 60.0 });
    let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
    d.call(Call::ScrollSpeed { speed: 2.0 });
    d.input(Input::Scroll { dx: 0.0, dy: 30.0 });
    assert_eq!(scrolled(&d), 60.0);
    d.call(Call::ScrollSpeed { speed: 0.5 });
    d.input(Input::Scroll { dx: 0.0, dy: 40.0 });
    assert_eq!(scrolled(&d), 80.0);
    // Reversed too: the speed and the direction both apply.
    d.call(Call::ReverseScroll { on: true });
    d.input(Input::Scroll { dx: 0.0, dy: 40.0 });
    assert_eq!(scrolled(&d), 60.0);
}

#[test]
fn the_caps_lock_setting_is_kept_for_the_backend() {
    let mut d = desk();
    assert!(!d.caps_lock_control());
    d.call(Call::CapsLockControl { on: true });
    assert!(d.caps_lock_control());
}

#[test]
fn the_tap_setting_is_kept_for_the_backend() {
    let mut d = desk();
    assert!(d.tap_to_click(), "on without the setting");
    d.call(Call::TapToClick { on: false });
    assert!(!d.tap_to_click());
}

#[test]
fn the_key_repeat_settings_are_kept_for_the_backend() {
    let mut d = desk();
    assert_eq!(d.key_repeat(), (std::time::Duration::from_millis(500), 30.0));
    let delay = std::time::Duration::from_millis(250);
    d.call(Call::KeyRepeat { delay, rate: 12.0 });
    assert_eq!(d.key_repeat(), (delay, 12.0));
}

#[test]
fn the_pointer_settings_are_kept_for_the_backend() {
    use crate::input::{PointerAcceleration, PointerMotion};
    let mut d = desk();
    assert_eq!(d.pointer_motion(), PointerMotion::default(), "each device's own");
    let motion = PointerMotion { speed: Some(0.5), acceleration: Some(PointerAcceleration::Flat) };
    d.call(Call::PointerMotion { motion });
    assert_eq!(d.pointer_motion(), motion);
    d.call(Call::PointerMotion { motion: PointerMotion::default() });
    assert_eq!(d.pointer_motion(), PointerMotion::default(), "and again once they're unset");
}

#[test]
fn a_list_of_pages_scrolls_to_a_row_asked_for_by_keys_and_over_its_pages() {
    // A document's pages: a list the keyboard scrolls, with no selection,
    // whose rows show surfaces that take no input of their own.
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 2, "type": "vlist",
         "props": {"count": 10, "row_height": 200, "h": 300, "scroll_keys": true}},
        {"op": "create", "id": 4, "type": "hstack", "props": {"index": 0}},
        {"op": "create", "id": 5, "type": "surface",
         "props": {"service": "web", "id": "doc/1", "w": 150, "h": 190, "input": false}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 0},
        {"op": "insert", "parent": 4, "child": 5, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "Reader"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let (list, page) = (global(&d, window, 2), global(&d, window, 5));
    let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
    let inputs = |out: &[Out]| {
        out.iter()
            .filter(|o| matches!(o, Out::Request { to, method, .. } if to == "web" && method == "input"))
            .count()
    };
    let commit = |d: &mut Desktop, id: u64, props: Value| {
        let ops = json!([{"op": "set", "id": 2, "props": props}]);
        d.call(request(id, "commit", json!({"window": window, "ops": ops}), false))
    };

    // Asked for row 3: it's at the top, and the app hears which rows show.
    let out = commit(&mut d, 9, json!({"scroll_to_row": 3}));
    d.relayout();
    assert_eq!(scrolled(&d), 600.0);
    assert_eq!(events(&out), [(2, "range".into(), json!([3, 4, false]))]);
    assert_eq!(prop(&d, list, "scroll_to_row"), Value::Null, "not kept as a prop");
    // Asked again for the same row, after scrolling away: it goes back.
    commit(&mut d, 10, json!({"scroll_to_row": 0}));
    d.relayout();
    assert_eq!(scrolled(&d), 0.0);
    commit(&mut d, 11, json!({"scroll_to_row": 3}));
    d.relayout();
    assert_eq!(scrolled(&d), 600.0);
    // Past the end, as far as it goes: 10 rows of 200 in a view of 300.
    commit(&mut d, 12, json!({"scroll_to_row": 50}));
    d.relayout();
    assert_eq!(scrolled(&d), 1700.0);
    commit(&mut d, 13, json!({"scroll_to_row": 0}));
    d.relayout();

    // The wheel over a page scrolls the list; the page hears nothing.
    let (r, _) = d.scene.screen_rects()[&page];
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 20.0 });
    let out = d.input(Input::Scroll { dx: 0.0, dy: 50.0 }).1;
    assert_eq!(scrolled(&d), 50.0);
    assert_eq!(inputs(&out), 0);
    // A click on a page gives the list the keys, not the page.
    let mut out = d.input(Input::Button { pressed: true }).1;
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert_eq!(inputs(&out), 0, "{out:?}");
    assert_eq!(d.focus, Some(list));
    let key = |d: &mut Desktop, key: Key| {
        d.input(Input::Key { key, mods: Mods::default() });
        prop(d, list, "_scroll").as_f64().unwrap_or(0.0)
    };
    assert_eq!(key(&mut d, Key::PageDown), 350.0, "a view's height");
    assert_eq!(key(&mut d, Key::Down), 390.0);
    assert_eq!(key(&mut d, Key::PageUp), 90.0);
    assert_eq!(key(&mut d, Key::End), 1700.0);
    assert_eq!(key(&mut d, Key::Char(' ')), 1700.0, "no further");
    assert_eq!(key(&mut d, Key::Home), 0.0);
    assert_eq!(key(&mut d, Key::Up), 0.0);
    // Tab reaches the list, never the page.
    let order = d.focusable(d.top_window().unwrap());
    assert!(order.contains(&list) && !order.contains(&page), "{order:?}");
    // The app can give it the keys too.
    d.set_focus(None);
    commit(&mut d, 14, json!({"focus": true}));
    assert_eq!(d.focus, Some(list));
}

#[test]
fn a_list_wider_than_its_view_scrolls_sideways_and_says_when_it_reaches_its_end() {
    // A document's pages zoomed past the window: rows 500 wide in a list 200
    // wide, scrolled by the wheel and by Left and Right.
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 2, "type": "vlist",
         "props": {"count": 4, "row_height": 200, "h": 300, "w": 200, "content_width": 500, "scroll_keys": true}},
        {"op": "create", "id": 4, "type": "hstack", "props": {"index": 0, "w": "fill", "justify": "center"}},
        {"op": "create", "id": 5, "type": "rect", "props": {"w": 480, "h": 190}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 0},
        {"op": "insert", "parent": 4, "child": 5, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "Reader"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    assert_eq!(events(&out), [(2, "range".into(), json!([0, 1, false]))]);
    let (list, page) = (global(&d, window, 2), global(&d, window, 5));
    let r = list_rect(&mut d, list);
    let page_x = |d: &mut Desktop| {
        d.relayout();
        d.scene.screen_rects()[&page].0.x - r.x
    };
    assert_eq!(page_x(&mut d), 10.0, "the row is as wide as its content, the page centred in it");
    assert_eq!(prop(&d, list, "_scroll_x"), Value::Null);

    // The wheel sideways, as far as the content goes.
    d.input(Input::MotionTo { x: r.x + 50.0, y: r.y + 50.0 });
    d.input(Input::Scroll { dx: 100.0, dy: 0.0 });
    assert_eq!(prop(&d, list, "_scroll_x"), json!(100.0));
    assert_eq!(page_x(&mut d), -90.0, "the row moves with it");
    d.input(Input::Scroll { dx: 1000.0, dy: 0.0 });
    assert_eq!(prop(&d, list, "_scroll_x"), json!(300.0), "500 wide in 200: no further");
    assert!(table::x_thumb(r, &d.scene.node(list).unwrap().props, d.scene.table_metrics(list)).is_some());

    // Left and Right, once it has the keys.
    d.input(Input::Button { pressed: true });
    d.input(Input::Button { pressed: false });
    assert_eq!(d.focus, Some(list));
    let key = |d: &mut Desktop, key: Key| {
        let out = d.input(Input::Key { key, mods: Mods::default() }).1;
        (prop(d, list, "_scroll_x").as_f64().unwrap_or(0.0), events(&out))
    };
    assert_eq!(key(&mut d, Key::Left).0, 300.0 - SCROLL_STEP as f64);
    assert_eq!(key(&mut d, Key::Right).0, 300.0);
    assert_eq!(key(&mut d, Key::Right).0, 300.0, "no further");

    // To the end: the second-last row still starts above, but the app hears
    // that it's at the end, so it can name the last.
    let (_, heard) = key(&mut d, Key::End);
    assert_eq!(heard, [(2, "range".into(), json!([2, 3, true]))]);
    let (_, heard) = key(&mut d, Key::Up);
    assert_eq!(heard, [(2, "range".into(), json!([2, 3, false]))], "and when it leaves it");

    // Narrower content brings it back.
    let ops = json!([{"op": "set", "id": 2, "props": {"content_width": 150}}]);
    d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    d.relayout();
    assert_eq!(prop(&d, list, "_scroll_x"), json!(0.0));
    assert!(table::x_thumb(r, &d.scene.node(list).unwrap().props, d.scene.table_metrics(list)).is_none());
}

#[test]
fn a_scrolled_list_that_gets_shorter_scrolls_back_to_show_its_rows() {
    // A search narrowing a long, scrolled list to a few rows: they're at the
    // top, so the list must scroll back up, not stay scrolled past its end.
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 2, "type": "vlist", "props": {"count": 100, "row_height": 20, "h": 100}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let vlist = global(&d, window, 2);
    let at = center(&mut d, vlist);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.input(Input::Scroll { dx: 0.0, dy: 600.0 });
    assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(600.0));
    let set = json!([{"op": "set", "id": 2, "props": {"count": 2}}]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
    assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(0.0), "back at the top");
    assert_eq!(events(&out), [(2, "range".into(), json!([0, 1, false]))], "the two rows to show");
    // Shorter but still longer than the view: as far down as it goes.
    let set = json!([{"op": "set", "id": 2, "props": {"count": 100}}]);
    d.call(request(10, "commit", json!({"window": window, "ops": set}), false));
    d.input(Input::Scroll { dx: 0.0, dy: 1500.0 });
    let set = json!([{"op": "set", "id": 2, "props": {"count": 20}}]);
    d.call(request(11, "commit", json!({"window": window, "ops": set}), false));
    assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(300.0), "20 rows of 20, in a view of 100");
}

#[test]
fn a_virtual_list_whose_count_comes_later_reports_rows_at_once() {
    // An app's list of what it hasn't loaded yet starts empty; the rows to
    // make must follow the count, with no input or other call needed.
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "vlist", "props": {"row_height": 20, "h": 100}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(events(&d.call(request(8, "commit", json!({"window": window, "ops": ops}), false))).is_empty());
    let set = json!([{"op": "set", "id": 2, "props": {"count": 3}}]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
    assert_eq!(events(&out), [(2, "range".into(), json!([0, 2, false]))]);
}

#[test]
fn a_virtual_lists_rows_span_the_list() {
    // A list sized only by growing, and a row that is a stack: a spacer that
    // grows pushes the row's last label to the list's right edge.
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 3, "type": "vlist", "props": {"count": 1, "row_height": 30, "grow": 1}},
            {"op": "create", "id": 4, "type": "hstack", "props": {"index": 0}},
            {"op": "create", "id": 5, "type": "label", "props": {"text": "Title"}},
            {"op": "create", "id": 6, "type": "label", "props": {"text": "", "grow": 1}},
            {"op": "create", "id": 7, "type": "label", "props": {"text": "3:59"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 4, "index": 0},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "insert", "parent": 4, "child": 6, "index": 1},
            {"op": "insert", "parent": 4, "child": 7, "index": 2}
        ]),
    );
    d.relayout();
    let rects = d.scene.screen_rects();
    let (list, row, time) =
        (rects[&global(&d, w, 3)].0, rects[&global(&d, w, 4)].0, rects[&global(&d, w, 7)].0);
    assert!(list.w > 300.0, "{list:?}");
    assert_eq!((row.w, row.h), (list.w, 30.0));
    assert!((time.x + time.w - (list.x + list.w)).abs() < 1.0, "time {time:?} in list {list:?}");
}

#[test]
fn a_scroll_view_scrolls_to_a_point_the_app_asks_for() {
    let mut d = desk();
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "scroll", "props": {"h": 100}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
    ];
    for i in 0..40u64 {
        ops.push(
            json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
        );
        ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
    }
    let window = open(&mut d, 7, Value::Array(ops));
    let view = global(&d, window, 2);
    d.relayout();
    let scrolled = |d: &Desktop| prop(d, view, "_scroll").as_f64().unwrap_or(0.0);
    let commit = |d: &mut Desktop, id: u64, props: Value| {
        let ops = json!([{"op": "set", "id": 2, "props": props}]);
        d.call(request(id, "commit", json!({"window": window, "ops": ops}), false));
    };
    commit(&mut d, 9, json!({"scroll_to_y": 240}));
    d.relayout();
    assert_eq!(scrolled(&d), 240.0);
    assert_eq!(prop(&d, view, "scroll_to_y"), Value::Null, "not kept as a prop");
    assert_eq!(prop(&d, view, "_scroll_y"), Value::Null, "done once");
    // Past the end: as far as it goes.
    commit(&mut d, 10, json!({"scroll_to_y": 5000}));
    d.relayout();
    assert!(scrolled(&d) > 240.0 && scrolled(&d) < 1000.0, "{}", scrolled(&d));
    // At its end and made taller: still at its end, with nothing blank below.
    let end = scrolled(&d);
    commit(&mut d, 12, json!({"h": 150}));
    d.relayout();
    assert_eq!(scrolled(&d), end - 50.0);
    commit(&mut d, 11, json!({"scroll_to_y": 0}));
    d.relayout();
    assert_eq!(scrolled(&d), 0.0);
}

#[test]
fn a_scroll_view_says_when_its_near_its_top_and_holds_its_place() {
    let mut d = desk();
    let row = |i: u64, at: u64| {
        [
            json!({"op": "create", "id": 10 + i, "type": "rect", "props": {"w": 50, "h": 20}}),
            json!({"op": "insert", "parent": 3, "child": 10 + i, "index": at}),
        ]
    };
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "scroll", "props": {"h": 100, "near_top": true}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        json!({"op": "create", "id": 3, "type": "vstack", "props": {}}),
        json!({"op": "insert", "parent": 2, "child": 3, "index": 0}),
        json!({"op": "set", "id": 2, "props": {"scroll_to_y": 1e9}}),
    ];
    ops.extend((0..40).flat_map(|i| row(i, i)));
    let window = open(&mut d, 7, Value::Array(ops));
    let view = global(&d, window, 2);
    let told = |out: &[Out]| events(out).iter().filter(|(n, e, _)| *n == 2 && e == "near_top").count();
    let near = |d: &mut Desktop| {
        d.relayout();
        told(&d.drain())
    };
    let scrolled = |d: &Desktop| prop(d, view, "_scroll").as_f64().unwrap_or(0.0);
    assert_eq!(near(&mut d), 0, "it opens at its end");
    assert_eq!(scrolled(&d), 700.0);
    d.scroll_by(view, -550.0);
    assert_eq!(near(&mut d), 0, "a view and a half left above");
    d.scroll_by(view, -100.0);
    assert_eq!(near(&mut d), 1);
    d.scroll_by(view, -10.0);
    assert_eq!(near(&mut d), 0, "told once");

    // Ten rows added above, held: the same rows show.
    let mut ops = vec![json!({"op": "set", "id": 2, "props": {"scroll_hold": true}})];
    ops.extend((0..10).flat_map(|i| row(50 + i, i)));
    let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    assert_eq!(told(&out), 0, "far from the top again");
    assert_eq!(scrolled(&d), 240.0);
    assert_eq!(prop(&d, view, "_scroll_hold"), Value::Null, "for that change only");

    // At the top, with a little added and the place not held: still near, so told again.
    d.scroll_by(view, -240.0);
    assert_eq!(near(&mut d), 1);
    let out = d.call(request(10, "commit", json!({"window": window, "ops": row(70, 0)}), false));
    assert_eq!(told(&out), 1);
    assert_eq!(scrolled(&d), 0.0);
    // Nothing changed: not again.
    assert_eq!(near(&mut d), 0);

    // Too short to scroll: nothing's said, as when it opens, before it has any rows.
    let few = (0..47).map(|i| json!({"op": "destroy", "id": if i < 40 { 10 + i } else { 20 + i }}));
    let out = d.call(request(11, "commit", json!({"window": window, "ops": few.collect::<Vec<_>>()}), false));
    assert_eq!(told(&out), 0);
}

#[test]
fn a_scroll_view_keeps_the_place_of_each_thing_it_shows() {
    let mut d = desk();
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "scroll", "props": {"h": 100, "place": "a"}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
    ];
    for i in 0..40u64 {
        ops.push(
            json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
        );
        ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
    }
    let window = open(&mut d, 7, Value::Array(ops));
    let view = global(&d, window, 2);
    d.relayout();
    let scrolled = |d: &Desktop| prop(d, view, "_scroll").as_f64().unwrap_or(0.0);
    let commit = |d: &mut Desktop, id: u64, props: Value| {
        let ops = json!([{"op": "set", "id": 2, "props": props}]);
        d.call(request(id, "commit", json!({"window": window, "ops": ops}), false));
        d.relayout();
    };
    commit(&mut d, 9, json!({"scroll_to_y": 240}));
    // Something new starts at its top.
    commit(&mut d, 10, json!({"place": "b"}));
    assert_eq!(scrolled(&d), 0.0);
    commit(&mut d, 11, json!({"scroll_to_y": 100}));
    // Back to the first: where it was left; and the second likewise.
    commit(&mut d, 12, json!({"place": "a"}));
    assert_eq!(scrolled(&d), 240.0);
    commit(&mut d, 13, json!({"place": "b"}));
    assert_eq!(scrolled(&d), 100.0);
    // Set again to what it shows: nothing moves.
    commit(&mut d, 14, json!({"place": "b", "scroll_to_y": 60}));
    assert_eq!(scrolled(&d), 60.0);
    // A place asked for along with something new is where it goes.
    commit(&mut d, 15, json!({"place": "c", "scroll_to_y": 30}));
    assert_eq!(scrolled(&d), 30.0);
    // Only so many are kept, and never without the one shown.
    for i in 0..100u64 {
        commit(&mut d, 20 + i, json!({"place": format!("p{i}")}));
    }
    let kept = prop(&d, view, "_places").as_object().map_or(0, |m| m.len());
    assert!(kept <= 64, "{kept} places kept");
    commit(&mut d, 200, json!({"place": "a"}));
    assert_eq!(scrolled(&d), 0.0, "forgotten by now");
}

#[test]
fn tab_scrolls_what_it_focuses_into_view() {
    let mut d = desk();
    let mut ops = vec![
        json!({"op": "create", "id": 4, "type": "scroll", "props": {"grow": 1}}),
        json!({"op": "insert", "parent": 1, "child": 4, "index": 0}),
        json!({"op": "create", "id": 5, "type": "vstack", "props": {}}),
        json!({"op": "insert", "parent": 4, "child": 5, "index": 0}),
    ];
    for id in 10..50 {
        ops.push(json!({"op": "create", "id": id, "type": "button", "props": {"label": "B", "h": 30}}));
        ops.push(json!({"op": "insert", "parent": 5, "child": id, "index": id - 10}));
    }
    let w = open(&mut d, 7, json!(ops));
    d.relayout();
    let scroll = global(&d, w, 4);
    // Whether what has the focus shows, whole.
    let shows = |d: &Desktop| {
        let rects = d.scene.screen_rects();
        let (f, view) = (rects[&d.focus.unwrap()].0, rects[&scroll].0);
        f.y >= view.y && f.y + f.h <= view.y + view.h
    };
    for i in 0..40 {
        d.input(Input::Key { key: Key::Tab, mods: Mods::default() });
        d.relayout();
        assert!(shows(&d), "control {i}");
    }
    let end = num(&d.scene.node(scroll).unwrap().props, "_scroll", 0.0);
    assert!(end > 100.0, "scrolled to the last: {end}");
    // Round to the first, then back to the last.
    d.input(Input::Key { key: Key::Tab, mods: Mods::default() });
    d.relayout();
    assert!(shows(&d));
    d.input(Input::Key { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } });
    d.relayout();
    assert!(shows(&d));
}
