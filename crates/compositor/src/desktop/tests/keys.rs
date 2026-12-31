//! Key listeners, focus, the caret and undo, and editing keys.

use super::*;

/// With nothing focused, a window's key listener hears the keys, named as the
/// web names them, with the modifiers held.
#[test]
fn a_key_listener_hears_keys_when_nothing_is_focused() {
    let mut d = desk();
    key_window(&mut d, false);
    assert_eq!(d.focus, None);
    let out = key(&mut d, Key::Left);
    let no_mods = json!({"shift": false, "ctrl": false, "alt": false, "logo": false});
    assert_eq!(keys_heard(&out), [(6, json!({"key": "ArrowLeft", "mods": no_mods}))]);
    let out = d
        .input(Input::Key { key: Key::Char('z'), mods: Mods { logo: true, shift: true, ..Mods::default() } })
        .1;
    assert_eq!(
        keys_heard(&out),
        [(6, json!({"key": "z", "mods": {"shift": true, "ctrl": false, "alt": false, "logo": true}}))]
    );
    assert_eq!(keys_heard(&key(&mut d, Key::Escape))[0].1["key"], "Escape", "Escape too, with no dialog");
}

/// A clicked card is focused; the keys it doesn't use go up to the table.
/// What a focused widget uses stays with it.
#[test]
fn keys_a_focused_node_does_not_use_go_up_to_its_key_listener() {
    let mut d = desk();
    let w = key_window(&mut d, false);
    let (button, field, card) = (global(&d, w, 4), global(&d, w, 5), global(&d, w, 7));
    let at = center(&mut d, card);
    click(&mut d, at);
    assert_eq!(d.focus, Some(card));
    assert_eq!(
        keys_heard(&key(&mut d, Key::Enter)),
        [(6, json!({"key": "Enter", "mods": {"shift": false, "ctrl": false, "alt": false, "logo": false}}))]
    );
    // The button is outside the table: Enter presses it, and an arrow goes nowhere.
    d.set_focus(Some(button));
    let out = key(&mut d, Key::Enter);
    assert!(keys_heard(&out).is_empty());
    assert!(events(&out).iter().any(|(n, e, _)| *n == 4 && e == "click"), "{out:?}");
    assert!(keys_heard(&key(&mut d, Key::Down)).is_empty(), "no listener above the button");
    // Typing in the field is the field's.
    d.set_focus(Some(field));
    assert!(keys_heard(&typed(&mut d, "ab")).is_empty());
    assert_eq!(d.text_value(field), "ab");
}

/// Command-P is the app's from a list or a text field too, which keep their own.
#[test]
fn command_and_a_letter_goes_up_from_lists_and_fields() {
    let mut d = desk();
    let w = key_window(&mut d, false);
    commit(
        &mut d,
        9,
        w,
        json!([
            {"op": "create", "id": 20, "type": "dialog", "props": {}},
            {"op": "create", "id": 21, "type": "text_field", "props": {"value": ""}},
            {"op": "create", "id": 22, "type": "vlist", "props": {"count": 3, "row_height": 20, "h": 60, "scroll_keys": true}},
            {"op": "insert", "parent": 2, "child": 20, "index": 2},
            {"op": "insert", "parent": 20, "child": 21, "index": 0},
            {"op": "insert", "parent": 20, "child": 22, "index": 1},
            {"op": "listen", "id": 20, "events": ["key"]}
        ]),
    );
    let mut press = |node: u64, c: char, logo: bool| {
        let node = global(&d, w, node);
        d.set_focus(Some(node));
        let key = Input::Key { key: Key::Char(c), mods: Mods { logo, ..Mods::default() } };
        keys_heard(&d.input(key).1).len()
    };
    for node in [21, 22] {
        assert_eq!(press(node, 'p', true), 1, "{node}");
        assert_eq!(press(node, 'a', true), 0, "{node}");
    }
    assert_eq!(press(21, 'p', false), 0, "typed in the field");
    // A list has no use for a letter, but Space scrolls this one.
    assert_eq!(press(22, 'p', false), 1);
    assert_eq!(press(22, ' ', false), 0);
}

