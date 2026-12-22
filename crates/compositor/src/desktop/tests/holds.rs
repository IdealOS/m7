//! Held actions: begun by a key, and always ended; and the hand tool they turn on.

use super::*;

const PLAIN: Mods = Mods { ctrl: false, alt: false, shift: false, logo: false };
const CMD: Mods = Mods { logo: true, ..PLAIN };
const SPACE: Key = Key::Char(' ');

/// A window with a 400 by 160 canvas being edited (2) with "box", 40 by 20 at (100,
/// 50), on it, and under it a text field (4) and a button (5). Its app holds
/// `notes.pan`, which `Space`, `H`, `Shift+K` and `Mod+J` ask for.
fn window(d: &mut Desktop) -> u64 {
    let w = open(
        d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "canvas", "props": {"x": 0, "y": 0, "w": 400, "h": 160, "edit": true}},
            {"op": "create", "id": 3, "type": "rect", "props":
                {"object": "box", "x": 100, "y": 50, "w": 40, "h": 20, "color": "#ff0000"}},
            {"op": "create", "id": 4, "type": "text_field", "props": {"y": 170, "w": 200, "h": 28}},
            {"op": "create", "id": 5, "type": "button", "props": {"y": 210, "label": "Fit"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 1, "child": 4, "index": 1},
            {"op": "insert", "parent": 1, "child": 5, "index": 2},
        ]),
    );
    declare(d, w, json!([{"id": "notes.pan", "label": "Pan", "held": true}, {"id": "notes.flip"}]));
    let app = d.apps.app_of_window(w).unwrap_or_default();
    let keys = json!({"Space": "notes.pan", "H": "notes.pan", "Shift+K": "notes.pan", "Mod+J": "notes.pan"});
    d.call(Call::AppKeymaps { keymaps: vec![(app, serde_json::from_value(keys).unwrap())] });
    d.relayout();
    w
}

fn declare(d: &mut Desktop, w: u64, actions: Value) -> Vec<Out> {
    let ops = json!([{"op": "set", "id": 1, "props": {"actions": actions}}]);
    d.call(request(9, "commit", json!({"window": w, "ops": ops}), false))
}

/// The phases of `notes.pan` in `out`, in order.
fn phases(out: &[Out]) -> Vec<String> {
    let actions = events(out).into_iter().filter(|(_, e, _)| e == "action");
    actions
        .map(|(node, _, v)| {
            assert_eq!((node, &v["id"]), (1, &json!("notes.pan")));
            v["phase"].as_str().expect("a held action has a phase").to_owned()
        })
        .collect()
}

fn down(d: &mut Desktop, key: Key, mods: Mods) -> Vec<String> {
    phases(&d.input(Input::Key { key, mods }).1)
}

fn up(d: &mut Desktop, key: Key) -> Vec<String> {
    phases(&d.input(Input::KeyUp { key }).1)
}

const NONE: [&str; 0] = [];

/// What Type Lab does: the hand tool, for as long as the action's held.
fn hand(d: &mut Desktop, w: u64, on: bool) {
    commit(d, 9, w, json!([{"op": "set", "id": 2, "props": {"pan": on}}]));
}

fn views(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "view").map(|(_, _, v)| v).collect()
}

#[test]
fn a_held_action_begins_once_however_the_key_repeats_and_ends_as_its_let_go() {
    let mut d = desk();
    window(&mut d);
    assert_eq!(down(&mut d, SPACE, PLAIN), ["begin"]);
    for _ in 0..3 {
        assert_eq!(down(&mut d, SPACE, PLAIN), NONE, "a repeat");
    }
    assert!(d.holds(SPACE));
    assert_eq!(up(&mut d, Key::Char('x')), NONE, "another key");
    assert_eq!(up(&mut d, SPACE), ["end"]);
    assert_eq!(up(&mut d, SPACE), NONE);
    assert!(!d.holds(SPACE));
    assert_eq!(down(&mut d, SPACE, PLAIN), ["begin"], "and again");
}

