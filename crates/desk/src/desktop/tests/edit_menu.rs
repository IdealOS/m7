//! The Edit menu: under each window's app menu, and on a secondary click on
//! text. Its items do what their shortcuts do where the focus is, and are
//! dimmed where they couldn't.

use super::*;
use crate::desktop::menus::DISABLED_ITEM;

/// A window with a text field (app id 4), a secret one (5), and a selectable
/// list (2) of three rows, all in a vstack (3) listening for `listens`.
fn edit_window(d: &mut Desktop, listens: Value) -> u64 {
    let mut ops = vec![
        json!({"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10, "gap": 10}}),
        json!({"op": "create", "id": 4, "type": "text_field", "props": {"w": 200}}),
        json!({"op": "create", "id": 5, "type": "text_field", "props": {"w": 200, "secret": true}}),
        json!({"op": "create", "id": 2, "type": "vlist", "props": {
            "count": 3, "row_height": 20, "w": 240, "h": 100, "selectable": "multiple"}}),
        json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 4, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 5, "index": 1}),
        json!({"op": "insert", "parent": 3, "child": 2, "index": 2}),
        json!({"op": "listen", "id": 3, "events": listens}),
    ];
    for i in 0..3u64 {
        ops.push(json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}"), "index": i}}));
        ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
    }
    open(d, 7, Value::Array(ops))
}

/// Open window `w`'s app menu and its Edit submenu (with the keyboard), and
/// say which of its items can act.
fn edit_menu(d: &mut Desktop, w: u64) -> Vec<(String, bool)> {
    let button = d.apps.frame_buttons(w)[3];
    let at = center(d, button);
    click(d, at);
    assert_eq!(d.menu.as_ref().expect("open").labels[..2], ["About", "Edit"]);
    key(d, Key::Down);
    key(d, Key::Right);
    let sub = d.menu.as_ref().and_then(|m| m.sub.as_ref()).expect("the Edit submenu");
    sub.labels.iter().cloned().zip(sub.values.iter().map(|v| !v.starts_with(DISABLED_ITEM))).collect()
}

/// Choose `label` from window `w`'s Edit submenu.
fn choose_edit(d: &mut Desktop, w: u64, label: &str) -> Vec<Out> {
    let items = edit_menu(d, w);
    let i = items.iter().position(|(l, _)| l == label).expect("an item");
    for _ in 0..i {
        key(d, Key::Down);
    }
    key(d, Key::Enter)
}

fn enabled(items: &[(String, bool)]) -> Vec<&str> {
    items.iter().filter(|(_, on)| *on).map(|(l, _)| l.as_str()).collect()
}

#[test]
fn the_app_menu_has_an_edit_menu_that_acts_on_the_focused_text_field() {
    let mut d = desk();
    let w = edit_window(&mut d, json!([]));
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    typed(&mut d, "hello");
    let items = edit_menu(&mut d, w);
    let labels: Vec<&str> = items.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, ["Undo", "Redo", "Cut", "Copy", "Paste", "Select All", "Speak Selection"]);
    assert_eq!(enabled(&items), ["Select All"], "nothing selected, nothing on the clipboard");
    key(&mut d, Key::Escape);
    key(&mut d, Key::Escape);
    // Select All, then Copy, from the menu: as Command-A and Command-C.
    choose_edit(&mut d, w, "Select All");
    assert_eq!(d.focus, Some(field), "the menu leaves the focus where it was");
    assert_eq!(enabled(&edit_menu(&mut d, w)), ["Cut", "Copy", "Select All", "Speak Selection"]);
    key(&mut d, Key::Escape);
    key(&mut d, Key::Escape);
    choose_edit(&mut d, w, "Copy");
    assert_eq!(d.clipboard.text, "hello");
    // Paste over the selection, from the menu.
    d.clipboard.text = "bye".into();
    choose_edit(&mut d, w, "Paste");
    assert_eq!(d.text_value(field), "bye");
    // A dimmed item does nothing.
    choose_edit(&mut d, w, "Cut");
    assert_eq!(d.text_value(field), "bye");
}

#[test]
fn a_secret_fields_text_cant_be_copied_or_cut_from_the_menu() {
    let mut d = desk();
    let w = edit_window(&mut d, json!([]));
    let secret = global(&d, w, 5);
    d.set_focus(Some(secret));
    typed(&mut d, "pw");
    d.input(Input::Key { key: Key::Char('a'), mods: Mods { logo: true, ..Mods::default() } });
    assert_eq!(enabled(&edit_menu(&mut d, w)), ["Select All"]);
}