/// A list with a selection keeps the keys that move through it, and passes the
/// rest on to the app: a letter that archives the message chosen, say.
#[test]
fn a_focused_list_passes_on_the_keys_it_does_not_use() {
    let mut d = desk();
    let w = key_window(&mut d, false);
    commit(
        &mut d,
        9,
        w,
        json!([
            {"op": "create", "id": 20, "type": "dialog", "props": {}},
            {"op": "create", "id": 21, "type": "vlist",
             "props": {"count": 9, "row_height": 20, "h": 60, "selectable": "single", "selected": [[1, 1]]}},
            {"op": "insert", "parent": 2, "child": 20, "index": 2},
            {"op": "insert", "parent": 20, "child": 21, "index": 0},
            {"op": "listen", "id": 20, "events": ["key"]}
        ]),
    );
    let list = global(&d, w, 21);
    d.set_focus(Some(list));
    for own in [Key::Down, Key::Up, Key::End, Key::Home, Key::PageDown, Key::PageUp, Key::Enter] {
        assert!(keys_heard(&key(&mut d, own)).is_empty(), "{own:?}");
    }
    for other in [Key::Char('e'), Key::Char('#'), Key::Delete] {
        assert_eq!(keys_heard(&key(&mut d, other)).len(), 1, "{other:?}");
    }
}

/// An open dialog keeps the keys: Escape cancels it, and the table behind
/// hears nothing.
#[test]
fn a_dialog_keeps_keys_from_the_listeners_behind_it() {
    let mut d = desk();
    let w = key_window(&mut d, false);
    commit(
        &mut d,
        9,
        w,
        json!([
            {"op": "create", "id": 20, "type": "dialog", "props": {}},
            {"op": "create", "id": 21, "type": "label", "props": {"text": "Won"}},
            {"op": "insert", "parent": 2, "child": 20, "index": 2},
            {"op": "insert", "parent": 20, "child": 21, "index": 0},
            {"op": "listen", "id": 20, "events": ["cancel"]}
        ]),
    );
    assert!(keys_heard(&key(&mut d, Key::Left)).is_empty());
    let out = key(&mut d, Key::Escape);
    assert!(keys_heard(&out).is_empty());
    assert!(events(&out).iter().any(|(n, e, _)| *n == 20 && e == "cancel"), "{out:?}");
}

/// A slider uses the arrows, and passes the keys it doesn't use on: a video
/// player's Space reaches its dialog while the seek slider has the focus.
#[test]
fn keys_a_focused_slider_does_not_use_go_up_to_its_key_listener() {
    let mut d = desk();
    let w = key_window(&mut d, false);
    commit(
        &mut d,
        9,
        w,
        json!([
            {"op": "create", "id": 20, "type": "dialog", "props": {}},
            {"op": "create", "id": 21, "type": "slider", "props": {"value": 0, "min": 0, "max": 60, "step": 5}},
            {"op": "insert", "parent": 2, "child": 20, "index": 2},
            {"op": "insert", "parent": 20, "child": 21, "index": 0},
            {"op": "listen", "id": 20, "events": ["key"]}
        ]),
    );
    let slider = global(&d, w, 21);
    assert_eq!(d.focus, Some(slider), "the dialog focused its slider");
    assert!(keys_heard(&key(&mut d, Key::Right)).is_empty(), "the slider's own");
    assert_eq!(d.scene.node(slider).unwrap().props.get("value").and_then(Value::as_f64), Some(5.0));
    assert_eq!(
        keys_heard(&key(&mut d, Key::Char(' '))),
        [(20, json!({"key": " ", "mods": {"shift": false, "ctrl": false, "alt": false, "logo": false}}))]
    );
    assert_eq!(keys_heard(&key(&mut d, Key::Char('l'))).len(), 1);
}

