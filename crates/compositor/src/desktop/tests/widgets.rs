//! Widgets driven in the compositor: checkboxes, sliders, menus, text fields, secret fields, dialogs.

use super::*;

#[test]
fn checkboxes_toggles_sliders_and_selects_change_and_tell_the_app() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let (cb, tg, sl, se) = (global(&d, w, 3), global(&d, w, 4), global(&d, w, 5), global(&d, w, 6));

    let at = center(&mut d, cb);
    assert_eq!(events(&click(&mut d, at)), [(3, "change".into(), json!(true))]);
    assert_eq!(prop(&d, cb, "checked"), true);
    let at = center(&mut d, tg);
    assert_eq!(events(&click(&mut d, at)), [(4, "change".into(), json!(false))]);

    // A press three quarters along the slider's track.
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&sl];
    let x = r.x + 8.0 + (r.w - 16.0) * 0.75;
    let out = click(&mut d, (x, r.y + r.h / 2.0));
    assert_eq!(events(&out).last().unwrap().2, json!(8.0), "0..10 in steps of 1, rounded");
    assert_eq!(events(&key(&mut d, Key::Right)), [(5, "change".into(), json!(9.0))]);
    key(&mut d, Key::Right);
    assert!(events(&key(&mut d, Key::Right)).is_empty(), "already at the maximum");

    // The select opens a menu; choosing from it changes the value.
    let at = center(&mut d, se);
    click(&mut d, at);
    assert!(d.scene.node(MENU).is_some());
    let list = d.draw_list();
    let c = list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node > MENU && t.text == "C").unwrap();
    let out = click(&mut d, (c.rect.x + 4.0, c.rect.y + 4.0));
    assert_eq!(events(&out), [(6, "change".into(), json!("C"))]);
    assert!(d.scene.node(MENU).is_none(), "closed");
    // And from the keyboard: focus is on the select now.
    assert_eq!(events(&key(&mut d, Key::Up)), [(6, "change".into(), json!("B"))]);
}

#[test]
fn a_dragged_slider_follows_the_pointer_not_the_apps_late_answers() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let sl = global(&d, w, 5);
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&sl];
    let along = |t: f32| (r.x + 8.0 + (r.w - 16.0) * t, r.y + r.h / 2.0);
    let set_value = |d: &mut Desktop, v: f64| {
        let ops = json!([{"op": "set", "id": 5, "props": {"value": v}}]);
        d.call(request(50, "commit", json!({"window": w, "ops": ops}), false));
    };

    // Press at 2 and drag to 8: the app is still answering the press (2).
    press_at(&mut d, along(0.2));
    let out = move_to(&mut d, along(0.8));
    assert_eq!(events(&out).last().unwrap().2, json!(8.0));
    set_value(&mut d, 2.0);
    assert_eq!(prop(&d, sl, "value"), json!(8.0), "the knob stays under the pointer");

    // Let go: the app's values apply again.
    d.input(Input::Button { pressed: false });
    set_value(&mut d, 5.0);
    assert_eq!(prop(&d, sl, "value"), json!(5.0), "after the drag the app sets it");
}

#[test]
fn menus_offer_actions_and_report_the_one_chosen() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12}},
            {"op": "create", "id": 3, "type": "menu", "props": {"label": "File", "options": ["New", "Open", "Close"]}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0}
        ]),
    );
    let m = global(&d, w, 3);
    let at = center(&mut d, m);
    assert!(events(&click(&mut d, at)).is_empty(), "opening says nothing yet");
    let list = d.draw_list();
    let item = list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node > MENU && t.text == "Open").unwrap();
    let out = click(&mut d, (item.rect.x + 4.0, item.rect.y + 4.0));
    assert_eq!(events(&out), [(3, "choose".into(), json!("Open"))]);
    assert!(d.scene.node(MENU).is_none(), "closed");
    assert_eq!(prop(&d, m, "label"), "File", "a menu keeps its label");
    assert!(prop(&d, m, "value").is_null(), "and has no value");
    // From the keyboard: Enter opens it, Down moves, Enter chooses.
    key(&mut d, Key::Enter);
    assert!(d.scene.node(MENU).is_some());
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    assert_eq!(events(&key(&mut d, Key::Enter)), [(3, "choose".into(), json!("Close"))]);
}

#[test]
fn menus_are_as_wide_as_their_longest_option() {
    let mut d = desk();
    let long = "Remove from this playlist, which has a long name";
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12}},
            {"op": "create", "id": 3, "type": "menu", "props": {"label": "⋯", "w": 40, "options": ["Play", long]}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0}
        ]),
    );
    let m = global(&d, w, 3);
    let at = center(&mut d, m);
    click(&mut d, at);
    let menu = d.menu.as_ref().expect("open").rect;
    let list = d.draw_list();
    let text = list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node > MENU && t.text == long).unwrap();
    let font = crate::draw::text_font(
        &d.scene.style(ROOT),
        &Props::from_iter([("size".to_owned(), json!(MENU_TEXT))]),
    );
    let needed = d.layout.text_width(long, &font);
    assert!(menu.w > 140.0 && text.rect.w >= needed, "{} wide for {needed}", text.rect.w);
    assert!(menu.x >= 0.0 && menu.x + menu.w <= d.seat.bounds().0, "on screen");
}

/// A long text area placed by its props (outside a layout container): a click
/// puts the caret where it lands without scrolling, and Up and Down move by
/// rows wrapped as they're drawn.
#[test]
fn long_text_areas_keep_the_click_and_move_by_drawn_rows() {
    let mut d = desk();
    let para = "the quick brown fox jumps over the lazy dog, again and again and again";
    let text = vec![para; 60].join("\n");
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"x": 10, "y": 10, "w": 300, "h": 200, "value": text}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    let area = global(&d, w, 2);
    let at = center(&mut d, area);
    click(&mut d, at);
    let caret = |d: &Desktop| {
        let c = prop(d, area, "_caret");
        (c[0].as_f64().unwrap() as f32, c[1].as_f64().unwrap() as f32, c[2].as_f64().unwrap() as f32)
    };
    let (_, y, row) = caret(&d);
    assert_eq!(prop(&d, area, "_scroll").as_f64().unwrap_or(0.0), 0.0, "the click didn't scroll to the end");
    assert!((y - (200.0 / 2.0 - 6.0)).abs() <= row, "the caret is on the row clicked: {y}");
    // From the start, Down goes one drawn row down; Up comes back.
    d.input(Input::Key { key: Key::Home, mods: Mods { ctrl: true, ..Mods::default() } });
    assert_eq!(caret(&d).1, 0.0);
    key(&mut d, Key::Down);
    let (x, y, _) = caret(&d);
    assert!((y - row).abs() < 1.0, "one row down: {y} (rows are {row})");
    assert!(x < 60.0, "near the row's start: {x}");
    key(&mut d, Key::Up);
    assert_eq!(caret(&d).1, 0.0);
    // Page Down goes most of a view down.
    key(&mut d, Key::PageDown);
    let (_, y, _) = caret(&d);
    assert!(y >= 200.0 - 8.0 - 2.0 * row && y <= 200.0, "about a view down: {y} (rows are {row})");
    // Option-Down: the paragraph's end; Option-Up: its start, then the one before's.
    let alt = Mods { alt: true, ..Mods::default() };
    let at = |d: &Desktop| d.edits[&area].caret();
    let chars: Vec<char> = d.edits[&area].text().chars().collect();
    d.input(Input::Key { key: Key::Down, mods: alt });
    assert_eq!(chars[at(&d)], '\n', "at a paragraph's end");
    d.input(Input::Key { key: Key::Up, mods: alt });
    let start = at(&d);
    assert!(start > 0 && chars[start - 1] == '\n', "at its start");
    d.input(Input::Key { key: Key::Up, mods: alt });
    assert_eq!(at(&d), start - para.chars().count() - 1, "the paragraph before");
}