#[test]
fn elsewhere_the_edit_menu_sends_the_app_its_copy_cut_and_paste_events() {
    let mut d = desk();
    let w = edit_window(&mut d, json!(["copy", "paste"]));
    let list = global(&d, w, 2);
    d.set_focus(Some(list));
    d.clipboard.text = "x".into();
    assert_eq!(enabled(&edit_menu(&mut d, w)), ["Copy", "Paste", "Select All"], "no cut: not listened for");
    key(&mut d, Key::Escape);
    key(&mut d, Key::Escape);
    choose_edit(&mut d, w, "Select All");
    assert_eq!(prop(&d, list, "_selected"), json!([[0, 2]]));
    let out = choose_edit(&mut d, w, "Copy");
    let copies: Vec<_> = events(&out).into_iter().filter(|(_, e, _)| e == "copy").collect();
    assert_eq!(copies, [(3, "copy".to_owned(), json!({"rows": [[0, 2]]}))]);
    // With nothing on the clipboard, Paste is dimmed.
    d.clipboard.text.clear();
    assert!(!enabled(&edit_menu(&mut d, w)).contains(&"Paste"));
}

#[test]
fn a_secondary_click_on_a_text_field_offers_its_edit_commands() {
    let mut d = desk();
    let w = edit_window(&mut d, json!([]));
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    typed(&mut d, "abc");
    d.set_focus(None);
    d.clipboard.text = "Z".into();
    let at = center(&mut d, field);
    right_click(&mut d, at);
    assert_eq!(d.focus, Some(field), "it takes the focus");
    let m = d.menu.as_ref().expect("open");
    assert_eq!(m.labels, ["Cut", "Copy", "Paste", "Select All", "Speak Selection"]);
    let on: Vec<bool> = m.values.iter().map(|v| !v.starts_with(DISABLED_ITEM)).collect();
    assert_eq!(on, [false, false, true, true, false]);
    // Paste is the third.
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    key(&mut d, Key::Enter);
    assert_eq!(d.text_value(field), "abcZ");
}

/// What `out` asks speechd to say, and with which token.
fn said(out: &[Out]) -> Option<(u64, String)> {
    out.iter().find_map(|o| match o {
        Out::Speak { token, params } => {
            assert_eq!((&params["voice"], &params["stream"]), (&json!("heart"), &json!(true)));
            Some((*token, params["text"].as_str().unwrap().to_owned()))
        }
        _ => None,
    })
}

fn stops(out: &[Out]) -> bool {
    out.iter().any(|o| matches!(o, Out::Request { to, method, .. } if to == "speech" && method == "stop"))
}

#[test]
fn speak_selection_says_whats_selected_and_then_offers_to_stop() {
    let mut d = desk();
    let w = edit_window(&mut d, json!([]));
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    typed(&mut d, "hello there");
    assert_eq!(said(&choose_edit(&mut d, w, "Speak Selection")), None, "nothing selected: dimmed");
    choose_edit(&mut d, w, "Select All");
    let (token, text) = said(&choose_edit(&mut d, w, "Speak Selection")).expect("speaks");
    assert_eq!(text, "hello there");
    assert_eq!(d.clipboard.text, "", "the clipboard is left alone");
    // While it speaks the item stops it, wherever the focus is.
    d.set_focus(None);
    let out = choose_edit(&mut d, w, "Stop Speaking");
    assert!(stops(&out) && said(&out).is_none(), "{out:?}");
    let stopped = Err(BusError { code: "stopped".into(), message: "stopped".into() });
    assert!(said(&d.call(Call::Reply { token, result: stopped })).is_none());
    // Heard to its end, it's Speak Selection again.
    d.set_focus(Some(field));
    let (token, _) = said(&choose_edit(&mut d, w, "Speak Selection")).expect("speaks again");
    d.call(Call::Reply { token, result: Ok(json!({})) });
    assert!(edit_menu(&mut d, w).contains(&("Speak Selection".to_owned(), true)));
}

#[test]
fn long_text_is_said_a_part_at_a_time_until_its_stopped() {
    let mut d = desk();
    let w = edit_window(&mut d, json!([]));
    d.set_focus(Some(global(&d, w, 4)));
    let text = "A sentence to say. ".repeat(300);
    typed(&mut d, text.trim());
    choose_edit(&mut d, w, "Select All");
    let mut out = choose_edit(&mut d, w, "Speak Selection");
    let mut parts = Vec::new();
    while let Some((token, part)) = said(&out) {
        assert!(part.len() <= protocol::speech::MAX_TEXT);
        parts.push(part);
        out = d.call(Call::Reply { token, result: Ok(json!({})) });
    }
    assert_eq!(parts.len(), 3);
    assert_eq!(parts.join(" "), text.trim());
    // Stopped, the part under way being heard after all doesn't start the next.
    let (token, _) = said(&choose_edit(&mut d, w, "Speak Selection")).expect("speaks");
    choose_edit(&mut d, w, "Stop Speaking");
    assert!(said(&d.call(Call::Reply { token, result: Ok(json!({})) })).is_none());
    // Something else speaking instead ends it too.
    let (token, _) = said(&choose_edit(&mut d, w, "Speak Selection")).expect("speaks");
    let stopped = Err(BusError { code: "stopped".into(), message: "stopped".into() });
    assert!(said(&d.call(Call::Reply { token, result: stopped })).is_none());
    assert!(edit_menu(&mut d, w).contains(&("Speak Selection".to_owned(), true)));
}
