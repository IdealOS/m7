//! Lists and tables: selection, context menus, dragging rows within and between lists, sorting.

use super::*;

/// Where the drop line is, on screen, if it shows.
fn drop_line(d: &mut Desktop) -> Option<Rect> {
    d.relayout();
    d.scene.screen_rects().get(&(DROP + 2)).map(|r| r.0)
}

fn reorders(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "reorder").map(|(_, _, v)| v).collect()
}

fn selections(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "selection").map(|(_, _, v)| v).collect()
}

fn activations(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "activate").map(|(_, _, v)| v).collect()
}

fn with_mods(d: &mut Desktop, mods: Mods, at: (f32, f32)) -> Vec<Out> {
    d.input(Input::Modifiers(mods));
    let out = click(d, at);
    d.input(Input::Modifiers(Mods::default()));
    out
}

#[test]
fn clicks_select_rows_shift_extends_command_toggles_and_a_double_click_activates() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    assert_eq!(selections(&click(&mut d, row_at(r, 2))), [json!([[2, 2]])]);
    assert_eq!(prop(&d, list, "_focus"), json!(true), "the list takes the focus");
    let shift = Mods { shift: true, ..Mods::default() };
    assert_eq!(selections(&with_mods(&mut d, shift, row_at(r, 4))), [json!([[2, 4]])]);
    let cmd = Mods { logo: true, ..Mods::default() };
    assert_eq!(selections(&with_mods(&mut d, cmd, row_at(r, 0))), [json!([[0, 0], [2, 4]])]);
    assert_eq!(selections(&with_mods(&mut d, cmd, row_at(r, 3))), [json!([[0, 0], [2, 2], [4, 4]])]);
    // A second press on the same row soon after activates it, and leaves
    // the selection as the first press made it.
    assert_eq!(selections(&click(&mut d, row_at(r, 5))), [json!([[5, 5]])]);
    let out = click(&mut d, row_at(r, 5));
    assert_eq!((activations(&out), selections(&out)), (vec![json!(5)], vec![]));
    // Below the last row made, but within the 50: still a row.
    assert_eq!(selections(&click(&mut d, row_at(r, 7))), [json!([[7, 7]])]);
}

fn contexts(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "context").map(|(_, _, v)| v).collect()
}

#[test]
fn a_right_click_opens_the_context_menu_at_the_pointer_and_reports_the_choice() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    d.set(list, json!({"context_menu": ["Play next", "Add to Up Next", "Remove"]}));
    let r = list_rect(&mut d, list);
    let at = row_at(r, 1);
    assert!(contexts(&right_click(&mut d, at)).is_empty(), "nothing chosen yet");
    let m = d.menu.as_ref().expect("the menu opens").rect;
    assert_eq!((m.x, m.y), at, "at the pointer");
    // Clicking an item chooses it, telling the list's app.
    let out = click(&mut d, (m.x + 20.0, m.y + 4.0 + 1.5 * ROW));
    assert_eq!(contexts(&out), [json!("Add to Up Next")]);
    assert!(d.menu.is_none());

    // Held, dragged to an item and let go: that chooses too.
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.input(Input::Secondary { pressed: true });
    let m = d.menu.as_ref().expect("open").rect;
    d.input(Input::MotionTo { x: m.x + 20.0, y: m.y + 4.0 + 2.5 * ROW });
    let out = d.input(Input::Secondary { pressed: false }).1;
    assert_eq!(contexts(&out), [json!("Remove")]);

    // Escape closes it, choosing nothing; and where there's no menu, none opens.
    right_click(&mut d, at);
    assert!(contexts(&key(&mut d, Key::Escape)).is_empty());
    assert!(d.menu.is_none());
    d.set(list, json!({"context_menu": []}));
    right_click(&mut d, at);
    assert!(d.menu.is_none(), "an empty menu doesn't open");
}

#[test]
fn a_right_click_selects_an_unselected_row_but_keeps_a_selection_it_is_in() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    d.set(list, json!({"context_menu": ["Play next"]}));
    let r = list_rect(&mut d, list);
    assert_eq!(selections(&right_click(&mut d, row_at(r, 2))), [json!([[2, 2]])], "selects the row");
    assert!(d.menu.is_some(), "and opens the menu");
    d.close_menu();
    let shift = Mods { shift: true, ..Mods::default() };
    with_mods(&mut d, shift, row_at(r, 4));
    assert!(selections(&right_click(&mut d, row_at(r, 3))).is_empty(), "inside the selection: kept");
    assert_eq!(prop(&d, list, "_selected"), json!([[2, 4]]));
    d.close_menu();
    assert_eq!(
        selections(&right_click(&mut d, row_at(r, 0))),
        [json!([[0, 0]])],
        "outside it: just that row"
    );
}

/// A sidebar list (app id 4: five rows of 20, rows 1 and 2 taking drops)
/// beside a list of songs (app id 2: 50 rows of 20, selectable, drag-out).
fn sidebar_and_songs(d: &mut Desktop) -> (NodeId, NodeId) {
    d.scene.set_reduce_motion(true);
    let mut ops = vec![
        json!({"op": "create", "id": 3, "type": "hstack", "props": {"padding": 10, "gap": 10}}),
        json!({"op": "create", "id": 4, "type": "vlist", "props": {
            "count": 5, "row_height": 20, "w": 100, "h": 100, "selectable": "single", "drop_rows": [1, 2]}}),
        json!({"op": "create", "id": 2, "type": "vlist", "props": {
            "count": 50, "row_height": 20, "w": 240, "h": 200, "selectable": "multiple", "drag_out": true}}),
        json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 4, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 2, "index": 1}),
    ];
    for i in 0..5u64 {
        ops.push(json!({"op": "create", "id": 20 + i, "type": "label", "props": {"text": format!("List {i}"), "index": i}}));
        ops.push(json!({"op": "insert", "parent": 4, "child": 20 + i, "index": i}));
    }
    for i in 0..6u64 {
        ops.push(json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Song {i}"), "index": i}}));
        ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
    }
    let w = open(d, 7, Value::Array(ops));
    d.relayout();
    (global(d, w, 4), global(d, w, 2))
}