#[test]
fn a_held_action_ends_when_the_keyboard_or_the_window_goes() {
    let mut d = desk();
    let w = window(&mut d);
    down(&mut d, SPACE, PLAIN);
    assert_eq!(phases(&d.input(Input::KeysUp).1), ["end"], "the hosted window lost the keyboard");
    assert_eq!(up(&mut d, SPACE), NONE);

    down(&mut d, SPACE, PLAIN);
    // Another app's window opens over it.
    let out = d.call(request(20, "open_window", json!({"title": "Over", "width": 200, "height": 100}), true));
    assert_eq!(phases(&out), ["end"]);
    assert_eq!(d.input(Input::Key { key: SPACE, mods: PLAIN }).1.len(), 0, "its repeats go nowhere");
    let frame = d.apps.frame_of(w).unwrap();
    d.bring_forward(frame);
    assert_eq!(down(&mut d, SPACE, PLAIN), NONE, "nor begin it again, back on top");
    up(&mut d, SPACE);

    assert_eq!(down(&mut d, SPACE, PLAIN), ["begin"]);
    let out = d.input(Input::Key { key: Key::Tab, mods: CMD }).1;
    assert_eq!(phases(&out), ["end"], "the window switcher");
}

#[test]
fn a_held_action_ends_when_something_else_has_the_keys() {
    let mut d = desk();
    let w = window(&mut d);
    let dialog = json!([
        {"op": "create", "id": 9, "type": "dialog", "props": {"w": 200, "h": 100}},
        {"op": "insert", "parent": 1, "child": 9, "index": 3},
    ]);
    down(&mut d, SPACE, PLAIN);
    let out = d.call(request(9, "commit", json!({"window": w, "ops": dialog}), false));
    assert_eq!(phases(&out), ["end"], "a dialog");
    up(&mut d, SPACE);
    commit(&mut d, 9, w, json!([{"op": "set", "id": 9, "props": {"hidden": true}}]));
    d.relayout();

    assert_eq!(down(&mut d, SPACE, PLAIN), ["begin"]);
    let field = global(&d, w, 4);
    let at = center(&mut d, field);
    assert_eq!(phases(&press_at(&mut d, at)), ["end"], "a text field, where Space is typing");
    d.input(Input::Key { key: SPACE, mods: PLAIN });
    assert_eq!(d.text_value(field), "", "but its repeats aren't");
    up(&mut d, SPACE);
    d.set_focus(None);

    down(&mut d, SPACE, PLAIN);
    d.sleep();
    assert_eq!(phases(&d.take_outs()), ["end"], "the screen asleep");
    d.input(Input::KeyUp { key: SPACE });
    assert!(d.asleep(), "letting go doesn't wake it");
}

#[test]
fn a_held_action_ends_when_its_app_stops_doing_it() {
    let mut d = desk();
    let w = window(&mut d);
    down(&mut d, SPACE, PLAIN);
    let off = json!([{"id": "notes.pan", "held": true, "enabled": false}]);
    assert_eq!(phases(&declare(&mut d, w, off)), ["end"]);
    up(&mut d, SPACE);
    assert_eq!(down(&mut d, SPACE, PLAIN), NONE);
}

#[test]
fn a_held_chord_ends_with_its_modifier_and_two_keys_hold_it_until_both_are_up() {
    let mut d = desk();
    window(&mut d);
    d.input(Input::Modifiers(CMD));
    assert_eq!(down(&mut d, Key::Char('j'), CMD), ["begin"]);
    assert_eq!(phases(&d.input(Input::Modifiers(PLAIN)).1), ["end"]);
    up(&mut d, Key::Char('j'));
    let shift = Mods { shift: true, ..PLAIN };
    d.input(Input::Modifiers(shift));
    assert_eq!(down(&mut d, Key::Char('K'), shift), ["begin"]);
    assert_eq!(phases(&d.input(Input::Modifiers(PLAIN)).1), ["end"]);
    up(&mut d, Key::Char('K'));

    assert_eq!(down(&mut d, SPACE, PLAIN), ["begin"]);
    assert_eq!(down(&mut d, Key::Char('h'), PLAIN), NONE, "it's held already");
    assert_eq!(up(&mut d, SPACE), NONE, "and still is");
    assert_eq!(up(&mut d, Key::Char('h')), ["end"]);
}

