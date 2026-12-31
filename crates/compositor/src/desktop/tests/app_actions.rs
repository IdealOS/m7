//! Actions an app declares (`actions` on its window or a dialog): asked for by a
//! key, its menus and the Edit menu, and shown with their keys.

use super::*;

/// A window with a text field (2) and a focusable group (3), whose app does
/// `actions`.
fn window(d: &mut Desktop, actions: Value) -> u64 {
    open(
        d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "text_field", "props": {"w": 200}},
            {"op": "create", "id": 3, "type": "group", "props": {"w": 100, "h": 100, "y": 60, "focusable": true}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "set", "id": 1, "props": {"actions": actions}},
        ]),
    )
}

fn press(d: &mut Desktop, c: char, mods: Mods) -> Vec<(NodeId, String, Value)> {
    events(&d.input(Input::Key { key: Key::Char(c), mods }).1)
}

const CMD: Mods = Mods { ctrl: false, alt: false, shift: false, logo: true };
const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false, logo: false };

fn did(node: NodeId, id: &str) -> Vec<(NodeId, String, Value)> {
    vec![(node, "action".to_owned(), json!({"id": id}))]
}

/// The shown menu's labels and the keys beside them.
fn shown_keys(d: &Desktop, menu: NodeId) -> Vec<(String, String)> {
    let text = |id| d.scene.node(id).and_then(|n| n.props.get("text")?.as_str().map(str::to_owned));
    (0..).map_while(|i| Some((text(menu + 10 + i)?, text(menu + 1_010 + i).unwrap_or_default()))).collect()
}

#[test]
fn a_key_asks_the_app_for_an_action_it_declares() {
    let mut d = desk();
    let w = window(&mut d, json!([{"id": "new-document"}, {"id": "print", "enabled": false}]));
    assert_eq!(press(&mut d, 'n', CMD), did(1, "new-document"), "with nothing focused");
    assert_eq!(press(&mut d, 'n', CTRL), did(1, "new-document"), "Ctrl does for Command");
    let field = global(&d, w, 2);
    d.set_focus(Some(field));
    assert_eq!(press(&mut d, 'n', CMD), did(1, "new-document"), "from a text field");
    assert_eq!(press(&mut d, 'n', CTRL), [], "where Ctrl-N is the next line");
    assert_eq!(press(&mut d, 'p', CMD), [], "one it can't do now");
    assert_eq!(press(&mut d, 'f', CMD), [], "one it doesn't do");
    assert_eq!(d.text_value(field), "", "and none of it was typed");
}

#[test]
fn editing_goes_to_the_focused_widget_first_and_then_to_the_app() {
    let mut d = desk();
    let w = window(&mut d, json!([{"id": "undo"}, {"id": "redo"}]));
    let (field, group) = (global(&d, w, 2), global(&d, w, 3));
    d.set_focus(Some(field));
    typed(&mut d, "hello");
    assert!(press(&mut d, 'z', CMD).iter().all(|(_, e, _)| e != "action"), "the field's own undo");
    d.set_focus(Some(group));
    assert_eq!(press(&mut d, 'z', CMD), did(1, "undo"));
    assert_eq!(press(&mut d, 'z', Mods { shift: true, ..CMD }), did(1, "redo"));
}

#[test]
fn an_open_dialog_keeps_actions_from_the_window_behind_it() {
    let mut d = desk();
    let w = window(&mut d, json!([{"id": "print"}, {"id": "new-document"}]));
    let dialog = json!([
        {"op": "create", "id": 9, "type": "dialog", "props": {"w": 200, "h": 100, "actions": [{"id": "print"}]}},
        {"op": "insert", "parent": 1, "child": 9, "index": 2},
    ]);
    commit(&mut d, 7, w, dialog);
    d.relayout();
    assert_eq!(press(&mut d, 'p', CMD), did(9, "print"), "the dialog's own");
    assert_eq!(press(&mut d, 'n', CMD), []);
    commit(&mut d, 7, w, json!([{"op": "set", "id": 9, "props": {"hidden": true}}]));
    d.relayout();
    assert_eq!(press(&mut d, 'n', CMD), did(1, "new-document"));
}

#[test]
fn an_apps_own_keys_ask_for_its_own_actions_but_never_take_the_systems() {
    let mut d = desk();
    window(&mut d, json!([{"id": "notes.archive", "label": "Archive"}, {"id": "notes.reply"}]));
    let app = d.apps.app_of_window(1).unwrap_or_default();
    let keys = |json: Value| serde_json::from_value(json).unwrap();
    let shift = Mods { shift: true, ..CMD };
    assert_eq!(press(&mut d, 'a', shift), [], "before they're known");
    let keymap =
        keys(json!({"Mod+Shift+A": "notes.archive", "Mod+R": "notes.reply", "Mod+Tab": "notes.reply"}));
    d.call(Call::AppKeymaps { keymaps: vec![(app, keymap)] });
    assert_eq!(press(&mut d, 'a', shift), did(1, "notes.archive"));
    assert_eq!(press(&mut d, 'r', CMD), did(1, "notes.reply"), "over the standard refresh");
    let out = d.input(Input::Key { key: Key::Tab, mods: CMD }).1;
    assert_eq!(events(&out), [], "Mod+Tab still switches windows");
    let other = keys(json!({"Mod+Shift+A": "notes.archive"}));
    d.call(Call::AppKeymaps { keymaps: vec![("org.example.other".into(), other)] });
    assert_eq!(press(&mut d, 'a', shift), [], "another app's keys aren't this one's");
}