#[test]
fn text_fields_edit_locally_and_report_changes_and_submit() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let field = global(&d, w, 7);
    let at = center(&mut d, field);
    click(&mut d, at);
    assert_eq!(prop(&d, field, "_focus"), true);
    let out = typed(&mut d, "hello");
    assert_eq!(events(&out).last().unwrap(), &(7, "change".into(), json!("hello")));
    key(&mut d, Key::Backspace);
    assert_eq!(prop(&d, field, "_value"), "hell");
    assert!(prop(&d, field, "_caret").as_array().unwrap()[0].as_f64().unwrap() > 0.0);
    // Select all, copy, then paste twice at the end.
    let primary = Mods { logo: true, ..Mods::default() };
    d.input(Input::Key { key: Key::Char('a'), mods: primary });
    assert_eq!(prop(&d, field, "_sel").as_array().unwrap().len(), 1, "one highlighted run");
    d.input(Input::Key { key: Key::Char('c'), mods: primary });
    assert_eq!(d.clipboard.text, "hell");
    key(&mut d, Key::Right);
    d.input(Input::Key { key: Key::Char('v'), mods: primary });
    assert_eq!(prop(&d, field, "_value"), "hellhell");
    assert_eq!(events(&key(&mut d, Key::Enter)), [(7, "submit".into(), json!("hellhell"))]);
    // Clicking elsewhere takes focus away.
    click(&mut d, (1200.0, 700.0));
    assert_eq!(prop(&d, field, "_focus"), false);
}

#[test]
fn a_dialogs_first_field_shows_its_text_from_the_start() {
    // A hidden dialog's field already holds text. Shown, the dialog focuses the
    // field before it has been laid out; once it has, its text isn't scrolled
    // out of sight (it was: scrolled by its whole width, to keep the caret at
    // the end in view of a field with no width yet).
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "dialog", "props": {"w": 300, "hidden": true}},
        {"op": "create", "id": 3, "type": "hstack", "props": {}},
        {"op": "create", "id": 7, "type": "text_field", "props": {"value": "Rosa <rosa@example.com>", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 7, "index": 0}
    ]);
    let w = open(&mut d, 7, ops);
    let show = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"hidden": false}}]});
    d.call(request(9, "commit", show, false));
    let field = global(&d, w, 7);
    assert_eq!(prop(&d, field, "_focus"), true, "the dialog focused its field");
    d.draw_list();
    assert_eq!(prop(&d, field, "_scroll_x"), json!(0.0));

    // Longer text than fits scrolls to show the caret at its end, and back to
    // the start when it fits again.
    let long = "x".repeat(200);
    let set = |d: &mut Desktop, v: &str| {
        d.call(request(
            10,
            "commit",
            json!({"window": w, "ops": [{"op": "set", "id": 7, "props": {"value": v}}]}),
            false,
        ));
        d.draw_list();
    };
    set(&mut d, &long);
    d.input(Input::Key { key: Key::End, mods: Mods::default() });
    assert!(prop(&d, field, "_scroll_x").as_f64().unwrap() > 100.0);
    set(&mut d, "short");
    d.input(Input::Key { key: Key::End, mods: Mods::default() });
    assert_eq!(prop(&d, field, "_scroll_x"), json!(0.0));
}

#[test]
fn an_app_can_replace_what_was_typed() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let field = global(&d, w, 7);
    let at = center(&mut d, field);
    click(&mut d, at);
    typed(&mut d, "draft");
    let clear = json!({"window": w, "ops": [{"op": "set", "id": 7, "props": {"value": ""}}]});
    d.call(request(9, "commit", clear, false));
    assert_eq!(prop(&d, field, "_value"), "");
    assert_eq!(prop(&d, field, "_caret")[0], 0.0, "the caret moved back to the start");
    let out = typed(&mut d, "x");
    assert_eq!(events(&out), [(7, "change".into(), json!("x"))], "editing starts from the app's value");
}

#[test]
fn late_echoes_of_typed_text_dont_undo_typing() {
    // An app that sets the field's value from each change event, as the
    // gallery does. Its answers arrive after the typing.
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let field = global(&d, w, 7);
    let at = center(&mut d, field);
    click(&mut d, at);
    typed(&mut d, "Grace");
    let set = |d: &mut Desktop, v: &str| {
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 7, "props": {"value": v}}]});
        d.call(request(9, "commit", ops, false));
    };
    set(&mut d, "G");
    assert_eq!(prop(&d, field, "_value"), "Grace", "an old echo leaves the typing alone");
    typed(&mut d, "!");
    for v in ["Gr", "Gra", "Grac", "Grace"] {
        set(&mut d, v);
    }
    assert_eq!(prop(&d, field, "_value"), "Grace!");
    assert_eq!(
        events(&typed(&mut d, "?")),
        [(7, "change".into(), json!("Grace!?"))],
        "the caret stayed at the end"
    );
    // A value the field never reported is the app's own, and replaces the text.
    set(&mut d, "Ada");
    assert_eq!(prop(&d, field, "_value"), "Ada");
    // So is clearing it, even after an echo.
    typed(&mut d, "x");
    set(&mut d, "Adax");
    set(&mut d, "");
    assert_eq!(prop(&d, field, "_value"), "");
}

#[test]
fn tab_moves_focus_and_the_keyboard_works_widgets() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let order: Vec<NodeId> = [3, 4, 5, 6, 7, 8].iter().map(|&n| global(&d, w, n)).collect();
    let mut seen = Vec::new();
    for _ in 0..7 {
        key(&mut d, Key::Tab);
        seen.push(d.focus.unwrap());
    }
    assert_eq!(&seen[..6], &order[..], "in order");
    assert_eq!(seen[6], order[0], "and around again");
    assert_eq!(events(&key(&mut d, Key::Char(' '))), [(3, "change".into(), json!(true))]);
    d.input(Input::Key { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } });
    assert_eq!(d.focus, Some(order[5]), "Shift+Tab goes back");
    assert_eq!(events(&key(&mut d, Key::Enter)), [(8, "click".into(), Value::Null)]);
    assert_eq!(prop(&d, order[5], "_focus"), true);
}