/// A key listener marked `focusable` is a Tab stop, so the keyboard can get
/// back to it from the toolbar; one that isn't, isn't.
#[test]
fn a_focusable_key_listener_is_a_tab_stop() {
    let mut d = desk();
    let w = key_window(&mut d, true);
    let (button, field, table) = (global(&d, w, 4), global(&d, w, 5), global(&d, w, 6));
    let stops: Vec<NodeId> = (0..3)
        .map(|_| {
            key(&mut d, Key::Tab);
            d.focus.unwrap()
        })
        .collect();
    assert_eq!(stops, [button, field, table]);
    assert_eq!(keys_heard(&key(&mut d, Key::Right))[0].0, 6, "focused, it hears keys");
    let mut d = desk();
    let w = key_window(&mut d, false);
    let stops: Vec<NodeId> = (0..3)
        .map(|_| {
            key(&mut d, Key::Tab);
            d.focus.unwrap()
        })
        .collect();
    assert_eq!(stops, [global(&d, w, 4), global(&d, w, 5), global(&d, w, 4)]);
}

/// A stack that hears clicks and is `focusable` (the SDK's `pressable`) is a
/// Tab stop with a focus ring, Enter and Space press it, and keys it doesn't
/// use go on to the key listener above it. Without `focusable` it's no stop.
#[test]
fn a_focusable_clickable_stack_is_one_control() {
    let ops = |focusable: bool| {
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"gap": 8, "w": 300, "h": 200}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "Go"}},
            {"op": "create", "id": 4, "type": "vstack", "props": {"w": 80, "h": 60, "focusable": focusable}},
            {"op": "create", "id": 5, "type": "label", "props": {"text": "12"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "listen", "id": 2, "events": ["key"]},
            {"op": "listen", "id": 3, "events": ["click"]},
            {"op": "listen", "id": 4, "events": ["click"]}
        ])
    };
    let mut d = desk();
    let w = open(&mut d, 7, ops(true));
    let (button, cell) = (global(&d, w, 3), global(&d, w, 4));
    key(&mut d, Key::Tab);
    assert_eq!(d.focus, Some(button));
    key(&mut d, Key::Tab);
    assert_eq!(d.focus, Some(cell), "a Tab stop");
    assert_eq!(d.prop(cell, "_focus"), Some(&json!(true)), "so it shows the focus ring");
    for k in [Key::Enter, Key::Char(' ')] {
        let out = key(&mut d, k);
        assert!(events(&out).iter().any(|(n, e, _)| *n == 4 && e == "click"), "{k:?}: {out:?}");
        assert!(keys_heard(&out).is_empty());
    }
    assert_eq!(keys_heard(&key(&mut d, Key::Right))[0].0, 2, "arrows go on up");
    // Shift+Enter isn't a press.
    let out = d.input(Input::Key { key: Key::Enter, mods: Mods { shift: true, ..Mods::default() } }).1;
    assert!(!events(&out).iter().any(|(_, e, _)| e == "click"));

    let mut d = desk();
    let w = open(&mut d, 7, ops(false));
    key(&mut d, Key::Tab);
    key(&mut d, Key::Tab);
    assert_eq!(d.focus, Some(global(&d, w, 3)), "only the button");
}