/// The middle of row `i` of a list with no header at `r`, 20 pixels a row.
fn plain_row(r: Rect, i: usize) -> (f32, f32) {
    (r.x + 40.0, r.y + 20.0 * i as f32 + 10.0)
}

fn drops(out: &[Out]) -> Vec<(NodeId, Value)> {
    events(out).into_iter().filter(|(_, e, _)| e == "drop").map(|(n, _, v)| (n, v)).collect()
}

#[test]
fn a_selection_drags_onto_another_lists_row_and_that_list_hears_the_drop() {
    let mut d = desk();
    let (side, songs) = sidebar_and_songs(&mut d);
    let (b, s) = (list_rect(&mut d, side), list_rect(&mut d, songs));
    click(&mut d, plain_row(s, 1));
    with_mods(&mut d, Mods { shift: true, ..Mods::default() }, plain_row(s, 3));

    // Pressing inside the selection keeps it, so all of it can be dragged.
    d.input(Input::MotionTo { x: plain_row(s, 2).0, y: plain_row(s, 2).1 });
    assert!(selections(&d.input(Input::Button { pressed: true }).1).is_empty());
    assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]));
    let target = plain_row(b, 1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        let (x, y) = plain_row(s, 2);
        d.input(Input::MotionTo { x: x + (target.0 - x) * t, y: y + (target.1 - y) * t });
    }
    let outline = d.scene.screen_rects()[&(DROP + 1)].0;
    assert!(outline.contains(target.0, target.1), "the row it would drop on shows: {outline:?}");
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(drops(&out), [(4, json!({"row": 1, "source": 2}))]);
    assert!(reorders(&out).is_empty() && selections(&out).is_empty());
    assert!(d.scene.node(DROP).is_none(), "the outline goes");
    assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]), "the songs stay selected");
    assert_eq!(d.focus, Some(songs), "and their list keeps the focus");
}

#[test]
fn rows_that_take_no_drops_and_escape_drop_nothing() {
    let mut d = desk();
    let (side, songs) = sidebar_and_songs(&mut d);
    let (b, s) = (list_rect(&mut d, side), list_rect(&mut d, songs));
    let out = drag(&mut d, plain_row(s, 0), plain_row(b, 0));
    assert!(drops(&out).is_empty(), "row 0 takes no drops");
    assert!(drops(&drag(&mut d, plain_row(s, 0), plain_row(s, 4))).is_empty(), "nor the list itself");

    d.input(Input::MotionTo { x: plain_row(s, 0).0, y: plain_row(s, 0).1 });
    d.input(Input::Button { pressed: true });
    d.input(Input::MotionTo { x: plain_row(b, 2).0, y: plain_row(b, 2).1 });
    assert!(d.scene.node(DROP).is_some());
    key(&mut d, Key::Escape);
    assert!(d.scene.node(DROP).is_none(), "Escape cancels");
    assert!(drops(&d.input(Input::Button { pressed: false }).1).is_empty());
}

#[test]
fn a_click_inside_a_selection_of_a_drag_out_list_selects_just_that_row_on_letting_go() {
    let mut d = desk();
    let (_, songs) = sidebar_and_songs(&mut d);
    let s = list_rect(&mut d, songs);
    click(&mut d, plain_row(s, 1));
    with_mods(&mut d, Mods { shift: true, ..Mods::default() }, plain_row(s, 3));
    d.input(Input::MotionTo { x: plain_row(s, 2).0, y: plain_row(s, 2).1 });
    d.input(Input::Button { pressed: true });
    assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]), "not yet");
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(selections(&out), [json!([[2, 2]])]);
}

#[test]
fn a_menu_opened_near_the_bottom_of_the_screen_goes_up_to_stay_on_it() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let items: Vec<String> = (0..6).map(|i| format!("Item {i}")).collect();
    d.set(list, json!({"context_menu": items}));
    let r = list_rect(&mut d, list);
    // Move the window down so its rows are near the bottom of the screen.
    let frame = d.apps.frame_of(d.apps.windows().next().unwrap()).unwrap();
    d.set(frame, json!({"y": 800.0 - r.h - 60.0}));
    let r = list_rect(&mut d, list);
    right_click(&mut d, row_at(r, 5));
    let m = d.menu.as_ref().expect("open").rect;
    assert!(m.y + m.h <= 800.0, "on screen: {m:?}");
}

#[test]
fn keys_move_through_a_focused_list_and_keep_the_row_in_view() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 1));
    assert_eq!(selections(&key(&mut d, Key::Down)), [json!([[2, 2]])]);
    let shift = Mods { shift: true, ..Mods::default() };
    key_with(&mut d, Key::Down, shift);
    let out = d.input(Input::Key { key: Key::Down, mods: shift }).1;
    assert_eq!(selections(&out), [json!([[2, 4]])]);
    let out = d.input(Input::Key { key: Key::Char('a'), mods: Mods { logo: true, ..Mods::default() } }).1;
    assert_eq!(selections(&out), [json!([[0, 49]])], "Command-A selects every row, made or not");
    assert_eq!(activations(&key(&mut d, Key::Enter)), [json!(4)], "Enter plays the row the keyboard is on");
    // End goes to the last row, scrolling it into view: 50 rows of 20 in
    // 200 less the header's height of rows.
    assert_eq!(selections(&key(&mut d, Key::End)), [json!([[49, 49]])]);
    let header = d.scene.table_metrics(list).header;
    assert_eq!(prop(&d, list, "_scroll"), json!(1000.0 - (200.0 - header)));
    key(&mut d, Key::Home);
    assert_eq!(prop(&d, list, "_scroll"), json!(0.0));
}