#[test]
fn the_caret_follows_styled_text_as_it_is_typed() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"syntax": "markdown", "w": 380, "h": 200}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let w = open(&mut d, 7, ops);
    let area = global(&d, w, 2);
    let at = center(&mut d, area);
    click(&mut d, at);
    let text = "## Big\na `pier`.";
    for c in text.chars() {
        if c == '\n' {
            key(&mut d, Key::Enter);
        } else {
            key(&mut d, Key::Char(c));
        }
    }
    d.relayout();
    let caret = prop(&d, area, "_caret");
    assert!(caret.is_array(), "the caret shows: {caret:?}, value {:?}", prop(&d, area, "_value"));
    // Where a fresh, styled layout of the same text puts the end.
    let mut fresh = Layout::new(crate::fonts::ui_only());
    let mut scene = Scene::new();
    for o in [
        json!({"op": "create", "id": 5, "type": "text_area", "props": {"syntax": "markdown", "value": text}}),
        json!({"op": "insert", "parent": 0, "child": 5, "index": 0}),
    ] {
        scene.apply(serde_json::from_value(o).unwrap());
    }
    fresh.run(&mut scene);
    let width = d.scene.layout_rect(area).or_else(|| d.scene.local_rect(area)).unwrap().w
        - 2.0 * crate::draw::FIELD_PAD;
    let want = fresh.caret_at(5, text, &d.font_of(area), Some(width), text.chars().count());
    assert_eq!(caret[0].as_f64().unwrap() as f32, want.0, "{caret:?} vs {want:?}");
}

#[test]
fn secret_fields_show_bullets_and_keep_off_the_clipboard() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10}},
            {"op": "create", "id": 3, "type": "text_field", "props": {"secret": true}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0}
        ]),
    );
    let field = global(&d, w, 3);
    let at = center(&mut d, field);
    click(&mut d, at);
    let out = typed(&mut d, "hunter2");
    assert!(
        out.iter().any(|o| matches!(o, Out::Part { data, .. } if data["value"] == "hunter2")),
        "the app hears the text"
    );
    let list = d.draw_list();
    let shown: Vec<_> = list
        .layers
        .iter()
        .flat_map(|l| &l.texts)
        .filter(|t| t.node == field)
        .map(|t| t.text.clone())
        .collect();
    let eye = crate::fonts::icon("eye").unwrap().to_string();
    assert_eq!(shown, [eye.as_str(), "•••••••"], "and the button that shows it");
    d.clipboard.text = "before".into();
    let cmd = Mods { logo: true, ..Mods::default() };
    d.input(Input::Key { key: Key::Char('a'), mods: cmd });
    d.input(Input::Key { key: Key::Char('c'), mods: cmd });
    d.input(Input::Key { key: Key::Char('x'), mods: cmd });
    assert_eq!(d.clipboard.text, "before");
    assert_eq!(prop(&d, field, "_value"), "hunter2", "cut did nothing");
}

#[test]
fn a_dialog_takes_the_focus_when_it_opens() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "Join"}},
            {"op": "create", "id": 4, "type": "dialog", "props": {"hidden": true}},
            {"op": "create", "id": 5, "type": "text_field", "props": {"secret": true}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 4, "child": 5, "index": 0}
        ]),
    );
    assert_eq!(d.focus, None);
    let show = json!({"window": w, "ops": [{"op": "set", "id": 4, "props": {"hidden": false}}]});
    d.call(request(9, "commit", show, false));
    assert_eq!(d.focus, Some(global(&d, w, 5)), "typing goes to the password field");
    let out = typed(&mut d, "pw");
    assert!(out.iter().any(|o| matches!(o, Out::Part { data, .. } if data["value"] == "pw")));
}

/// A window with two labels (app ids 2 and 3), the first `selectable`; returns
/// them.
fn labels(d: &mut Desktop, first: Value) -> (NodeId, NodeId) {
    let w = open(
        d,
        1,
        json!([
            {"op": "create", "id": 4, "type": "vstack", "props": {"padding": 10, "gap": 8}},
            {"op": "create", "id": 2, "type": "label", "props": first},
            {"op": "create", "id": 3, "type": "label", "props": {"text": "Not this one"}},
            {"op": "insert", "parent": 1, "child": 4, "index": 0},
            {"op": "insert", "parent": 4, "child": 2, "index": 0},
            {"op": "insert", "parent": 4, "child": 3, "index": 1},
        ]),
    );
    d.relayout();
    (global(d, w, 2), global(d, w, 3))
}

fn copy(d: &mut Desktop) -> String {
    d.input(Input::Key { key: Key::Char('c'), mods: Mods { logo: true, ..Mods::default() } });
    d.clipboard.text.clone()
}

#[test]
fn a_selectable_labels_text_is_dragged_over_and_copied() {
    let mut d = desk();
    let (label, other) = labels(&mut d, json!({"text": "Order 1234 shipped", "selectable": true}));
    let (r, _) = d.scene.screen_rects()[&label];
    let line = r.y + 8.0;
    drag(&mut d, (r.x + 1.0, line), (r.x + r.w + 40.0, line));
    assert_eq!(d.focus, Some(label));
    assert_eq!(copy(&mut d), "Order 1234 shipped");
    let sel = prop(&d, label, "_sel");
    assert_eq!(sel.as_array().map(Vec::len), Some(1), "{sel}");
    // A double click takes a word.
    let at = center(&mut d, label);
    let (r, _) = d.scene.screen_rects()[&label];
    let number = (r.x + 50.0, at.1);
    click(&mut d, number);
    click(&mut d, number);
    assert_eq!(copy(&mut d), "1234");
    // Command-A takes all of it.
    d.input(Input::Key { key: Key::Char('a'), mods: Mods { logo: true, ..Mods::default() } });
    assert_eq!(copy(&mut d), "Order 1234 shipped");
    // A label that doesn't say it's selectable isn't: a press there leaves the keyboard.
    let at = center(&mut d, other);
    drag(&mut d, (at.0 - 30.0, at.1), (at.0 + 30.0, at.1));
    assert_eq!(d.focus, None);
    assert_eq!(prop(&d, label, "_sel"), Value::Null, "the first label's selection went with the keyboard");
}

#[test]
fn a_selectable_labels_rich_text_and_wrapped_lines_copy_as_they_read() {
    let mut d = desk();
    let runs = json!([{"text": "Bold ", "weight": "bold"}, {"text": "and plain, wrapping over a few lines of a narrow label"}]);
    let (label, _) = labels(&mut d, json!({"runs": runs, "selectable": true, "w": 120}));
    let at = center(&mut d, label);
    click(&mut d, at);
    d.input(Input::Key { key: Key::Char('a'), mods: Mods { logo: true, ..Mods::default() } });
    assert_eq!(copy(&mut d), "Bold and plain, wrapping over a few lines of a narrow label");
    let rows = prop(&d, label, "_sel").as_array().map_or(0, Vec::len);
    assert!(rows >= 3, "a box on each row: {rows}");
}

/// A window with one text widget of `kind` (`text_field` or `text_area`);
/// returns it.
fn text_widget(d: &mut Desktop, kind: &str, props: Value) -> NodeId {
    let w = open(
        d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10}},
            {"op": "create", "id": 3, "type": kind, "props": props},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
        ]),
    );
    d.relayout();
    global(d, w, 3)
}