/// Apps that listen hear where the caret and selection are, and can select
/// text and focus a field; Command-Up stays in a text area.
#[test]
fn apps_hear_and_move_the_caret_and_selection() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 8, "gap": 8}},
            {"op": "create", "id": 3, "type": "text_area", "props": {"value": "hello world", "w": 300, "h": 120}},
            {"op": "create", "id": 4, "type": "text_field", "props": {}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "listen", "id": 3, "events": ["select"]}
        ]),
    );
    let (area, field) = (global(&d, w, 3), global(&d, w, 4));
    let commit =
        |d: &mut Desktop, ops: Value| d.call(request(9, "commit", json!({"window": w, "ops": ops}), false));
    let out = commit(&mut d, json!([{"op": "set", "id": 3, "props": {"undo_group": "x"}}]));
    assert!(matches!(out.last(), Some(Out::Respond { result: Err(_), .. })), "{out:?}");
    let selects = |out: &[Out]| -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "select").map(|(_, _, v)| v).collect()
    };
    let out = commit(&mut d, json!([{"op": "set", "id": 3, "props": {"selection": [6, 11]}}]));
    assert_eq!(selects(&out), [json!([6, 11])]);
    assert_eq!(d.edits[&area].selected_text(), "world");
    assert_eq!(prop(&d, area, "_sel").as_array().map(Vec::len), Some(1), "highlighted, though not focused");
    assert_eq!(prop(&d, area, "selection"), Value::Null, "a request, not a prop");
    // The same selection again is no news; a key that moves the caret is.
    assert!(
        selects(&commit(&mut d, json!([{"op": "set", "id": 3, "props": {"selection": [6, 11]}}]))).is_empty()
    );
    commit(&mut d, json!([{"op": "set", "id": 3, "props": {"focus": true}}]));
    assert_eq!(d.focus, Some(area));
    let out = d.input(Input::Key { key: Key::Up, mods: Mods { logo: true, ..Mods::default() } }).1;
    assert_eq!(selects(&out), [json!([0, 0])], "Command-Up: the text's start");
    assert!(d.apps.frame_of(w).is_some_and(|f| prop(&d, f, "w").as_f64() != Some(1280.0)), "not maximized");
    // A field that doesn't listen says nothing; focus moves to it on request.
    commit(&mut d, json!([{"op": "set", "id": 4, "props": {"focus": true}}]));
    assert_eq!(d.focus, Some(field));
    assert!(selects(&typed(&mut d, "hi")).is_empty());
    let out = commit(&mut d, json!([{"op": "set", "id": 3, "props": {"selection": "all"}}]));
    assert!(matches!(out.last(), Some(Out::Respond { result: Err(_), .. })), "{out:?}");
}

/// Command-Z undoes a bound field's last run of typing through db, by its
/// change sets; Command-Shift-Z undoes the undos.
#[test]
fn command_z_undoes_a_bound_fields_edits_through_db() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body"}, "w": 300, "h": 120}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    let area = global(&d, w, 2);
    let requests = |out: &[Out], m: &str| -> Vec<(u64, Value)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { token, method, params, .. } if method == m => Some((*token, params.clone())),
                _ => None,
            })
            .collect()
    };
    let at = center(&mut d, area);
    click(&mut d, at);
    let typing = requests(&typed(&mut d, "ab"), "splice");
    assert_eq!(typing.len(), 2);
    for (i, (token, _)) in typing.iter().enumerate() {
        d.call(Call::Reply { token: *token, result: Ok(json!({"change_set": 10 + i})) });
    }
    let cmd = |shift| Mods { logo: true, shift, ..Mods::default() };
    let undos = requests(&d.input(Input::Key { key: Key::Char('z'), mods: cmd(false) }).1, "undo");
    assert_eq!(
        undos.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>(),
        [
            json!({"change_set": 11, "as": "org.example.test"}),
            json!({"change_set": 10, "as": "org.example.test"})
        ],
        "the run of typing, newest first, as the app"
    );
    for (i, (token, _)) in undos.iter().enumerate() {
        d.call(Call::Reply { token: *token, result: Ok(json!({"change_set": 20 + i})) });
    }
    assert!(requests(&d.input(Input::Key { key: Key::Char('z'), mods: cmd(false) }).1, "undo").is_empty());
    // The app's own change sets (a replace, say) undo as a step too.
    let ops = json!([{"op": "set", "id": 2, "props": {"undo_group": [30, 31]}}]);
    d.call(request(9, "commit", json!({"window": w, "ops": ops}), false));
    let undos = requests(&d.input(Input::Key { key: Key::Char('z'), mods: cmd(false) }).1, "undo");
    let sets: Vec<Value> = undos.iter().map(|(_, p)| p["change_set"].clone()).collect();
    assert_eq!(sets, [json!(31), json!(30)]);
    // Redo waits for db to answer the undo.
    assert!(requests(&d.input(Input::Key { key: Key::Char('Z'), mods: cmd(true) }).1, "undo").is_empty());
    for (i, (token, _)) in undos.iter().enumerate() {
        d.call(Call::Reply { token: *token, result: Ok(json!({"change_set": 40 + i})) });
    }
    let redos = requests(&d.input(Input::Key { key: Key::Char('Z'), mods: cmd(true) }).1, "undo");
    let sets: Vec<Value> = redos.iter().map(|(_, p)| p["change_set"].clone()).collect();
    assert_eq!(sets, [json!(41), json!(40)], "redo undoes the undos");
}