#[test]
fn an_apps_late_echo_of_a_selection_leaves_it_but_a_new_one_replaces_it() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 1));
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    let set = |d: &mut Desktop, v: Value| {
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"selected": v}}]});
        d.call(request(9, "commit", ops, false));
    };
    set(&mut d, json!([[1, 1]]));
    assert_eq!(prop(&d, list, "_selected"), json!([[3, 3]]), "an old echo changes nothing");
    set(&mut d, json!([[2, 2]]));
    set(&mut d, json!([[3, 3]]));
    assert_eq!(prop(&d, list, "_selected"), json!([[3, 3]]));
    set(&mut d, json!([[10, 12]]));
    assert_eq!(prop(&d, list, "_selected"), json!([[10, 12]]), "the app's own selection");
}

#[test]
fn an_app_can_choose_a_row_the_user_had_selected_before() {
    // As when sorting moves what's selected to a row clicked a while ago.
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 1));
    click(&mut d, row_at(r, 3));
    d.apps.age_reports(std::time::Duration::from_secs(2));
    let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"selected": [[1, 1]]}}]});
    d.call(request(9, "commit", ops, false));
    assert_eq!(prop(&d, list, "_selected"), json!([[1, 1]]));
}

#[test]
fn a_selection_the_app_chooses_is_scrolled_into_view() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let set = |d: &mut Desktop, props: Value| {
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": props}]});
        d.call(request(9, "commit", ops, false));
        d.relayout();
    };
    let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
    let view =
        table::body(list_rect(&mut d, list), &d.scene.node(list).unwrap().props, d.scene.table_metrics(list))
            .h as f64;
    // Row 30 is far below: it's scrolled to, just enough to show it at the bottom.
    set(&mut d, json!({"selected": [[30, 30]]}));
    assert_eq!(scrolled(&d), 31.0 * 20.0 - view);
    assert_eq!(prop(&d, list, "_reveal_row"), Value::Null, "done once, not kept");
    // A row already showing doesn't move the list.
    let before = scrolled(&d);
    set(&mut d, json!({"selected": [[28, 28]]}));
    assert_eq!(scrolled(&d), before);
    // One above it: scrolled up, to show it at the top.
    set(&mut d, json!({"selected": [[2, 4]]}));
    assert_eq!(scrolled(&d), 40.0);
    // Scrolled to a row the app asks for, that one wins.
    set(&mut d, json!({"selected": [[45, 45]], "scroll_to_row": 10}));
    assert_eq!(scrolled(&d), 200.0);
    // No selection: nothing to show.
    set(&mut d, json!({"selected": []}));
    assert_eq!(scrolled(&d), 200.0);
}

#[test]
fn a_selection_the_user_made_isnt_scrolled_back_to_by_the_apps_echo() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 1));
    // The user scrolls the selected row out of view, then the app repeats
    // the selection it heard: the list stays where the user put it.
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 60.0 });
    d.input(Input::Scroll { dx: 0.0, dy: 300.0 });
    d.relayout();
    let scrolled = prop(&d, list, "_scroll");
    assert!(scrolled.as_f64().unwrap_or(0.0) > 100.0, "{scrolled}");
    let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"selected": [[1, 1]]}}]});
    d.call(request(9, "commit", ops, false));
    d.relayout();
    assert_eq!(prop(&d, list, "_scroll"), scrolled);
}

#[test]
fn a_tree_hears_left_and_right_and_its_apps_selection_moves_the_keyboard() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let set = |d: &mut Desktop, props: Value| {
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": props}]});
        d.call(request(9, "commit", ops, false));
    };
    set(&mut d, json!({"tree": true}));
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 3));
    let expands = |out: &[Out]| -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "expand").map(|(_, _, v)| v).collect()
    };
    assert_eq!(expands(&key(&mut d, Key::Right)), vec![json!([3, true])]);
    assert_eq!(expands(&key(&mut d, Key::Left)), vec![json!([3, false])]);
    assert_eq!(prop(&d, list, "_scroll_x"), Value::Null, "a tree doesn't scroll sideways on them");
    // The app moves to the row's parent: the arrows go on from there.
    set(&mut d, json!({"selected": [[1, 1]]}));
    assert_eq!(prop(&d, list, "_cursor_row"), json!(1));
    assert_eq!(selections(&key(&mut d, Key::Down)), vec![json!([[2, 2]])]);
    assert_eq!(expands(&key(&mut d, Key::Right)), vec![json!([2, true])]);
}