/// Where character `index` of text widget `node` is on screen, `part` of the
/// way across it.
fn on_char(d: &mut Desktop, node: NodeId, index: usize, part: f32) -> (f32, f32) {
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&node];
    let text = d.shown_text(node, &d.text_value(node));
    let font = d.font_of(node);
    let (left, right) = d.text_pad(node);
    let area = d.kind(node) == Some(NodeKind::TextArea);
    let width = area.then_some(r.w - left - right);
    let (x0, y, h) = d.layout.caret_at(node, &text, &font, width, index);
    let (x1, y1, _) = d.layout.caret_at(node, &text, &font, width, index + 1);
    let x1 = if y1 == y { x1 } else { x0 };
    let y = if area { r.y + 6.0 + y + h / 2.0 } else { r.y + r.h / 2.0 };
    (r.x + left + x0 + (x1 - x0) * part, y)
}

/// What's selected in text widget `node`.
fn selected(d: &Desktop, node: NodeId) -> String {
    d.edits[&node].selected_text()
}

#[test]
fn a_double_click_in_a_text_field_selects_the_word_and_a_triple_click_all_of_it() {
    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "send it to Dorothea, now"}));
    // On either side of a character, the word's first and last too.
    for (index, part, word) in
        [(5, 0.2, "it"), (6, 0.8, "it"), (13, 0.5, "Dorothea"), (18, 0.9, "Dorothea"), (19, 0.2, ",")]
    {
        let at = on_char(&mut d, field, index, part);
        click(&mut d, at);
        assert_eq!(selected(&d, field), "", "one click only puts the caret there");
        click(&mut d, at);
        assert_eq!(selected(&d, field), word, "character {index}, {part} across");
        click(&mut d, at);
        assert_eq!(selected(&d, field), "send it to Dorothea, now");
        // A fourth starts again.
        click(&mut d, at);
        assert_eq!(selected(&d, field), "");
        d.text_click = None;
    }
    // Past the end is the last word, which typing replaces.
    let (r, _) = d.scene.screen_rects()[&field];
    let past = (r.x + r.w - 12.0, r.y + r.h / 2.0);
    click(&mut d, past);
    click(&mut d, past);
    assert_eq!(selected(&d, field), "now");
    typed(&mut d, "later");
    assert_eq!(prop(&d, field, "_value"), "send it to Dorothea, later");
}

#[test]
fn clicks_apart_in_place_or_time_are_not_a_double_click() {
    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "send it to Dorothea"}));
    let (one, other) = (on_char(&mut d, field, 1, 0.5), on_char(&mut d, field, 13, 0.5));
    click(&mut d, one);
    click(&mut d, other);
    assert_eq!(selected(&d, field), "");
    let slow = d.text_click.as_mut().expect("pressed");
    slow.when -= super::DOUBLE_CLICK;
    click(&mut d, other);
    assert_eq!(selected(&d, field), "");
}

#[test]
fn a_drag_after_a_double_click_selects_by_words() {
    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "send it to Dorothea now"}));
    let (word, right, left) =
        (on_char(&mut d, field, 5, 0.5), on_char(&mut d, field, 14, 0.5), on_char(&mut d, field, 2, 0.5));
    click(&mut d, word);
    press_at(&mut d, word);
    move_to(&mut d, right);
    assert_eq!(selected(&d, field), "it to Dorothea");
    move_to(&mut d, left);
    assert_eq!(selected(&d, field), "send it", "the word it started on stays");
    d.input(Input::Button { pressed: false });
}

#[test]
fn a_triple_click_in_a_text_area_selects_the_paragraph() {
    let mut d = desk();
    let text = "first line\nsecond one\n\nlast";
    let area = text_widget(&mut d, "text_area", json!({"value": text, "h": 150}));
    let at = on_char(&mut d, area, 12, 0.5);
    click(&mut d, at);
    click(&mut d, at);
    assert_eq!(selected(&d, area), "second");
    click(&mut d, at);
    assert_eq!(selected(&d, area), "second one");
    // Past the end of a line is its last word, not the new line after it.
    let end = on_char(&mut d, area, 10, 0.0);
    let past = (end.0 + 60.0, end.1);
    click(&mut d, past);
    click(&mut d, past);
    assert_eq!(selected(&d, area), "line");
    // An empty line has no word.
    let empty = on_char(&mut d, area, 22, 0.0);
    click(&mut d, empty);
    click(&mut d, empty);
    assert_eq!(selected(&d, area), "");
}

#[test]
fn a_double_click_in_a_secret_field_selects_all_of_it() {
    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "two words", "secret": true}));
    let at = on_char(&mut d, field, 1, 0.5);
    click(&mut d, at);
    click(&mut d, at);
    assert_eq!(selected(&d, field), "two words", "it doesn't show where the words are");
}

/// The middle of the button that shows what's in password field `node`.
fn show_button(d: &mut Desktop, node: NodeId) -> (f32, f32) {
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&node];
    let b = crate::draw::show_button(r, &d.scene.node(node).unwrap().props).expect("a password's");
    (b.x + b.w / 2.0, b.y + b.h / 2.0)
}

/// The texts on screen, icons too.
fn drawn(d: &mut Desktop) -> Vec<String> {
    d.draw_list().layers.iter().flat_map(|l| &l.texts).map(|t| t.text.clone()).collect()
}

#[test]
fn a_secret_fields_button_shows_what_was_typed_and_hides_it() {
    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "two words", "secret": true}));
    let icon = |name| crate::fonts::icon(name).unwrap().to_string();
    let (eye, eye_off) = (icon("eye"), icon("eye-off"));
    let bullets = "•".repeat(9);
    let has = |d: &mut Desktop, s: &str| drawn(d).iter().any(|t| t == s);
    assert!(has(&mut d, &bullets) && has(&mut d, &eye) && !has(&mut d, "two words"));

    let button = show_button(&mut d, field);
    move_to(&mut d, button);
    assert_eq!(d.cursor_shape(), crate::cursor::Shape::Arrow, "a button, not text");
    click(&mut d, button);
    assert!(has(&mut d, "two words") && has(&mut d, &eye_off) && !has(&mut d, &bullets));
    assert_eq!(d.focus, Some(field), "typing goes on in it");
    // Its caret and clicks go by the text it shows, and so does a double click.
    let at = on_char(&mut d, field, 5, 0.5);
    click(&mut d, at);
    click(&mut d, at);
    assert_eq!(selected(&d, field), "words");
    // It's still kept off the clipboard.
    d.text_edit(field, EditCmd::Copy);
    assert!(d.clipboard.text.is_empty());
    // What's typed next shows too, until it's hidden.
    key(&mut d, Key::Char('s'));
    assert!(has(&mut d, "two s"));
    click(&mut d, button);
    assert!(has(&mut d, &"•".repeat(5)) && !has(&mut d, "two s"));
}