#[test]
fn the_app_menu_shows_its_actions_with_their_keys_and_asks_for_them() {
    let mut d = desk();
    let w = window(
        &mut d,
        json!([{"id": "new-document", "label": "New Note"}, {"id": "print", "enabled": false}, {"id": "notes.tidy", "label": "Tidy"}]),
    );
    let items = json!([{"action": "new-document"}, {"action": "print"}, {"action": "notes.tidy"}, "Help"]);
    commit(&mut d, 7, w, json!([{"op": "set", "id": 1, "props": {"app_menu": items}}]));
    let button = d.apps.frame_buttons(w)[3];
    let at = center(&mut d, button);
    click(&mut d, at);
    let pair = |l: &str, k: &str| (l.to_owned(), k.to_owned());
    let mac = [
        pair("About", ""),
        pair("Edit", ""),
        pair("New Note", "⌘N"),
        pair("Print…", "⌘P"),
        pair("Tidy", ""),
        pair("Help", ""),
    ];
    assert_eq!(shown_keys(&d, MENU), mac);
    assert_eq!(prop(&d, MENU + 13, "color"), json!("$muted"), "Print can't be done now");
    key(&mut d, Key::Down);
    key(&mut d, Key::Right);
    assert_eq!(shown_keys(&d, SUBMENU)[0], pair("Undo", "⌘Z"));
    assert_eq!(shown_keys(&d, SUBMENU)[1], pair("Redo", "⇧⌘Z"));
    key(&mut d, Key::Escape);
    // Print is dimmed: choosing it does nothing.
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    assert_eq!(events(&key(&mut d, Key::Enter)), []);
    click(&mut d, at);
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    assert_eq!(events(&key(&mut d, Key::Enter)), did(1, "new-document"));
    // With Ctrl as Mod, the same items have a PC's keys.
    d.call(Call::Keymaps { chosen: Some("PC-style".into()), doc: None, profiles: vec![] });
    click(&mut d, at);
    assert_eq!(shown_keys(&d, MENU)[2], pair("New Note", "Ctrl+N"));
    // However wide its items are, it stays under its button.
    key(&mut d, Key::Escape);
    let long = "A label longer than most items";
    commit(&mut d, 7, w, json!([{"op": "set", "id": 1, "props": {"app_menu": [long]}}]));
    click(&mut d, at);
    d.relayout();
    let (button, menu) = (d.scene.screen_rects()[&button].0, d.menu.as_ref().unwrap().rect);
    assert!(menu.w > 180.0);
    assert_eq!(menu.x + menu.w, button.x + button.w);
}

#[test]
fn a_context_menu_item_can_be_an_action() {
    let mut d = desk();
    let w = window(&mut d, json!([{"id": "delete", "label": "Move to Trash"}]));
    let menu = json!([{"op": "set", "id": 3, "props": {"context_menu": ["Star", {"action": "delete"}]}}]);
    commit(&mut d, 7, w, menu);
    let group = global(&d, w, 3);
    let (x, y) = center(&mut d, group);
    d.input(Input::MotionTo { x, y });
    d.input(Input::Secondary { pressed: true });
    assert_eq!(shown_keys(&d, MENU)[1], ("Move to Trash".to_owned(), "⌘⌫".to_owned()));
    // The click chose a row, and the app then says what can be done to that one.
    let off = json!([{"id": "delete", "label": "Move to Trash", "enabled": false}]);
    commit(&mut d, 7, w, json!([{"op": "set", "id": 1, "props": {"actions": off}}]));
    assert_eq!(prop(&d, MENU + 11, "color"), json!("$muted"));
    let on = json!([{"id": "delete", "label": "Delete"}]);
    commit(&mut d, 7, w, json!([{"op": "set", "id": 1, "props": {"actions": on}}]));
    assert_eq!(shown_keys(&d, MENU)[1].0, "Delete");
    assert_eq!(prop(&d, MENU + 11, "color"), json!("$text"));
    key(&mut d, Key::Down);
    assert_eq!(events(&key(&mut d, Key::Enter)), did(1, "delete"));
}

#[test]
fn an_app_cant_declare_the_systems_actions() {
    let mut d = desk();
    let w = window(&mut d, json!([]));
    for bad in [
        json!([{"id": "sleep-screen"}]),
        json!([{"id": "no-such"}]),
        json!("print"),
        json!([{"id": "print", "key": "Mod+P"}]),
    ] {
        let ops = json!([{"op": "set", "id": 1, "props": {"actions": bad}}]);
        let out = d.call(request(7, "commit", json!({"window": w, "ops": ops}), false));
        assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Err(_), .. })), "{out:?}");
    }
}