#[test]
fn a_table_narrower_than_its_columns_scrolls_sideways() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10, "align": "start"}},
        {"op": "create", "id": 2, "type": "vlist", "props": {
            "count": 3, "row_height": 20, "h": 120, "w": 150, "selectable": "single",
            "columns": [
                {"key": "n", "title": "#", "width": 40},
                {"key": "title", "title": "Title", "width": 120, "grow": 1},
                {"key": "time", "title": "Time", "width": 60},
            ]}},
        {"op": "create", "id": 10, "type": "hstack", "props": {"index": 0}},
        {"op": "create", "id": 100, "type": "label", "props": {"text": "1"}},
        {"op": "create", "id": 200, "type": "label", "props": {"text": "Song", "truncate": true}},
        {"op": "create", "id": 300, "type": "label", "props": {"text": "3:30"}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 10, "index": 0},
        {"op": "insert", "parent": 10, "child": 100, "index": 0},
        {"op": "insert", "parent": 10, "child": 200, "index": 1},
        {"op": "insert", "parent": 10, "child": 300, "index": 2}
    ]);
    let w = open(&mut d, 7, ops);
    let list = global(&d, w, 2);
    let r = list_rect(&mut d, list);
    assert_eq!(r.w, 150.0);
    let time = |d: &mut Desktop| {
        d.relayout();
        d.scene.screen_rects()[&global(d, w, 300)].0.x - r.x
    };
    // The columns are 220 wide in all: the time column starts past the edge.
    let pad = d.scene.table_metrics(list).pad;
    assert_eq!(time(&mut d), 160.0 + pad);
    move_to(&mut d, (r.x + 50.0, r.y + 50.0));
    d.input(Input::Scroll { dx: 30.0, dy: 2.0 });
    assert_eq!(prop(&d, list, "_scroll_x"), json!(30.0), "a trackpad's sideways scroll");
    assert_eq!(time(&mut d), 130.0 + pad, "the rows move with it");
    d.input(Input::Modifiers(Mods { shift: true, ..Mods::default() }));
    d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
    d.input(Input::Modifiers(Mods::default()));
    assert_eq!(
        prop(&d, list, "_scroll_x"),
        json!(70.0),
        "Shift turns the wheel sideways, as far as the columns go"
    );
    // The header moves too: its right end is now the Time column's.
    assert_eq!(
        table::header_hit(
            &d.scene.node(list).unwrap().props,
            r,
            d.scene.table_metrics(list),
            r.x + 140.0,
            r.y + 5.0
        ),
        Some(table::Hit::Title(2))
    );
    // Left and Right scroll a focused table.
    click(&mut d, (r.x + 50.0, r.y + table::HEADER + 10.0));
    key(&mut d, Key::Left);
    assert_eq!(prop(&d, list, "_scroll_x"), json!(22.0));
    // The thumb along the bottom drags; pressing the track jumps there.
    let bottom = r.y + r.h - 4.0;
    press_at(&mut d, (r.x + 145.0, bottom));
    assert_eq!(prop(&d, list, "_thumb_x"), json!("active"));
    assert_eq!(prop(&d, list, "_scroll_x"), json!(70.0));
    move_to(&mut d, (r.x - 50.0, bottom));
    d.input(Input::Button { pressed: false });
    assert_eq!((prop(&d, list, "_scroll_x"), prop(&d, list, "_thumb_x")), (json!(0.0), Value::Null));
    assert_eq!(prop(&d, list, "_selected"), json!([[0, 0]]), "presses on the scrollbar select nothing");
    // Narrower columns that fit bring it back.
    d.input(Input::Scroll { dx: 50.0, dy: 0.0 });
    let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"columns": [{"key": "n", "title": "#", "width": 40}]}}]});
    d.call(request(9, "commit", ops, false));
    d.relayout();
    assert_eq!(prop(&d, list, "_scroll_x"), json!(0.0));
}

#[test]
fn a_tables_cells_fill_its_columns_and_its_header_sorts_and_resizes_them() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    let cell = |d: &mut Desktop, app_id: NodeId| {
        d.relayout();
        d.scene.screen_rects()[&global(d, w, app_id)].0
    };
    // 40 + (grow) + 60 across the list, each cell inset by the sheet's
    // `.table-header` padding either side, under its height.
    let m = d.scene.table_metrics(list);
    assert_eq!((m.pad, m.header), (7.0, 24.0), "the system sheet's");
    let (n, title, time) = (cell(&mut d, 100), cell(&mut d, 200), cell(&mut d, 300));
    assert_eq!((n.x - r.x, n.w), (m.pad, 40.0 - 2.0 * m.pad));
    assert_eq!((title.x - r.x, title.w), (40.0 + m.pad, r.w - 100.0 - 2.0 * m.pad));
    assert_eq!((time.x - r.x, time.w), (r.w - 60.0 + m.pad, 60.0 - 2.0 * m.pad));
    assert_eq!(cell(&mut d, 10).y, r.y + m.header, "rows start below the header");

    // Clicking a sortable title asks the app to sort by it; others do nothing.
    let header = |x: f32| (r.x + x, r.y + m.header / 2.0);
    let sorts = |out: &[Out]| {
        events(out).into_iter().filter(|(_, e, _)| e == "sort").map(|(_, _, v)| v).collect::<Vec<_>>()
    };
    assert_eq!(sorts(&click(&mut d, header(r.w - 30.0))), [json!("time")]);
    assert_eq!(sorts(&click(&mut d, header(20.0))), Vec::<Value>::new());
    // Pressed and dragged off the title before letting go: no sort.
    press_at(&mut d, header(100.0));
    assert_eq!(prop(&d, list, "_header_pressed"), json!(1));
    move_to(&mut d, (r.x + 100.0, r.y + 120.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert!(sorts(&out).is_empty());
    assert_eq!(prop(&d, list, "_header_pressed"), Value::Null);

    // Dragging the divider after # widens it, and the title column, which
    // takes what's left, gives way; the app hears once, at the end.
    press_at(&mut d, header(40.0));
    let out = move_to(&mut d, (r.x + 70.0, r.y + 10.0));
    assert!(events(&out).is_empty());
    // # is 70 wide now.
    assert_eq!((cell(&mut d, 100).w, cell(&mut d, 200).x - r.x), (70.0 - 2.0 * m.pad, 70.0 + m.pad));
    let out = d.input(Input::Button { pressed: false }).1;
    let widths: Vec<_> =
        events(&out).into_iter().filter(|(_, e, _)| e == "columns").map(|(_, _, v)| v).collect();
    assert_eq!(widths, [json!({"n": 70.0, "title": 120.0, "time": 60.0})]);
    // New columns from the app replace the widths dragged.
    let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"columns": [{"key": "n", "title": "#", "width": 50}]}}]});
    d.call(request(9, "commit", ops, false));
    assert_eq!(prop(&d, list, "_widths"), Value::Null);
    assert_eq!(cell(&mut d, 100).w, 50.0 - 2.0 * m.pad);
}

#[test]
fn the_divider_between_two_growing_columns_follows_the_pointer() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let columns = json!([
        {"key": "name", "title": "Name", "width": 60, "grow": 1, "sortable": true},
        {"key": "title", "title": "Title", "width": 80, "grow": 1, "sortable": true},
        {"key": "time", "title": "Time", "width": 60},
    ]);
    let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"columns": columns}}]});
    d.call(request(9, "commit", ops, false));
    d.relayout();
    let r = list_rect(&mut d, list);
    let pad = d.scene.table_metrics(list).pad;
    let lefts = |d: &mut Desktop| {
        d.relayout();
        [200, 300].map(|id| d.scene.screen_rects()[&global(d, w, id)].0.x - r.x - pad)
    };
    let [edge, time] = lefts(&mut d);
    let out = drag(&mut d, (r.x + edge, r.y + 10.0), (r.x + edge - 30.0, r.y + 10.0));
    let heard = events(&out).into_iter().filter(|(_, e, _)| e == "columns").count();
    assert_eq!(heard, 1, "the app hears once, at the end");
    let [now, still] = lefts(&mut d);
    assert!((now - (edge - 30.0)).abs() <= 1.0, "{edge} to {now}");
    assert!((still - time).abs() <= 1.0, "the columns after them stay: {time} to {still}");
}