#[test]
fn a_secret_the_app_puts_in_a_field_isnt_shown() {
    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "", "secret": true}));
    let button = show_button(&mut d, field);
    click(&mut d, button);
    key(&mut d, Key::Char('a'));
    assert!(drawn(&mut d).iter().any(|t| t == "a"));
    let (node, window) = (field, d.apps.window_of(d.top_window().unwrap()).unwrap());
    let set = |d: &mut Desktop, v: &str| {
        commit(d, 9, window, json!([{"op": "set", "id": 3, "props": {"value": v}}]))
    };
    // The app says back what was typed: still shown.
    set(&mut d, "a");
    assert_eq!(d.prop(node, "_shown"), Some(&json!(true)));
    // Another login's password: hidden.
    set(&mut d, "hunter2");
    assert!(!drawn(&mut d).iter().any(|t| t == "hunter2"));
}

#[test]
fn an_ordinary_fields_right_edge_is_text() {
    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "words"}));
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&field];
    assert!(!d.on_show_button(field, r, r.x + r.w - 10.0, r.y + r.h / 2.0));
}

#[test]
fn a_double_click_on_a_number_that_drags_selects_it() {
    let mut d = desk();
    let props = json!({"value": "12px", "scrub": {"min": 8, "max": 72}});
    let field = text_widget(&mut d, "text_field", props);
    let at = on_char(&mut d, field, 1, 0.5);
    click(&mut d, at);
    click(&mut d, at);
    assert_eq!(selected(&d, field), "12px");
}

#[test]
fn over_a_text_field_or_selectable_label_the_pointer_is_an_i_beam() {
    let mut d = desk();
    let (label, other) = labels(&mut d, json!({"text": "Select me", "selectable": true}));
    let at = center(&mut d, label);
    move_to(&mut d, at);
    assert_eq!(d.cursor_shape(), crate::cursor::Shape::Text);
    let at = center(&mut d, other);
    move_to(&mut d, at);
    assert_eq!(d.cursor_shape(), crate::cursor::Shape::Arrow);
}

/// A text area's `marks` (character ranges) become rects on the rows they
/// cover, follow the text as it's replaced and the area as it's resized, and
/// go when the marks are cleared.
#[test]
fn text_area_marks_become_rects_on_their_rows() {
    let mut d = desk();
    let text = "label {\n  colour: #fff;\n  color: reddish;\n}";
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"x": 10, "y": 10, "w": 300, "h": 200, "value": text, "marks": [[10, 23], [32, 39]]}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    let area = global(&d, w, 2);
    d.relayout();
    let rects = |d: &Desktop| -> Vec<[f32; 4]> {
        match prop(d, area, "_marks") {
            Value::Array(a) => {
                a.iter().map(|r| std::array::from_fn(|i| r[i].as_f64().unwrap() as f32)).collect()
            }
            _ => Vec::new(),
        }
    };
    let marks = rects(&d);
    assert_eq!(marks.len(), 2, "one rect for each one-row mark: {marks:?}");
    let [first, second] = [marks[0], marks[1]];
    assert!(first[1] > 0.0 && second[1] > first[1], "on the second and third rows: {marks:?}");
    assert!(first[0] > 0.0 && first[2] > 0.0, "indented, and as wide as the text: {first:?}");
    // Narrowed, the same marks are placed again for the new width.
    commit(&mut d, 8, w, json!([{"op": "set", "id": 2, "props": {"w": 40}}]));
    d.relayout();
    assert!(rects(&d).len() > 2, "wrapped, a mark covers more rows: {:?}", rects(&d));
    // Cleared, they go.
    commit(&mut d, 9, w, json!([{"op": "set", "id": 2, "props": {"marks": []}}]));
    d.relayout();
    assert_eq!(prop(&d, area, "_marks"), Value::Null);
    // What's highlighted is placed the same, beside them.
    commit(&mut d, 10, w, json!([{"op": "set", "id": 2, "props": {"highlight": [[0, 2]]}}]));
    d.relayout();
    assert_eq!(prop(&d, area, "_highlight").as_array().map(Vec::len), Some(1));
    assert_eq!(prop(&d, area, "_marks"), Value::Null);
}

/// A number field, a step every 4 pixels: dragged, it changes and its app hears
/// each number; clicked, it's typed in.
#[test]
fn a_number_is_dragged_stepped_with_the_arrows_or_typed() {
    let mut d = desk();
    let range = json!({"step": 1, "min": 0, "max": 20});
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_field", "props": {"w": 120, "value": "6px", "scrub": range}},
            {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 12, "align": "start"}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]),
    );
    let field = global(&d, w, 2);
    let (x, y) = center(&mut d, field);
    let scrubs = |out: &[Out]| -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "scrub").map(|(.., v)| v).collect()
    };
    d.input(Input::MotionTo { x, y });
    assert_eq!(d.cursor_shape(), Shape::ResizeEw);
    d.input(Input::Button { pressed: true });
    assert!(scrubs(&d.input(Input::MotionTo { x: x + 2.0, y }).1).is_empty(), "not yet a drag");
    assert_eq!(scrubs(&d.input(Input::MotionTo { x: x + 12.0, y }).1), [json!("9px")]);
    assert_eq!(d.holding(), Some("number"));
    // The app's answers are late: they leave the number under the pointer be.
    d.input(Input::MotionTo { x: x + 20.0, y });
    commit(&mut d, 20, w, json!([{"op": "set", "id": 2, "props": {"value": "9px"}}]));
    assert_eq!(prop(&d, field, "_value"), "11px");
    assert_eq!(scrubs(&d.input(Input::MotionTo { x: x - 200.0, y }).1), [json!("0px")], "its least");
    // Escape puts it back, and the drag is over.
    assert_eq!(scrubs(&key(&mut d, Key::Escape)), [json!("6px")]);
    assert!(scrubs(&d.input(Input::MotionTo { x: x + 12.0, y }).1).is_empty());
    d.input(Input::Button { pressed: false });
    assert_eq!(d.focus, None, "a drag doesn't start typing");

    // A click does, and then the arrows step it.
    click(&mut d, (x, y));
    assert_eq!(d.focus, Some(field));
    assert_eq!(d.cursor_shape(), Shape::Text);
    assert_eq!(scrubs(&key(&mut d, Key::Up)), [json!("7px")]);
    let shift = Mods { shift: true, ..Mods::default() };
    assert_eq!(scrubs(&d.input(Input::Key { key: Key::Up, mods: shift }).1), [json!("17px")]);
    assert!(scrubs(&typed(&mut d, "x")).is_empty(), "typing is only a change");
}

/// Without a number in it, it's a text field like any other.
#[test]
fn a_number_field_with_no_number_selects_text() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_field", "props": {"w": 160, "value": "var(--radius)", "scrub": {}}},
            {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 12, "align": "start"}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]),
    );
    let field = global(&d, w, 2);
    let (x, y) = center(&mut d, field);
    d.input(Input::MotionTo { x, y });
    assert_eq!(d.cursor_shape(), Shape::Text);
    d.input(Input::Button { pressed: true });
    assert_eq!(d.holding(), Some("select"));
    assert_eq!(d.focus, Some(field));
}

