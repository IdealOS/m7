//! Keymap profiles: which keys ask for what, switching, and Settings' requests.

use super::*;
use protocol::bus::code;
use protocol::keymap::Profile;
use protocol::scene::SETTINGS_APP;

const CMD: Mods = Mods { ctrl: false, alt: false, shift: false, logo: true };
const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false, logo: false };

fn settings() -> Option<Sender> {
    Some(Sender::App { app: SETTINGS_APP.into(), conn: 4 })
}

fn ask(d: &mut Desktop, id: u64, from: Option<Sender>, method: &str, params: Value) -> Vec<Out> {
    d.call(Call::Request { id, from, method: method.into(), params, stream: method == "open_window" })
}

/// A window of Settings' own, on top: its id.
fn settings_window(d: &mut Desktop) -> u64 {
    let out = ask(d, 4, settings(), "open_window", json!({"title": "Settings", "width": 400, "height": 300}));
    let Some(Out::Part { data, .. }) = out.first() else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    d.scene.end_window_animation(d.apps.frame_of(window).unwrap());
    window
}

fn press(d: &mut Desktop, key: Key, mods: Mods) -> Vec<Out> {
    d.input(Input::Key { key, mods }).1
}

/// What request `id` was answered with, if it was.
fn answer(out: &[Out], id: u64) -> Option<Value> {
    out.iter().find_map(|o| match o {
        Out::Respond { id: i, result: Ok(v) } if *i == id => Some(v.clone()),
        _ => None,
    })
}

fn mine(keys: Value) -> Profile {
    Profile::read("Mine", &json!({"keys": keys})).0
}

/// The requests sent to db: each method and its params.
fn saved(out: &[Out]) -> Vec<(String, Value)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { to, method, params, .. } if to == "db" => Some((method.clone(), params.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn the_profile_in_use_says_which_keys_ask_for_what() {
    let mut d = desk();
    open(&mut d, 7, json!([{"op": "set", "id": 1, "props": {"actions": [{"id": "find"}, {"id": "print"}]}}]));
    let did = |out: Vec<Out>| events(&out).into_iter().map(|(_, _, v)| v["id"].clone()).collect::<Vec<_>>();
    let own = mine(json!({"global": {"Mod+K": "find", "Mod+P": false}}));
    d.call(Call::Keymaps { chosen: None, doc: None, profiles: vec![own.clone()] });
    assert_eq!(did(press(&mut d, Key::Char('p'), CMD)), ["print"], "one that isn't in use does nothing");
    d.call(Call::Keymaps { chosen: Some("Mine".into()), doc: None, profiles: vec![own] });
    assert_eq!(did(press(&mut d, Key::Char('k'), CMD)), ["find"]);
    assert_eq!(did(press(&mut d, Key::Char('f'), CMD)), ["find"], "the usual keys still do");
    assert_eq!(did(press(&mut d, Key::Char('p'), CMD)), [] as [Value; 0], "unbound");
    // Deleted, or never there: the first shipped one.
    d.call(Call::Keymaps { chosen: Some("Mine".into()), doc: None, profiles: vec![] });
    assert_eq!(did(press(&mut d, Key::Char('p'), CMD)), ["print"]);
}

#[test]
fn switching_keymaps_is_kept_and_said_on_screen() {
    let mut d = desk();
    let next = "next-keymap".parse().unwrap();
    let (done, _, out) = d.do_action(&next, None);
    assert_eq!(done.by, protocol::scene::ActionBy::System);
    assert_eq!(
        saved(&out),
        [("create".into(), json!({"type": "Setting", "data": {"key": "input.keymap", "value": "PC-style"}}))]
    );
    assert_eq!(prop(&d, SWITCHER + 10, "text"), "PC-style Keymap");
    assert_eq!(d.mod_keys, protocol::keymap::ModKeys::PC);
    let own = mine(json!({}));
    d.call(Call::Keymaps { chosen: Some("PC-style".into()), doc: Some("s1".into()), profiles: vec![own] });
    let (_, _, out) = d.do_action(&next, None);
    assert_eq!(saved(&out), [("update".into(), json!({"id": "s1", "patch": {"value": "Mine"}}))]);
    let (_, _, out) = d.do_action(&next, None);
    assert_eq!(saved(&out)[0].1["patch"]["value"], "Default", "and round again");
    let (done, _, _) = d.do_action(&"switch-keymap:PC-style".parse().unwrap(), None);
    assert_eq!(done.by, protocol::scene::ActionBy::System);
    assert_eq!(d.mod_keys, protocol::keymap::ModKeys::PC);
    let (done, _, out) = d.do_action(&"switch-keymap:Gone".parse().unwrap(), None);
    assert_eq!((done.by, saved(&out).len()), (protocol::scene::ActionBy::None, 0));
}

#[test]
fn settings_hears_what_every_actions_keys_are_and_who_bound_them() {
    let mut d = desk();
    let mail = serde_json::from_value(json!({"Mod+R": "mail.reply", "Mod+J": "mail.junk"})).unwrap();
    d.call(Call::AppKeymaps { keymaps: vec![("org.example.mail".into(), mail)] });
    let value = json!({"mod_key": "ctrl", "keys": {
        "global": {"Mod+J": "undo", "Mod+W": false}, "app:org.example.mail": {"Mod+E": "mail.reply"}}});
    let params = json!({"name": "Mine", "value": value});
    let out = ask(&mut d, 5, settings(), "describe_keymap", params.clone());
    let all = answer(&out, 5).unwrap();
    assert_eq!((&all["mod_key"], &all["sys_key"]), (&json!("ctrl"), &json!("command")));
    assert_eq!(all["shipped"], json!(["Default", "PC-style"]));
    let keys = |id: &str, which: &str| {
        let a = all["actions"].as_array().unwrap().iter().find(|a| a["action"] == id).unwrap();
        let keys = a[which].as_array().unwrap().iter();
        keys.map(|k| format!("{} {}", k["label"].as_str().unwrap(), k["from"].as_str().unwrap()))
            .collect::<Vec<_>>()
    };
    assert_eq!(keys("undo", "keys"), ["Ctrl+J profile", "Ctrl+Z default"]);
    assert_eq!(keys("undo", "defaults"), ["Ctrl+Z default"]);
    assert_eq!(keys("close-window", "keys").len() + 1, keys("close-window", "defaults").len());
    assert_eq!(keys("mail.reply", "keys"), ["Ctrl+E profile", "Ctrl+R app"]);
    assert_eq!(keys("mail.junk", "keys"), [] as [&str; 0], "undo took its keys");
    assert_eq!(keys("switch-keymap:PC-style", "keys"), [] as [&str; 0]);
    let reply = all["actions"].as_array().unwrap().iter().find(|a| a["action"] == "mail.reply").unwrap();
    assert_eq!((&reply["app"], &reply["label"]), (&json!("org.example.mail"), &json!("Reply")));
    assert_eq!(d.mod_keys, protocol::keymap::ModKeys::MAC, "and nothing changed");
    // A shipped one is itself, whatever a setting by its name says.
    let shipped = json!({"name": "Default", "value": params["value"]});
    assert_eq!(
        answer(&ask(&mut d, 6, settings(), "describe_keymap", shipped), 6).unwrap()["mod_key"],
        "command"
    );
    let out = ask(&mut d, 7, Some(Sender::App { app: "x".into(), conn: 1 }), "describe_keymap", params);
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED));
}