#[test]
fn dragging_a_lists_row_moves_it_and_the_app_hears_once_on_drop() {
    let mut d = desk();
    let (_, list) = reorderable(&mut d);
    let r = list_rect(&mut d, list);
    // Hold row 1 by its blank part, away from its button.
    let x = r.x + r.w - 60.0;
    let out = press_at(&mut d, (x, r.y + 30.0));
    assert!(events(&out).is_empty(), "{out:?}");
    // A small wobble is still a click, not a drag.
    move_to(&mut d, (x, r.y + 32.0));
    assert!(d.scene.node(DROP).is_none());
    // Down past row 3's middle: the line shows below row 2, where the row will
    // go, and the app hears nothing while the drag goes on.
    let mut out = move_to(&mut d, (x, r.y + 50.0));
    out.extend(move_to(&mut d, (x, r.y + 62.0)));
    assert!(events(&out).is_empty(), "nothing to the app mid-drag: {out:?}");
    let line = drop_line(&mut d).expect("the drop line shows");
    assert!((line.y + line.h / 2.0 - (r.y + 60.0)).abs() < 0.5, "between rows 2 and 3: {line:?} in {r:?}");
    let outline = d.scene.screen_rects()[&(DROP + 1)].0;
    assert_eq!((outline.y, outline.h), (r.y + 20.0, 20.0), "the row being dragged is outlined");
    // Next to where it started, it wouldn't move: no line.
    move_to(&mut d, (x, r.y + 38.0));
    assert!(drop_line(&mut d).is_none());
    assert!(d.scene.node(DROP + 1).is_some(), "still dragging");
    // Up above row 0, and let go: one event, and the indicator goes.
    move_to(&mut d, (x, r.y + 4.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(reorders(&out), [json!([1, 0])]);
    assert!(d.scene.node(DROP).is_none());
    // Dropped next to itself: nothing to tell.
    press_at(&mut d, (x, r.y + 50.0));
    move_to(&mut d, (x, r.y + 58.0));
    assert!(reorders(&d.input(Input::Button { pressed: false }).1).is_empty());
}

/// A table of draggable "cards": 5 and 6 in pile "a" (6 on 5, lower down),
/// 7 in pile "b", each a drop target for its pile, sliding when moved.
fn card_table(d: &mut Desktop) -> u64 {
    let slide = json!({"x": [180, "ease-out"], "y": [180, "ease-out"]});
    let card = |id: u64, pile: &str, rank: u32, x: u32, y: u32| {
        json!({"op": "create", "id": id, "type": "rect", "props": {
            "x": x, "y": y, "w": 50, "h": 70, "color": "#ffffff",
            "drag": {"group": pile, "rank": rank}, "drop_target": pile, "transition": slide}})
    };
    open(
        d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "group", "props": {"w": 300, "h": 250}},
            card(5, "a", 0, 10, 10),
            card(6, "a", 1, 10, 30),
            card(7, "b", 0, 100, 10),
            {"op": "create", "id": 8, "type": "rect", "props": {"x": 200, "y": 10, "w": 50, "h": 70, "drop_target": "c"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 8, "index": 0},
            {"op": "insert", "parent": 2, "child": 5, "index": 1},
            {"op": "insert", "parent": 2, "child": 6, "index": 2},
            {"op": "insert", "parent": 2, "child": 7, "index": 3},
            {"op": "listen", "id": 5, "events": ["click"]},
            {"op": "listen", "id": 6, "events": ["click"]},
            {"op": "listen", "id": 7, "events": ["click"]}
        ]),
    )
}

/// Where on screen the top 10 pixels of card `id` are (the part card 6 doesn't cover).
fn card_top(d: &mut Desktop, w: u64, id: NodeId) -> (f32, f32) {
    let node = global(d, w, id);
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&node];
    (r.x + 25.0, r.y + 10.0)
}

fn xy(d: &Desktop, node: NodeId) -> (f64, f64) {
    (prop(d, node, "x").as_f64().unwrap(), prop(d, node, "y").as_f64().unwrap())
}

#[test]
fn a_dragged_node_takes_the_ones_above_it_and_its_app_hears_where_it_was_dropped() {
    let mut d = desk();
    let w = card_table(&mut d);
    let [c5, c6, c7] = [5, 6, 7].map(|id| global(&d, w, id));
    let group = d.scene.parent(c5).unwrap();
    let at = card_top(&mut d, w, 5);
    press_at(&mut d, at);
    assert_eq!(prop(&d, c5, "pressed"), true);
    move_to(&mut d, (at.0 + 2.0, at.1 + 2.0));
    assert_eq!(xy(&d, c5), (10.0, 10.0), "two pixels is still a click");
    move_to(&mut d, (at.0 + 90.0, at.1 + 5.0));
    assert_eq!(prop(&d, c5, "pressed"), false, "the drag took the press");
    assert_eq!(xy(&d, c5), (100.0, 15.0), "it follows the pointer, not sliding");
    assert_eq!(xy(&d, c6), (100.0, 35.0), "and takes the card on it");
    assert_eq!(xy(&d, c7), (100.0, 10.0), "but not another pile's");
    assert!(!d.scene.animating());
    let children = &d.scene.node(group).unwrap().children;
    assert_eq!(&children[2..], [c5, c6], "drawn over the rest");
    // Let go over pile "b": its app hears that, once, and no click.
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), [(5, "drag_drop".into(), json!({"target": "b"}))]);
    let children = &d.scene.node(group).unwrap().children;
    assert_eq!(&children[1..], [c5, c6, c7], "back in their places among the rest");
    assert_eq!(xy(&d, c5), (100.0, 15.0), "waiting where it was let go for the app's answer");
    // The app's answer: the cards go to pile "b", sliding from where they were let go.
    commit(
        &mut d,
        50,
        w,
        json!([{"op": "set", "id": 5, "props": {"x": 100, "y": 30}}, {"op": "set", "id": 6, "props": {"x": 100, "y": 50}}]),
    );
    assert_eq!(xy(&d, c5), (100.0, 30.0));
    assert_eq!(xy(&d, c6), (100.0, 50.0));
    assert!(d.scene.animating(), "sliding there");
    assert!(d.scene.overridden(c5).is_none(), "nothing of the drag is left on it");
}