/// A node that listens for `secondary` hears a right-click and where it was,
/// unless a node on top of it has a menu to open.
#[test]
fn a_right_click_goes_to_the_node_listening_for_it() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"w": 100, "h": 20, "align": "start"}},
            {"op": "create", "id": 4, "type": "vstack", "props": {"w": 20, "h": 20, "context_menu": ["Copy"]}},
            {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 12, "align": "start"}},
            {"op": "listen", "id": 2, "events": ["secondary"]},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]),
    );
    let node = global(&d, w, 2);
    let (x, y) = center(&mut d, node);
    let at = json!({"x": 50.0, "y": 10.0, "w": 100.0, "h": 20.0});
    assert_eq!(events(&right_click(&mut d, (x, y))), [(2, "secondary".into(), at)]);
    assert!(d.menu.is_none());
    // An ordinary click isn't one, and the menu on it opens as ever.
    assert_eq!(events(&click(&mut d, (x, y))), []);
    assert_eq!(events(&right_click(&mut d, (x - 40.0, y))), []);
    assert!(d.menu.is_some());
}

/// A node that listens for `track` hears where it's pressed and dragged.
#[test]
fn a_tracked_node_follows_the_pointer_until_its_let_go() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"w": 100, "h": 20, "align": "start"}},
            {"op": "create", "id": 4, "type": "button", "props": {"w": 20, "h": 20}},
            {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 12, "align": "start"}},
            {"op": "listen", "id": 2, "events": ["track"]},
            {"op": "listen", "id": 4, "events": ["click"]},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]),
    );
    let node = global(&d, w, 2);
    let (x, y) = center(&mut d, node);
    let heard = |out: &[Out]| -> Vec<(String, f64)> {
        let tracks = events(out).into_iter().filter(|(n, e, _)| (*n, e.as_str()) == (2, "track"));
        tracks.map(|(.., v)| (v["phase"].as_str().unwrap().into(), v["x"].as_f64().unwrap())).collect()
    };
    d.input(Input::MotionTo { x, y });
    let out = d.input(Input::Button { pressed: true }).1;
    let all = events(&out).into_iter().find(|(_, e, _)| e == "track").unwrap().2;
    assert_eq!(all, json!({"phase": "start", "x": 50.0, "y": 10.0, "w": 100.0, "h": 20.0}));
    assert_eq!(d.focus, Some(node));
    assert_eq!(d.holding(), Some("track"));
    // Off its edge too, and once for each place.
    assert_eq!(heard(&d.input(Input::MotionTo { x: x + 80.0, y }).1), [("move".into(), 130.0)]);
    assert_eq!(heard(&d.input(Input::MotionTo { x: x + 80.0, y }).1), []);
    assert_eq!(heard(&d.input(Input::Button { pressed: false }).1), [("end".into(), 130.0)]);
    assert_eq!(heard(&d.input(Input::MotionTo { x, y }).1), []);
    // Escape takes it back, and it's over.
    d.input(Input::Button { pressed: true });
    assert_eq!(heard(&key(&mut d, Key::Escape)), [("cancel".into(), 50.0)]);
    assert_eq!(heard(&d.input(Input::MotionTo { x: x + 5.0, y }).1), []);
    assert_eq!(heard(&d.input(Input::Button { pressed: false }).1), []);
    // A button on it keeps its own press.
    let out = click(&mut d, (x - 40.0, y));
    assert_eq!(heard(&out), []);
    assert_eq!(events(&out), [(4, "click".into(), Value::Null)]);
    // What the modifiers held ask, as they change too.
    d.input(Input::MotionTo { x, y });
    d.input(Input::Button { pressed: true });
    let shift = d.input(Input::Modifiers(Mods { shift: true, ..Mods::default() })).1;
    let place = json!({"phase": "move", "x": 50.0, "y": 10.0, "w": 100.0, "h": 20.0});
    let mut with = place.clone();
    with["constrain"] = json!(true);
    with["add_to_selection"] = json!(true);
    assert_eq!(events(&shift), [(2, "track".into(), with)]);
    assert_eq!(events(&d.input(Input::Modifiers(Mods::default())).1), [(2, "track".into(), place)]);
    d.input(Input::Button { pressed: false });
    d.input(Input::Modifiers(Mods { alt: true, ..Mods::default() }));
    let out = click(&mut d, (x - 40.0, y));
    assert_eq!(events(&out), [(4, "click".into(), json!({"duplicate": true}))]);
    d.input(Input::Modifiers(Mods::default()));
    // Gone while it's held, it's let go.
    d.input(Input::MotionTo { x, y });
    d.input(Input::Button { pressed: true });
    commit(&mut d, 21, w, json!([{"op": "destroy", "id": 2}]));
    assert_eq!(d.holding(), None);
}

/// A click says whether Mod was held, so an app can do more with it (open in a
/// new window); a plain click's value is empty, as before.
#[test]
fn a_click_says_when_mod_was_held() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "button", "props": {"x": 10, "y": 10, "w": 100, "h": 30, "label": "Open"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "listen", "id": 2, "events": ["click"]}
        ]),
    );
    let button = global(&d, w, 2);
    let at = center(&mut d, button);
    let clicks = |out: &[Out]| {
        events(out).into_iter().filter(|(_, e, _)| e == "click").map(|(_, _, v)| v).collect::<Vec<_>>()
    };
    assert_eq!(clicks(&click(&mut d, at)), [Value::Null]);
    d.input(Input::Modifiers(Mods { logo: true, ..Mods::default() }));
    assert_eq!(clicks(&click(&mut d, at)), [json!({"mod": true})]);
    d.input(Input::Modifiers(Mods::default()));
}