#[test]
fn an_apps_key_alone_acts_only_where_the_focus_isnt_typing() {
    let mut d = desk();
    let w = window(
        &mut d,
        json!([{"id": "notes.flip", "label": "Flip"}, {"id": "notes.skip", "enabled": false}]),
    );
    let more = json!([
        {"op": "create", "id": 4, "type": "button", "props": {"label": "Go", "y": 180}},
        {"op": "create", "id": 5, "type": "slider", "props": {"w": 100, "y": 220, "min": 0, "max": 10, "value": 5}},
        {"op": "insert", "parent": 1, "child": 4, "index": 2},
        {"op": "insert", "parent": 1, "child": 5, "index": 3},
        {"op": "listen", "id": 3, "events": ["key"]},
    ]);
    commit(&mut d, 7, w, more);
    d.relayout();
    let app = d.apps.app_of_window(w).unwrap_or_default();
    let keymap = serde_json::from_value(
        json!({"K": "notes.flip", "Space": "notes.flip", "Home": "notes.flip", "J": "notes.skip"}),
    );
    d.call(Call::AppKeymaps { keymaps: vec![(app, keymap.unwrap())] });
    let plain = Mods::default();
    assert_eq!(press(&mut d, 'k', plain), did(1, "notes.flip"), "with nothing focused");
    let no_action = |heard: Vec<(NodeId, String, Value)>| heard.iter().all(|(_, e, _)| e != "action");
    assert!(no_action(press(&mut d, 'K', Mods { shift: true, ..plain })), "Shift+K is a key of its own");
    let (field, group, button, slider) =
        (global(&d, w, 2), global(&d, w, 3), global(&d, w, 4), global(&d, w, 5));
    d.set_focus(Some(group));
    assert_eq!(press(&mut d, 'k', plain), did(1, "notes.flip"), "over the group's onKey");
    let heard = press(&mut d, 'j', plain);
    assert_eq!(heard.len(), 1, "one it can't do now is the onKey's: {heard:?}");
    assert_eq!(heard[0].1, "key");
    d.set_focus(Some(field));
    assert!(no_action(press(&mut d, 'k', plain)), "typing");
    assert_eq!(d.text_value(field), "k");
    d.set_focus(Some(button));
    assert!(no_action(press(&mut d, ' ', plain)), "the button's Space");
    assert_eq!(press(&mut d, 'k', plain), did(1, "notes.flip"), "but not K");
    d.set_focus(Some(slider));
    assert!(events(&key(&mut d, Key::Home)).iter().all(|(_, e, _)| e != "action"), "the slider's Home");
    assert_eq!(press(&mut d, ' ', plain), did(1, "notes.flip"), "the slider passes Space on");
}

#[test]
fn a_list_with_nothing_to_scroll_sideways_passes_left_and_right_on() {
    // So a player's arrows work with a video chosen in the list beside it.
    let mut d = desk();
    let w = window(&mut d, json!([{"id": "notes.skip"}]));
    let list = json!([
        {"op": "create", "id": 4, "type": "vlist", "props": {
            "count": 3, "row_height": 20, "w": 100, "h": 60, "selectable": "single"}},
        {"op": "insert", "parent": 1, "child": 4, "index": 2},
    ]);
    commit(&mut d, 7, w, list);
    d.relayout();
    let app = d.apps.app_of_window(w).unwrap_or_default();
    let keymap = serde_json::from_value(json!({"Right": "notes.skip", "Down": "notes.skip"}));
    d.call(Call::AppKeymaps { keymaps: vec![(app, keymap.unwrap())] });
    let list = global(&d, w, 4);
    d.set_focus(Some(list));
    assert_eq!(events(&key(&mut d, Key::Right)), did(1, "notes.skip"));
    assert!(events(&key(&mut d, Key::Down)).iter().all(|(_, e, _)| e != "action"), "the list's own");
}

#[test]
fn escape_in_a_text_field_goes_on_to_the_app() {
    // So a table's cell being edited can go back to what it was.
    let mut d = desk();
    let w = window(&mut d, json!([]));
    commit(&mut d, 7, w, json!([{"op": "listen", "id": 2, "events": ["key"]}]));
    let field = global(&d, w, 2);
    d.set_focus(Some(field));
    press(&mut d, 'k', Mods::default());
    let heard = events(&key(&mut d, Key::Escape));
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!((heard[0].1.as_str(), &heard[0].2["key"]), ("key", &json!("Escape")));
    assert_eq!(d.text_value(field), "k", "the text is the app's to put back");
}

#[test]
fn a_menu_shows_an_apps_key_alone() {
    let mut d = desk();
    let w = window(&mut d, json!([{"id": "notes.flip", "label": "Flip"}]));
    let app = d.apps.app_of_window(w).unwrap_or_default();
    let keymap = serde_json::from_value(json!({"Space": "notes.flip"})).unwrap();
    d.call(Call::AppKeymaps { keymaps: vec![(app, keymap)] });
    assert_eq!(d.keys_of(&"notes.flip".parse().unwrap()).as_deref(), Some("Space"));
    d.set_focus(Some(global(&d, w, 2)));
    assert_eq!(d.keys_of(&"notes.flip".parse().unwrap()), None, "not while a field takes typing");
}