#[test]
fn dropped_nodes_the_app_doesnt_move_slide_back_and_a_set_during_the_drag_waits() {
    let mut d = desk();
    let w = card_table(&mut d);
    let c6 = global(&d, w, 6);
    let at = card_top(&mut d, w, 6);
    press_at(&mut d, at);
    move_to(&mut d, (at.0 + 200.0, at.1));
    assert_eq!(xy(&d, c6), (210.0, 30.0));
    // The app moves it mid-drag: that waits until the drag is over.
    commit(&mut d, 50, w, json!([{"op": "set", "id": 6, "props": {"y": 32}}]));
    assert_eq!(xy(&d, c6), (210.0, 30.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), [(6, "drag_drop".into(), json!({"target": "c"}))], "a target that isn't a card");
    // No answer: after a while it slides back, to the place the app gave it.
    d.tick(Instant::now() + SETTLE + Duration::from_millis(10));
    assert_eq!(xy(&d, c6), (10.0, 32.0));
    assert!(d.scene.animating());
}

#[test]
fn letting_go_over_nothing_names_no_target_and_escape_cancels_a_drag() {
    let mut d = desk();
    let w = card_table(&mut d);
    let c7 = global(&d, w, 7);
    let at = card_top(&mut d, w, 7);
    press_at(&mut d, at);
    move_to(&mut d, (at.0, at.1 + 150.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), [(7, "drag_drop".into(), json!({"target": null}))]);
    assert_eq!(xy(&d, c7), (100.0, 160.0), "waiting for the app");
    // No answer: it slides back.
    let now = Instant::now();
    d.tick(now + SETTLE + Duration::from_millis(10));
    d.tick(now + Duration::from_secs(2));
    assert_eq!(xy(&d, c7), (100.0, 10.0));
    let at = card_top(&mut d, w, 7);
    // Escape: it slides back, and letting go is neither a drop nor a click.
    press_at(&mut d, at);
    move_to(&mut d, (at.0 + 60.0, at.1 + 60.0));
    assert_ne!(xy(&d, c7), (100.0, 10.0));
    assert!(events(&key(&mut d, Key::Escape)).is_empty());
    assert_eq!(xy(&d, c7), (100.0, 10.0));
    assert!(d.scene.animating(), "sliding back");
    let out = d.input(Input::Button { pressed: false }).1;
    assert!(events(&out).is_empty(), "{out:?}");
    // A press that doesn't move is a click, as before.
    d.tick(Instant::now() + Duration::from_secs(2));
    let at = card_top(&mut d, w, 7);
    let out = click(&mut d, at);
    assert_eq!(events(&out), [(7, "click".into(), Value::Null)]);
}

#[test]
fn a_rows_button_clicks_when_let_go_and_drags_the_row_when_moved() {
    let mut d = desk();
    let (w, list) = reorderable(&mut d);
    let r = list_rect(&mut d, list);
    let button = global(&d, w, 100);
    let at = center(&mut d, button);
    let out = click(&mut d, at);
    assert_eq!(events(&out), [(100, "click".into(), Value::Null)], "a click is a click");
    // Pressed, then dragged down to below row 3: the row moves; no click.
    press_at(&mut d, at);
    assert_eq!(prop(&d, button, "pressed"), true);
    move_to(&mut d, (at.0, r.y + 50.0));
    assert_eq!(prop(&d, button, "pressed"), false, "the drag took the press");
    assert_eq!(d.focus, None, "and the focus the press gave the button");
    move_to(&mut d, (at.0, r.y + 78.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), [(2, "reorder".into(), json!([0, 3]))]);
}

#[test]
fn escape_cancels_dragging_a_row_and_other_lists_dont_drag() {
    let mut d = desk();
    let (w, list) = reorderable(&mut d);
    let r = list_rect(&mut d, list);
    let x = r.x + r.w - 60.0;
    press_at(&mut d, (x, r.y + 10.0));
    move_to(&mut d, (x, r.y + 62.0));
    assert!(drop_line(&mut d).is_some());
    assert!(events(&key(&mut d, Key::Escape)).is_empty());
    assert!(d.scene.node(DROP).is_none(), "the indicator goes");
    // Moving on and letting go does nothing more.
    let mut out = move_to(&mut d, (x, r.y + 90.0));
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert!(reorders(&out).is_empty(), "{out:?}");
    assert!(d.scene.node(DROP).is_none());
    // A list that doesn't ask can't be reordered.
    let set = json!([{"op": "set", "id": 2, "props": {"reorder": false}}]);
    d.call(request(9, "commit", json!({"window": w, "ops": set}), false));
    press_at(&mut d, (x, r.y + 10.0));
    move_to(&mut d, (x, r.y + 62.0));
    assert!(d.scene.node(DROP).is_none());
    assert!(reorders(&d.input(Input::Button { pressed: false }).1).is_empty());
    // A list that goes away mid-drag takes the drag with it.
    let set = json!([{"op": "set", "id": 2, "props": {"reorder": true}}]);
    d.call(request(10, "commit", json!({"window": w, "ops": set}), false));
    press_at(&mut d, (x, r.y + 10.0));
    move_to(&mut d, (x, r.y + 62.0));
    assert!(drop_line(&mut d).is_some());
    let gone = json!([{"op": "destroy", "id": 3}]);
    d.call(request(11, "commit", json!({"window": w, "ops": gone}), false));
    assert!(d.scene.node(DROP).is_none());
    assert!(events(&d.input(Input::Button { pressed: false }).1).is_empty());
}