#[test]
fn text_fields_take_emacs_and_mac_keys() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let field = global(&d, w, 7);
    let at = center(&mut d, field);
    click(&mut d, at);
    for c in "hello world".chars() {
        key(&mut d, Key::Char(c));
    }
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    let cmd = Mods { logo: true, ..Mods::default() };
    let alt = Mods { alt: true, ..Mods::default() };
    let caret = |d: &Desktop| d.edits[&field].caret();
    key_with(&mut d, Key::Char('a'), ctrl);
    assert_eq!(caret(&d), 0, "Ctrl-A: the line's start");
    key_with(&mut d, Key::Char('e'), ctrl);
    assert_eq!(caret(&d), 11, "Ctrl-E: its end");
    key_with(&mut d, Key::Char('b'), ctrl);
    key_with(&mut d, Key::Char('b'), ctrl);
    key_with(&mut d, Key::Char('f'), ctrl);
    assert_eq!(caret(&d), 10, "Ctrl-B, -B, -F");
    key_with(&mut d, Key::Char('d'), ctrl);
    assert_eq!(d.text_value(field), "hello worl", "Ctrl-D deletes forward");
    key_with(&mut d, Key::Left, cmd);
    assert_eq!(caret(&d), 0, "Command-Left");
    key_with(&mut d, Key::Right, alt);
    assert_eq!(caret(&d), 5, "Option-Right: a word");
    key_with(&mut d, Key::Char('k'), ctrl);
    assert_eq!(d.text_value(field), "hello", "Ctrl-K kills to the end");
    key_with(&mut d, Key::Char('a'), ctrl);
    key_with(&mut d, Key::Char('y'), ctrl);
    assert_eq!(d.text_value(field), " worlhello", "Ctrl-Y yanks it back");
    key_with(&mut d, Key::Backspace, alt);
    assert_eq!(d.text_value(field), " hello", "Option-Backspace deletes the word before the caret");
    // Command-A selects everything; Ctrl-C still copies.
    key_with(&mut d, Key::Char('a'), cmd);
    key_with(&mut d, Key::Char('c'), ctrl);
    assert_eq!(d.clipboard.text, " hello");
    key_with(&mut d, Key::Char('q'), ctrl);
    assert_eq!(d.text_value(field), " hello", "other Ctrl letters type nothing");
}

/// A selectable list (app id 2, 10 rows) under a vstack (app id 3) that
/// listens for `events`, with a text field (app id 4) beside it.
fn clip_window(d: &mut Desktop, events: Value) -> u64 {
    let mut ops = vec![
        json!({"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10, "gap": 10}}),
        json!({"op": "create", "id": 4, "type": "text_field", "props": {"w": 200}}),
        json!({"op": "create", "id": 2, "type": "vlist", "props": {
            "count": 10, "row_height": 20, "w": 240, "h": 200, "selectable": "multiple"}}),
        json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 4, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 2, "index": 1}),
        json!({"op": "listen", "id": 3, "events": events}),
    ];
    for i in 0..10u64 {
        ops.push(json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}"), "index": i}}));
        ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
    }
    open(d, 7, Value::Array(ops))
}

fn shortcut(d: &mut Desktop, c: char, mods: Mods) -> Vec<(NodeId, String, Value)> {
    let out = d.input(Input::Key { key: Key::Char(c), mods }).1;
    events(&out).into_iter().filter(|(_, e, _)| e != "selection").collect()
}