/// A code editor's text area: with `lineNumbers`, a gutter numbers the
/// paragraphs that show and the text moves right of it; with `tabs`, Tab and
/// Shift-Tab indent and outdent instead of moving the focus (Sys-Tab still
/// does), and Enter keeps the indent.
#[test]
fn code_text_areas_number_lines_and_type_indents() {
    let mut d = desk();
    let text = (1..=40).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"x": 10, "y": 10, "w": 300, "h": 200, "value": text, "lineNumbers": true, "tabs": "  "}},
            {"op": "create", "id": 3, "type": "text_field", "props": {"x": 10, "y": 220, "w": 100}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1}
        ]),
    );
    let area = global(&d, w, 2);
    d.relayout();
    let gutter = prop(&d, area, "_gutter");
    let rows = gutter["rows"].as_array().unwrap().clone();
    assert_eq!(rows[0], json!([0.0, 1]), "numbered from 1, at the top");
    assert!(rows.len() > 5 && rows.len() < 40, "only the lines that show: {}", rows.len());
    assert!(gutter["w"].as_f64().unwrap() > 16.0);
    // A click left of the text, in the gutter, is at a line's start.
    let at = center(&mut d, area);
    click(&mut d, (at.0 - 150.0 + 12.0, at.1));
    let caret = d.edits[&area].caret();
    assert!(caret == 0 || d.edits[&area].text().chars().nth(caret - 1) == Some('\n'), "at a line's start");
    // Scrolled to the end, the last lines are numbered, the caret's among them.
    d.input(Input::Key { key: Key::End, mods: Mods { ctrl: true, ..Mods::default() } });
    d.relayout();
    let gutter = prop(&d, area, "_gutter");
    assert_eq!(gutter["at"], 40);
    assert_eq!(gutter["rows"].as_array().unwrap().last().unwrap()[1], 40);
    // Tab types an indent, and Enter keeps it; after a bracket, a level more.
    key(&mut d, Key::Tab);
    typed(&mut d, "f {");
    key(&mut d, Key::Enter);
    typed(&mut d, "x");
    assert!(d.edits[&area].text().ends_with("line 40  f {\n  x"), "{:?}", d.edits[&area].text());
    // Shift-Tab takes a level off the line.
    d.input(Input::Key { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } });
    assert!(d.edits[&area].text().ends_with("{\nx"));
    assert_eq!(d.focus, Some(area), "Tab didn't move the focus");
    // Sys-Tab (Ctrl where Command is Mod) moves it on.
    d.input(Input::Key { key: Key::Tab, mods: Mods { ctrl: true, ..Mods::default() } });
    assert_eq!(d.focus, Some(global(&d, w, 3)));
    // Without line numbers the gutter goes.
    commit(&mut d, 8, w, json!([{"op": "set", "id": 2, "props": {"lineNumbers": false}}]));
    d.relayout();
    assert_eq!(prop(&d, area, "_gutter"), Value::Null);
}

/// A Markdown text area's tasks are drawn as checkboxes: a click on one checks it,
/// and so does Mod-Shift-U on the caret's line. A code block's stay as typed.
#[test]
fn markdown_tasks_are_checkboxes() {
    let mut d = desk();
    let text = "- [ ] milk\n- [x] eggs\n```\n- [ ] code\n```\n";
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"grow": 1, "value": text, "syntax": "markdown"}},
            {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10}},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 0}
        ]),
    );
    let area = global(&d, w, 2);
    d.relayout();
    let tasks = prop(&d, area, "_tasks");
    let boxes = tasks.as_array().unwrap().clone();
    assert_eq!(
        boxes.iter().map(|b| (&b[3], &b[4])).collect::<Vec<_>>(),
        [(&json!(false), &json!(2)), (&json!(true), &json!(13))]
    );
    // A click on the first.
    let r = d.scene.screen_rects()[&area].0;
    let n = |i: usize| boxes[0][i].as_f64().unwrap() as f32;
    let left = d.text_pad(area).0;
    let at = (r.x + left + n(0) + n(2) / 2.0, r.y + 6.0 + n(1) + n(2) / 2.0);
    click(&mut d, at);
    assert!(d.edits[&area].text().starts_with("- [x] milk\n- [x] eggs"));
    assert_eq!(d.edits[&area].caret(), 6, "at its words");
    assert_eq!(prop(&d, area, "_tasks")[0][3], true);
    // The shortcut unchecks it again.
    d.input(Input::Key { key: Key::Char('u'), mods: Mods { logo: true, shift: true, ..Mods::default() } });
    assert!(d.edits[&area].text().starts_with("- [ ] milk\n- [x] eggs"));
    // Read-only, a click only selects.
    commit(&mut d, 8, w, json!([{"op": "set", "id": 2, "props": {"readOnly": true}}]));
    d.relayout();
    click(&mut d, at);
    assert!(d.edits[&area].text().starts_with("- [ ] milk"));
}

/// In a text area with `emoji`, a colon and a letter list the emoji with such names,
/// while the typing goes on; Return or Tab puts one in, and Escape puts the list away.
#[test]
fn emoji_are_typed_by_name() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"grow": 1, "emoji": true}},
            {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10}},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 0}
        ]),
    );
    let area = global(&d, w, 2);
    let middle = center(&mut d, area);
    click(&mut d, middle);
    let text = |d: &Desktop| d.edits[&area].text().to_owned();
    let listed = |d: &Desktop| d.menu.as_ref().map(|m| m.values.clone()).unwrap_or_default();
    typed(&mut d, "at 10:30 :");
    assert_eq!(listed(&d), [""; 0]);
    typed(&mut d, "t");
    assert_eq!(listed(&d).len(), 8);
    typed(&mut d, "ad");
    assert_eq!((text(&d).as_str(), listed(&d)[0].as_str()), ("at 10:30 :tad", "🎉"));
    key(&mut d, Key::Enter);
    assert_eq!((text(&d).as_str(), d.menu.is_none()), ("at 10:30 🎉", true));
    // The arrows choose another, and Backspace widens the list again.
    typed(&mut d, " :hearz");
    assert!(d.menu.is_none(), "none called that");
    key(&mut d, Key::Backspace);
    let second = listed(&d)[1].clone();
    key(&mut d, Key::Down);
    key(&mut d, Key::Tab);
    assert_eq!(text(&d), format!("at 10:30 🎉 {second}"));
    assert_eq!(d.focus, Some(area), "Tab didn't move the focus");
    // Put away, it stays away for this name, and Return is a new line.
    typed(&mut d, " :s");
    key(&mut d, Key::Escape);
    typed(&mut d, "m");
    assert!(d.menu.is_none());
    key(&mut d, Key::Enter);
    assert!(text(&d).ends_with(" :sm\n"));
    // A whole name needs no list.
    typed(&mut d, ":+1:");
    assert!(text(&d).ends_with("\n👍") && d.menu.is_none());
    // A press elsewhere puts it away.
    typed(&mut d, " :s");
    assert!(d.menu.is_some());
    click(&mut d, middle);
    assert!(d.menu.is_none());
    // Without the prop there's none.
    commit(&mut d, 8, w, json!([{"op": "set", "id": 2, "props": {"emoji": false}}]));
    typed(&mut d, " :s");
    assert!(d.menu.is_none());
}