#[test]
fn holding_a_dragged_row_near_the_lists_edge_scrolls_it() {
    let mut d = desk();
    let (_, list) = reorderable(&mut d);
    let r = list_rect(&mut d, list);
    let x = r.x + r.w - 60.0;
    press_at(&mut d, (x, r.y + 30.0));
    move_to(&mut d, (x, r.y + 50.0));
    let t0 = Instant::now();
    assert!(!d.tick(t0), "in the middle, nothing scrolls");
    assert_eq!(prop(&d, list, "_scroll"), Value::Null);
    // At the bottom edge, it scrolls on every frame, telling the app new rows.
    move_to(&mut d, (x, r.y + r.h - 1.0));
    assert!(d.next_wake(t0) <= t0 + Duration::from_millis(16), "frames come while it scrolls");
    let mut out = Vec::new();
    let mut t = t0;
    for _ in 0..10 {
        t += Duration::from_millis(16);
        assert!(d.tick(t));
        out.extend(d.drain());
    }
    let scrolled = prop(&d, list, "_scroll").as_f64().unwrap() as f32;
    assert!(scrolled > 50.0, "it scrolled: {scrolled}");
    assert!(events(&out).iter().any(|(_, e, _)| e == "range"), "the app makes the rows coming into view");
    assert!(reorders(&out).is_empty());
    // The line follows: it stays under the pointer as the rows go by.
    let line = drop_line(&mut d).expect("shows");
    assert!(line.y > r.y + r.h - 25.0 && line.y + line.h <= r.y + r.h, "in view: {line:?} in {r:?}");
    // Back in the middle, it stops.
    move_to(&mut d, (x, r.y + 50.0));
    t += Duration::from_millis(16);
    d.tick(t);
    let stopped = prop(&d, list, "_scroll").as_f64().unwrap();
    t += Duration::from_millis(16);
    d.tick(t);
    assert_eq!(prop(&d, list, "_scroll").as_f64().unwrap(), stopped);
    // Let go: the row goes to the gap nearest the pointer, scrolling counted.
    let gap = ((50.0 + stopped) / 20.0).round() as u64;
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(reorders(&out), [json!([1, gap - 1])]);
    // Up at the top edge, it scrolls back, and stops at the top.
    press_at(&mut d, (x, r.y + 50.0));
    move_to(&mut d, (x, r.y + 30.0));
    move_to(&mut d, (x, r.y - 40.0));
    for _ in 0..100 {
        t += Duration::from_millis(16);
        if !d.tick(t) {
            break;
        }
    }
    assert_eq!(prop(&d, list, "_scroll").as_f64().unwrap(), 0.0);
    assert!(!d.tick(t + Duration::from_millis(16)), "at the top it stops asking for frames");
    key(&mut d, Key::Escape);
}

#[test]
fn the_switcher_shows_briefly_and_the_launcher_lists_and_launches_apps() {
    let mut d = desk();
    open(&mut d, 7, json!([]));
    open(&mut d, 20, json!([]));
    let effect = d.input(Input::Key { key: Key::Tab, mods: Mods { alt: true, ..Mods::default() } }).0;
    assert!(effect.raised.is_some());
    assert!(d.scene.node(SWITCHER).is_some());
    d.tick(Instant::now() + Duration::from_secs(2));
    assert!(d.scene.node(SWITCHER).is_none(), "gone after a moment");

    let out = click(&mut d, (20.0, 15.0));
    let [Out::Request { token, to, method, .. }] = &out[..] else { panic!("{out:?}") };
    assert_eq!((to.as_str(), method.as_str()), ("db", "query"));
    let docs = json!({"docs": [
        {"id": "a", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.moxon-os.notes", "name": "Notes"}},
        {"id": "b", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.moxon-os.counter", "name": "Counter"}}
    ]});
    d.call(Call::Reply { token: *token, result: Ok(docs) });
    assert!(d.scene.node(MENU).is_some());
    let out = key(&mut d, Key::Down);
    assert!(out.is_empty());
    let out = key(&mut d, Key::Enter);
    assert_eq!(
        out,
        [Out::Request {
            token: 0,
            to: "session".into(),
            method: "launch".into(),
            params: json!({"app": "org.moxon-os.notes"})
        }],
        "sorted by name: Counter, Notes"
    );
}

#[test]
fn a_focused_lists_selected_rows_take_the_sheets_row_styles() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    let text = |d: &mut Desktop, row: NodeId| {
        d.draw_list();
        d.scene.style(global(d, w, 200 + row)).color
    };
    let plain = text(&mut d, 1);
    click(&mut d, row_at(r, 1));
    let s = d.scene.style(list);
    let (accent, on_accent) = (s.var("accent"), s.var("accent-text"));
    assert_eq!(text(&mut d, 1), on_accent, "a selected row's text, from .list-row:selected");
    assert_eq!(text(&mut d, 2), plain, "the rows not selected keep theirs");
    // The selection's background is the sheet's, painted under the row.
    let row = d.scene.screen_rects()[&global(&d, w, 11)].0;
    let painted = d
        .draw_list()
        .layers
        .iter()
        .flat_map(|l| l.quads.clone())
        .any(|q| q.color == accent && q.rect.y == row.y && q.rect.h == row.h);
    assert!(painted, "the selected row is painted in the accent");
    // Rows are :odd by their index.
    let edits = crate::style::Sheet::parse(".list-row:odd { color: #123456 }").strict().unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    assert_eq!(text(&mut d, 3), crate::css_color::parse("#123456").unwrap());
    assert_ne!(text(&mut d, 2), crate::css_color::parse("#123456").unwrap());
}

#[test]
fn a_tables_grid_lines_come_from_its_table_grid_part() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let red = crate::css_color::parse("#ff0000").unwrap();
    let lines = |d: &mut Desktop, css: &str| {
        let edits = crate::style::Sheet::parse(css).strict().unwrap();
        d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
        let quads: Vec<_> =
            d.draw_list().layers.iter().flat_map(|l| l.quads.clone()).filter(|q| q.color == red).collect();
        let across = quads.iter().filter(|q| q.rect.h == 1.0 && q.rect.w > 1.0).count();
        (across, quads.len() - across)
    };
    let r = list_rect(&mut d, list);
    let header = d.scene.table_metrics(list).header;
    // A line under each row that shows (20px rows), and between the 3 columns.
    let rows = ((r.h - header) / 20.0).ceil() as usize;
    assert_eq!(lines(&mut d, ".table-grid { border-width: 1px; border-color: #ff0000 }"), (rows, 2));
    assert_eq!(lines(&mut d, ".table-grid { border-bottom: 1px solid #ff0000 }"), (rows, 0), "rows alone");
    assert_eq!(lines(&mut d, ".table-grid { border-right: 1px solid #ff0000 }"), (0, 2), "columns alone");
    assert_eq!(lines(&mut d, ".table-grid { border-color: #ff0000 }"), (0, 0), "none without a width");
}