/// Command (or Ctrl) with X, C and V in a list go to the app listening for
/// them, with the selected rows; a paste brings the clipboard.
#[test]
fn cut_copy_and_paste_in_a_list_go_to_the_app_listening_with_the_selection() {
    let mut d = desk();
    let w = clip_window(&mut d, json!(["copy", "cut", "paste"]));
    let list = global(&d, w, 2);
    d.set_focus(Some(list));
    d.set_selection(
        list,
        crate::selection::Selection { ranges: vec![(1, 2), (5, 5)], anchor: Some(1), cursor: Some(5) },
        false,
    );
    let cmd = Mods { logo: true, ..Mods::default() };
    let heard = shortcut(&mut d, 'c', cmd);
    assert_eq!(heard, [(3, "copy".to_owned(), json!({"rows": [[1, 2], [5, 5]]}))]);
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    assert_eq!(shortcut(&mut d, 'x', ctrl)[0].1, "cut", "Ctrl works as Command");
    d.clipboard = protocol::Clipboard::text("one\ntwo".into());
    assert_eq!(
        shortcut(&mut d, 'v', cmd),
        [(3, "paste".to_owned(), json!({"text": "one\ntwo", "doc": null}))]
    );
    // A paste brings every form the item has, for the app to choose from.
    d.clipboard.html = Some("<p>one</p><p>two</p>".into());
    assert_eq!(
        shortcut(&mut d, 'v', cmd),
        [(3, "paste".to_owned(), json!({"text": "one\ntwo", "doc": null, "html": "<p>one</p><p>two</p>"}))]
    );
    // With Shift or Alt it's another shortcut, and the list keeps its rows.
    assert!(shortcut(&mut d, 'c', Mods { shift: true, ..cmd }).is_empty());
    assert_eq!(prop(&d, list, "_selected"), json!([[1, 2], [5, 5]]));
}

/// A text field keeps its own cut, copy and paste; an app hears only the
/// events it listens for, and with nothing focused, the window's listener does.
#[test]
fn a_text_field_keeps_its_shortcuts_and_apps_hear_only_what_they_listen_for() {
    let mut d = desk();
    let w = clip_window(&mut d, json!(["copy"]));
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    typed(&mut d, "hi");
    let cmd = Mods { logo: true, ..Mods::default() };
    d.input(Input::Key { key: Key::Char('a'), mods: cmd });
    assert!(shortcut(&mut d, 'c', cmd).is_empty());
    assert_eq!(d.clipboard.text, "hi", "the field copied");
    d.set_focus(None);
    assert_eq!(shortcut(&mut d, 'c', cmd), [(3, "copy".to_owned(), json!({}))]);
    assert!(shortcut(&mut d, 'v', cmd).is_empty(), "not listening for paste");
}

/// A picture pasted into a text field goes to the app listening for pastes
/// there (it can't be typed in); text still goes into the field, and with no
/// listener a picture does nothing.
#[test]
fn a_picture_pasted_in_a_text_field_goes_to_the_app() {
    let mut d = desk();
    let w = clip_window(&mut d, json!(["paste"]));
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    let cmd = Mods { logo: true, ..Mods::default() };
    let image = protocol::ClipImage { blob: "0f".repeat(32), mime: "image/jpeg".into(), width: 4, height: 3 };
    d.clipboard = protocol::Clipboard { text: "A cat".into(), image: Some(image), ..Default::default() };
    let heard = shortcut(&mut d, 'v', cmd);
    assert_eq!(heard.len(), 1);
    assert_eq!((heard[0].1.as_str(), &heard[0].2["image"]["blob"]), ("paste", &json!("0f".repeat(32))));
    assert_eq!(d.text_value(field), "", "not typed in as well");
    // Text alone is the field's.
    d.clipboard = protocol::Clipboard::text("hello".into());
    assert!(!shortcut(&mut d, 'v', cmd).iter().any(|(_, e, _)| e == "paste"));
    assert_eq!(d.text_value(field), "hello");
}