#[test]
fn settings_captures_the_next_keys_which_do_nothing_else() {
    let mut d = desk();
    let other = open(&mut d, 7, json!([]));
    let window = settings_window(&mut d);
    let capture = |d: &mut Desktop, id| ask(d, id, settings(), "capture_chord", json!({"window": window}));
    assert!(capture(&mut d, 20).is_empty(), "waits for the keys");
    assert_eq!(answer(&press(&mut d, Key::Enter, Mods::default()), 20), None, "a key alone is typing");
    let out = press(&mut d, Key::Char('w'), CMD);
    assert_eq!(answer(&out, 20), Some(json!({"chord": "Mod+W"})));
    assert!(d.apps.frame_of(window).is_some() && out.len() == 1, "and it isn't asked to close: {out:?}");
    capture(&mut d, 21);
    assert_eq!(answer(&press(&mut d, Key::Char('w'), CTRL), 21), Some(json!({"chord": "Sys+W"})));
    // Escape and a click give up, and so does asking again.
    capture(&mut d, 22);
    assert_eq!(answer(&press(&mut d, Key::Escape, Mods::default()), 22), Some(json!({})));
    capture(&mut d, 23);
    assert_eq!(answer(&capture(&mut d, 24), 23), Some(json!({})));
    assert_eq!(answer(&d.input(Input::Button { pressed: true }).1, 24), Some(json!({})));
    d.input(Input::Button { pressed: false });
    // With another window on top, the keys are that one's.
    capture(&mut d, 25);
    d.bring_forward(d.apps.frame_of(other).unwrap());
    let out = press(&mut d, Key::Char('/'), CMD);
    assert_eq!(answer(&out, 25), Some(json!({})));
    assert!(d.shortcuts_shown(), "and did what they do");
    let theirs = ask(&mut d, 26, settings(), "capture_chord", json!({"window": other}));
    assert!(matches!(&theirs[..], [Out::Respond { result: Err(_), .. }]), "not its window: {theirs:?}");
}

#[test]
fn the_keys_that_leave_a_keymap_come_back_to_it() {
    let mut d = desk();
    let value = json!({"keys": {"global": {"Mod+Alt+K": "next-keymap", "Mod+Alt+J": "undo"}}});
    let own = Profile::read("Mine", &value).0;
    d.call(Call::Keymaps { chosen: Some("Mine".into()), doc: Some("k".into()), profiles: vec![own] });
    let keys = Mods { alt: true, ..CMD };
    let mut seen = Vec::new();
    for _ in 0..4 {
        press(&mut d, Key::Char('k'), keys);
        seen.push(prop(&d, SWITCHER + 10, "text"));
    }
    // The same keys in each, though Command is Mod in some and Sys in PC-style.
    assert_eq!(seen, ["Default Keymap", "PC-style Keymap", "Mine Keymap", "Default Keymap"]);
    let others = d.keymap.0.values().flat_map(|b| &b.0);
    assert!(!others.into_iter().any(|(k, a)| k.alt && *a == "undo".parse().ok()), "only those keys");
}