#[test]
fn an_apps_own_sheet_restyles_its_list_rows_at_once() {
    let mut d = desk();
    let (w, _) = song_table(&mut d);
    let text = |d: &mut Desktop, row: NodeId| {
        d.draw_list();
        d.scene.style(global(d, w, 200 + row)).color
    };
    let plain = text(&mut d, 2);
    let blue = crate::css_color::parse("#123456").unwrap();
    // The app's sheet, swapped while the window is open, with nothing else changing.
    let css = ".list-row:odd { color: #123456 }";
    d.call(request(50, "set_style", json!({"window": w, "style": css}), false));
    assert_eq!(text(&mut d, 3), blue, "an odd row, from the app's sheet");
    assert_eq!(text(&mut d, 2), plain);
    d.call(request(51, "set_style", json!({"window": w}), false));
    assert_eq!(text(&mut d, 3), plain, "and back");
}

#[test]
fn in_a_selected_row_the_themes_text_colours_give_way_to_the_rows() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    // As a tree table's cells do: each names a theme colour of its own.
    for (id, color) in [(101, "$muted"), (201, "$text"), (301, "$accent"), (202, "$text"), (302, "#123456")] {
        let cell = global(&d, w, id);
        d.set(cell, json!({"color": color}));
    }
    let ink = |d: &mut Desktop, id: u64| {
        let node = global(d, w, id);
        d.draw_list().layers.iter().flat_map(|l| l.texts.clone()).find(|t| t.node == node).unwrap().color
    };
    let s = d.scene.style(list);
    let (text, muted, accent, on_accent) =
        (s.var("text"), s.var("muted"), s.var("accent"), s.var("accent-text"));
    assert_eq!([101, 201, 301].map(|c| ink(&mut d, c)), [muted, text, accent], "not selected");
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 1));
    assert_eq!([101, 201, 301].map(|c| ink(&mut d, c)), [on_accent; 3], "selected");
    assert_eq!(ink(&mut d, 202), text, "the next row keeps its own");
    // A colour of the app's own stays, selected or not.
    click(&mut d, row_at(r, 2));
    assert_eq!(ink(&mut d, 302), crate::css_color::parse("#123456").unwrap());
    // A sheet's theme colour gives way too (a tree row's chevron), but not on a
    // background of its own (the chevron's button while it's hovered).
    let cell = global(&d, w, 102);
    d.set(cell, json!({"class": "disclosure"}));
    assert_eq!(ink(&mut d, 102), on_accent);
    d.set(cell, json!({"class": "disclosure", "force_state": "hover"}));
    assert_eq!(ink(&mut d, 102), muted);
    // Without the focus the row is grey, and its text as it was.
    d.set_focus(None);
    assert_eq!(ink(&mut d, 202), text);
}

#[test]
fn a_tables_row_under_the_pointer_is_tinted_until_it_leaves() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    let tint = d.scene.style(list).var("row-hover");
    let header = d.scene.table_metrics(list).header;
    // Where the tint is painted: the rows' tops, from the first row's.
    let tinted = |d: &mut Desktop| -> Vec<f32> {
        let quads = d.draw_list().layers.iter().flat_map(|l| l.quads.clone()).collect::<Vec<_>>();
        quads.iter().filter(|q| q.color == tint).map(|q| q.rect.y - r.y - header).collect()
    };
    assert!(tinted(&mut d).is_empty());
    move_to(&mut d, row_at(r, 2));
    assert_eq!(tinted(&mut d), [40.0]);
    move_to(&mut d, row_at(r, 3));
    assert_eq!(tinted(&mut d), [60.0], "it follows the pointer");
    assert_eq!(prop(&d, list, "_selected"), Value::Null, "and selects nothing");
    // Scrolled a row under a still pointer: the row there now.
    d.input(Input::Scroll { dx: 0.0, dy: 20.0 });
    let scrolled = prop(&d, list, "_scroll").as_f64().unwrap() as f32;
    assert!(scrolled > 0.0);
    let under = ((70.0 + table::HEADER - header + scrolled) / 20.0).floor() as u64;
    assert_eq!(prop(&d, list, "_hover_row"), json!(under));
    // The header isn't a row, nor is anywhere off the table.
    move_to(&mut d, (r.x + 100.0, r.y + 5.0));
    assert!(tinted(&mut d).is_empty());
    move_to(&mut d, row_at(r, 1));
    assert_eq!(tinted(&mut d).len(), 1);
    move_to(&mut d, (r.x + 100.0, r.y - 5.0));
    assert!(tinted(&mut d).is_empty());
}

#[test]
fn a_table_whose_rows_cant_be_selected_and_a_plain_list_have_no_hover() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    d.set(list, json!({"selectable": null}));
    move_to(&mut d, row_at(r, 2));
    assert_eq!(prop(&d, list, "_hover_row"), Value::Null);
    d.set(list, json!({"selectable": "single", "columns": null}));
    move_to(&mut d, row_at(r, 3));
    assert_eq!(prop(&d, list, "_hover_row"), Value::Null);
}