#[test]
fn a_picture_with_no_app_to_take_it_pastes_its_text() {
    let mut d = desk();
    let w = clip_window(&mut d, json!([]));
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    let image = protocol::ClipImage { blob: "0f".repeat(32), mime: "image/png".into(), width: 4, height: 3 };
    d.clipboard = protocol::Clipboard { text: "A cat".into(), image: Some(image), ..Default::default() };
    let heard = shortcut(&mut d, 'v', Mods { logo: true, ..Mods::default() });
    assert!(!heard.iter().any(|(_, e, _)| e == "paste"));
    assert_eq!(d.text_value(field), "A cat");
}

/// The user's choice of Mod: the same chords, on other keys.
#[test]
fn mod_can_be_ctrl() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let field = global(&d, w, 7);
    d.call(Call::Keymaps { chosen: Some("PC-style".into()), doc: None, profiles: vec![] });
    d.set_focus(Some(field));
    typed(&mut d, "hello world");
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    let logo = Mods { logo: true, ..Mods::default() };
    key_with(&mut d, Key::Char('a'), ctrl);
    key_with(&mut d, Key::Char('c'), ctrl);
    assert_eq!(d.clipboard.text, "hello world", "Ctrl-A selects all, rather than going to the line's start");
    key_with(&mut d, Key::Right, ctrl);
    key_with(&mut d, Key::Left, ctrl);
    assert_eq!(d.edits[&field].caret(), 6, "Ctrl-Left still goes by words");
    key_with(&mut d, Key::Char('k'), ctrl);
    assert_eq!(d.text_value(field), "hello ", "a letter nothing is bound to still edits");
    // Ctrl-M minimizes now.
    key_with(&mut d, Key::Char('m'), ctrl);
    assert_eq!(d.top_window(), None);
    // Super, as Sys, is accepted for Mod by what widgets do.
    d.restore_last();
    d.set_focus(Some(field));
    key_with(&mut d, Key::Char('a'), ctrl);
    key_with(&mut d, Key::Char('x'), logo);
    assert_eq!((d.clipboard.text.as_str(), d.text_value(field).as_str()), ("hello ", ""));
}

/// Command-Up maximizes, but in text it's the caret's.
#[test]
fn mod_up_maximizes_unless_text_has_the_focus() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let up = Input::Key { key: Key::Up, mods: Mods { logo: true, ..Mods::default() } };
    d.set_focus(Some(global(&d, w, 7)));
    d.input(up);
    assert!(!d.apps.is_maximized(w));
    d.set_focus(None);
    d.input(up);
    assert!(d.apps.is_maximized(w));
}

/// An action nothing does is still a key for the app: apps that check keys
/// themselves hear Command-N, and Ctrl-N where it isn't typing.
#[test]
fn a_chord_whose_action_nobody_has_goes_to_the_key_listener() {
    let mut d = desk();
    key_window(&mut d, false);
    for mods in [Mods { logo: true, ..Mods::default() }, Mods { ctrl: true, ..Mods::default() }] {
        let out = d.input(Input::Key { key: Key::Char('n'), mods }).1;
        assert_eq!(keys_heard(&out).len(), 1, "{mods:?}");
    }
    // The compositor's own never get there.
    let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
    assert!(keys_heard(&d.input(Input::Key { key: Key::Char('1'), mods: ctrl_alt }).1).is_empty());
}

/// Next-group goes from pane to pane of a split view.
#[test]
fn mod_alt_tab_goes_from_pane_to_pane() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "split", "props": {}},
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 4, "type": "vstack", "props": {}},
            {"op": "create", "id": 5, "type": "button", "props": {"text": "A"}},
            {"op": "create", "id": 6, "type": "button", "props": {"text": "B"}},
            {"op": "create", "id": 7, "type": "button", "props": {"text": "C"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 3, "child": 5, "index": 0},
            {"op": "insert", "parent": 3, "child": 6, "index": 1},
            {"op": "insert", "parent": 4, "child": 7, "index": 0}
        ]),
    );
    let mods = Mods { logo: true, alt: true, ..Mods::default() };
    let mut stops = Vec::new();
    for shift in [false, false, false, true] {
        key_with(&mut d, Key::Tab, Mods { shift, ..mods });
        stops.push(d.focus.unwrap());
    }
    let (a, c) = (global(&d, w, 5), global(&d, w, 7));
    assert_eq!(stops, [a, c, a, c]);
}