/// Code's own editing keys, in a text area with `tabs`: Mod-; comments lines
/// out and back, Alt-Up and Alt-Down move them, Mod-Shift-D copies them, and
/// the bracket by the caret is outlined with its pair, which Mod-Shift-\ goes
/// to. In other text the keys are typing: Alt-Up goes by paragraphs.
#[test]
fn code_text_areas_comment_move_and_pair_brackets() {
    let mut d = desk();
    let text = "fn a() {\n    b(\")\");\n}\nlast";
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"x": 10, "y": 10, "w": 300, "h": 200, "value": text, "tabs": "    ", "syntax": "rust"}},
            {"op": "create", "id": 3, "type": "text_area", "props": {"x": 10, "y": 220, "w": 300, "h": 100, "value": "one\n\ntwo"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1}
        ]),
    );
    let area = global(&d, w, 2);
    d.relayout();
    let with = |key: Key, mods: Mods| Input::Key { key, mods };
    let cmd = Mods { logo: true, ..Mods::default() };
    let cmd_shift = Mods { logo: true, shift: true, ..Mods::default() };
    let alt = Mods { alt: true, ..Mods::default() };
    // The caret before the first `{` (a click puts it somewhere; Home goes to
    // the text's start, then right seven).
    let at = center(&mut d, area);
    click(&mut d, at);
    d.input(with(Key::Home, cmd));
    for _ in 0..7 {
        key(&mut d, Key::Right);
    }
    assert_eq!(d.edits[&area].caret(), 7);
    let brackets = prop(&d, area, "_brackets");
    assert_eq!(brackets.as_array().map(Vec::len), Some(2), "both brackets outlined: {brackets}");
    // To its pair, past the `)` in the string.
    d.input(with(Key::Char('\\'), cmd_shift));
    assert_eq!(d.edits[&area].caret(), 21, "before the closing brace");
    // Comment the line out and back.
    d.input(with(Key::Up, Mods::default()));
    d.input(with(Key::Char(';'), cmd));
    assert_eq!(d.edits[&area].text(), "fn a() {\n    // b(\")\");\n}\nlast");
    d.input(with(Key::Char(';'), cmd));
    assert_eq!(d.edits[&area].text(), text);
    // Move it down, past the `}`, and back up; copy it.
    d.input(with(Key::Down, alt));
    assert_eq!(d.edits[&area].text(), "fn a() {\n}\n    b(\")\");\nlast");
    d.input(with(Key::Up, alt));
    assert_eq!(d.edits[&area].text(), text);
    d.input(with(Key::Char('d'), cmd_shift));
    assert_eq!(d.edits[&area].text(), "fn a() {\n    b(\")\");\n    b(\")\");\n}\nlast");
    // Plain text: Alt-Up is a paragraph move, and nothing is commented.
    let plain = global(&d, w, 3);
    let at = center(&mut d, plain);
    click(&mut d, at);
    d.input(with(Key::End, cmd));
    d.input(with(Key::Up, alt));
    d.input(with(Key::Char(';'), cmd));
    assert_eq!(d.edits[&plain].text(), "one\n\ntwo", "unchanged");
    assert_eq!(prop(&d, plain, "_brackets"), Value::Null);
}

/// A read-only text area (`readOnly`): its text is selected, copied, scrolled and
/// marked as any other, and no key, menu or paste changes it.
#[test]
fn read_only_text_is_selected_and_copied_but_not_changed() {
    let mut d = desk();
    let text = (1..=40).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {
                "x": 10, "y": 10, "w": 300, "h": 200, "value": text, "readOnly": true, "tabs": "  ", "syntax": "typescript"}},
            {"op": "create", "id": 3, "type": "text_field", "props": {"x": 10, "y": 220, "w": 100}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "listen", "id": 2, "events": ["change"]}
        ]),
    );
    let area = global(&d, w, 2);
    d.relayout();
    let at = center(&mut d, area);
    click(&mut d, at);
    assert_eq!(d.focus, Some(area));
    let cmd = Mods { logo: true, ..Mods::default() };
    let emacs = Mods { ctrl: true, ..Mods::default() };
    let shift = Mods { shift: true, ..Mods::default() };
    let press = |d: &mut Desktop, key: Key, mods: Mods| d.input(Input::Key { key, mods }).1;
    press(&mut d, Key::Home, cmd);
    for _ in 0..4 {
        press(&mut d, Key::Right, shift);
    }
    d.clipboard = protocol::Clipboard::text("pasted".into());
    let mut out = Vec::new();
    for (key, mods) in [
        (Key::Char('q'), Mods::default()),
        (Key::Enter, Mods::default()),
        (Key::Backspace, Mods::default()),
        (Key::Delete, Mods::default()),
        (Key::Backspace, cmd),
        (Key::Char('v'), cmd),
        (Key::Char('x'), cmd),
        (Key::Char('z'), cmd),
        (Key::Char(';'), cmd),
        (Key::Char('k'), emacs),
        (Key::Char('t'), emacs),
    ] {
        out.extend(press(&mut d, key, mods));
        assert_eq!(d.text_value(area), text, "{key:?} {mods:?}");
        assert_eq!(d.edits[&area].text(), text, "{key:?} {mods:?}");
    }
    assert!(!events(&out).iter().any(|(_, e, _)| e == "change"), "{:?}", events(&out));
    assert_eq!(d.clipboard.text, "pasted", "a cut takes nothing");
    assert_eq!(d.edits[&area].selected_text(), "line", "the selection stays");
    // Copying works, and the menu offers only what does.
    press(&mut d, Key::Char('c'), cmd);
    assert_eq!(d.clipboard.text, "line");
    use crate::desktop::editmenu::EditCmd;
    let can: Vec<_> = EditCmd::ALL.into_iter().filter(|&c| d.edit_enabled(c)).collect();
    assert_eq!(can, [EditCmd::Copy, EditCmd::SelectAll, EditCmd::Speak]);
    assert_eq!(d.text_edit_cmds(area), Some(&[EditCmd::Copy, EditCmd::SelectAll, EditCmd::Speak][..]));
    // The caret still moves and scrolls it.
    press(&mut d, Key::End, cmd);
    press(&mut d, Key::End, emacs);
    assert!(prop(&d, area, "_scroll").as_f64().unwrap() > 0.0);
    // Tab can't indent it, so it goes on to the next control.
    press(&mut d, Key::Tab, Mods::default());
    assert_eq!(d.focus, Some(global(&d, w, 3)));
    // The app still sets the text, and can let it be typed in again.
    commit(&mut d, 8, w, json!([{"op": "set", "id": 2, "props": {"value": "new"}}]));
    assert_eq!(d.text_value(area), "new");
    commit(&mut d, 9, w, json!([{"op": "set", "id": 2, "props": {"readOnly": false}}]));
    click(&mut d, at);
    typed(&mut d, "!");
    assert_ne!(d.text_value(area), "new");
}

#[test]
fn escape_clears_a_search_field_and_no_other() {
    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "two words", "search": true}));
    d.set_focus(Some(field));
    let out = key(&mut d, Key::Escape);
    assert_eq!(events(&out), [(3, "change".to_owned(), json!(""))]);
    assert_eq!(d.text_value(field), "");
    assert_eq!(d.focus, Some(field), "still there to type in");
    assert_eq!(events(&key(&mut d, Key::Escape)), [], "nothing left to clear");

    let mut d = desk();
    let field = text_widget(&mut d, "text_field", json!({"value": "a name"}));
    d.set_focus(Some(field));
    assert_eq!(events(&key(&mut d, Key::Escape)), []);
    assert_eq!(d.text_value(field), "a name");
}

#[test]
fn escape_clears_a_dialogs_search_before_it_cancels_the_dialog() {
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "dialog", "props": {"w": 200, "h": 100}},
            {"op": "create", "id": 3, "type": "text_field", "props": {"value": "ab", "search": true}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
        ]),
    );
    d.relayout();
    let field = global(&d, w, 3);
    d.set_focus(Some(field));
    assert_eq!(events(&key(&mut d, Key::Escape)), [(3, "change".to_owned(), json!(""))]);
    let out = events(&key(&mut d, Key::Escape));
    assert_eq!(out.iter().map(|(n, e, _)| (*n, e.as_str())).collect::<Vec<_>>(), [(2, "cancel")]);
}