#[test]
fn space_still_types_in_a_field_and_presses_a_button() {
    let mut d = desk();
    let w = window(&mut d);
    let (field, button) = (global(&d, w, 4), global(&d, w, 5));
    d.set_focus(Some(field));
    assert_eq!(down(&mut d, SPACE, PLAIN), NONE);
    assert_eq!(d.text_value(field), " ");
    up(&mut d, SPACE);
    commit(&mut d, 9, w, json!([{"op": "listen", "id": 5, "events": ["click"]}]));
    d.set_focus(Some(button));
    let out = d.input(Input::Key { key: SPACE, mods: PLAIN }).1;
    assert_eq!(events(&out), [(5, "click".to_owned(), Value::Null)]);
}

#[test]
fn only_a_key_holds_an_action_and_only_an_apps_own() {
    let mut d = desk();
    let w = window(&mut d);
    let (done, _, out) = d.do_action(&"notes.pan".parse().unwrap(), None);
    assert_eq!((done.by, out.len()), (protocol::scene::ActionBy::None, 0), "a script would never let go");
    let out = declare(&mut d, w, json!([{"id": "print", "held": true}]));
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Err(_), .. })), "{out:?}");
}

#[test]
fn holding_the_hand_tool_drags_the_canvas_and_leaves_whats_on_it() {
    let mut d = desk();
    let w = window(&mut d);
    let c = global(&d, w, 2);
    let r = d.scene.screen_rects()[&c].0;
    let on_box = (r.x + 110.0, r.y + 60.0);
    click(&mut d, (r.x + 300.0, r.y + 120.0));
    assert_eq!(d.focus, Some(c));
    assert_eq!(down(&mut d, SPACE, PLAIN), ["begin"], "with the canvas focused");
    hand(&mut d, w, true);
    move_to(&mut d, on_box);
    assert_eq!(d.cursor_shape(), Shape::Hand);
    press_at(&mut d, on_box);
    let out = move_to(&mut d, (on_box.0 + 30.0, on_box.1 - 10.0));
    assert_eq!(views(&out), [json!({"x": -30.0, "y": 10.0, "zoom": 1.0})]);
    assert!(d.scene.selected_objects(c).is_empty(), "the press didn't select it");
    // Letting go of Space ends the pan, though the button's still down.
    assert_eq!(up(&mut d, SPACE), ["end"]);
    hand(&mut d, w, false);
    assert_eq!(d.holding(), None);
    assert!(views(&move_to(&mut d, on_box)).is_empty());
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), []);
    // And a drag moves the box again.
    let at = (on_box.0 + 30.0, on_box.1 - 10.0);
    press_at(&mut d, at);
    move_to(&mut d, (at.0 + 40.0, at.1));
    let out = d.input(Input::Button { pressed: false }).1;
    assert!(events(&out).iter().any(|(_, e, _)| e == "edit"), "{out:?}");
}

#[test]
fn a_pan_ends_cleanly_when_its_window_loses_the_focus_mid_hold() {
    let mut d = desk();
    let w = window(&mut d);
    let c = global(&d, w, 2);
    let r = d.scene.screen_rects()[&c].0;
    let from = (r.x + 110.0, r.y + 60.0);
    down(&mut d, SPACE, PLAIN);
    hand(&mut d, w, true);
    press_at(&mut d, from);
    assert_eq!(views(&move_to(&mut d, (from.0 + 10.0, from.1))).len(), 1);
    let out = d.call(request(20, "open_window", json!({"title": "Over", "width": 90, "height": 60}), true));
    assert_eq!(phases(&out), ["end"]);
    // At once, before the app has answered.
    assert_eq!(d.holding(), None);
    assert!(views(&move_to(&mut d, (from.0 + 50.0, from.1 + 50.0))).is_empty());
    hand(&mut d, w, false);
    d.input(Input::Button { pressed: false });
    assert_eq!(up(&mut d, SPACE), NONE, "it ended already");
    let v = d.scene.node(c).unwrap().props["_view"].clone();
    assert_eq!(v, json!({"x": -10.0, "y": 0.0, "zoom": 1.0}), "and stays where it got to");
}