/// Styled text pasted in a field goes to the app only where the field asks for
/// it (`pasteHtml`); elsewhere its plain text is typed in.
#[test]
fn styled_text_goes_to_the_app_only_where_the_field_asks() {
    let mut d = desk();
    let w = clip_window(&mut d, json!(["paste"]));
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    let cmd = Mods { logo: true, ..Mods::default() };
    d.clipboard = protocol::Clipboard {
        html: Some("<p><b>Hi</b></p>".into()),
        ..protocol::Clipboard::text("Hi".into())
    };
    assert!(!shortcut(&mut d, 'v', cmd).iter().any(|(_, e, _)| e == "paste"));
    assert_eq!(d.text_value(field), "Hi", "no pasteHtml: its text");
    commit(&mut d, 90, w, json!([{"op": "set", "id": 4, "props": {"pasteHtml": true}}]));
    let heard = shortcut(&mut d, 'v', cmd);
    assert_eq!(heard.len(), 1);
    assert_eq!((heard[0].1.as_str(), &heard[0].2["html"]), ("paste", &json!("<p><b>Hi</b></p>")));
    assert_eq!(d.text_value(field), "Hi", "not typed in as well");
    // Plain text is still the field's.
    d.clipboard = protocol::Clipboard::text("!".into());
    assert!(!shortcut(&mut d, 'v', cmd).iter().any(|(_, e, _)| e == "paste"));
    assert_eq!(d.text_value(field), "Hi!");
}

/// Files pasted in a text field go to the app listening for pastes there, as a
/// picture does; with no listener their names are typed in.
#[test]
fn files_pasted_in_a_text_field_go_to_the_app() {
    let mut d = desk();
    let w = clip_window(&mut d, json!(["paste"]));
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    let cmd = Mods { logo: true, ..Mods::default() };
    let file = protocol::ClipFile {
        name: "plan.pdf".into(),
        mime: "application/pdf".into(),
        size: 13,
        blob: "0f".repeat(32),
    };
    d.clipboard = protocol::Clipboard { text: "plan.pdf".into(), files: vec![file], ..Default::default() };
    let heard = shortcut(&mut d, 'v', cmd);
    assert_eq!(heard.len(), 1);
    assert_eq!((heard[0].1.as_str(), &heard[0].2["files"][0]["name"]), ("paste", &json!("plan.pdf")));
    assert_eq!(d.text_value(field), "", "not typed in as well");
}

#[test]
fn a_grid_that_asks_for_tab_hears_it_from_itself_and_a_field_in_it() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"w": 200, "h": 100, "focusable": true, "tabKey": true}},
            {"op": "create", "id": 3, "type": "text_field", "props": {"w": 100}},
            {"op": "create", "id": 4, "type": "button", "props": {"label": "Go"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 1, "child": 4, "index": 1},
            {"op": "listen", "id": 2, "events": ["key"]},
            {"op": "listen", "id": 4, "events": ["click"]}
        ]),
    );
    let [grid, field, button] = [2, 3, 4].map(|n| global(&d, w, n));
    let tab = |d: &mut Desktop, mods| keys_heard(&d.input(Input::Key { key: Key::Tab, mods }).1);
    for from in [grid, field] {
        d.set_focus(Some(from));
        let heard = tab(&mut d, Mods::default());
        assert_eq!((heard.len(), &heard[0].1["key"]), (1, &json!("Tab")));
        let back = tab(&mut d, Mods { shift: true, ..Mods::default() });
        assert_eq!(back[0].1["mods"]["shift"], true);
        assert_eq!(d.focus, Some(from), "the focus stays");
        assert_eq!(d.text_value(field), "", "and nothing's typed");
    }
    // Ctrl-Tab still leaves it.
    d.set_focus(Some(field));
    assert!(tab(&mut d, Mods { ctrl: true, ..Mods::default() }).is_empty());
    assert_eq!(d.focus, Some(button));
}
