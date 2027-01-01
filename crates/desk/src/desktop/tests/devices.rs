//! Keyboards with their own profile, and macro pads.

use super::*;
use protocol::bus::code;
use protocol::keymap::ModKeys;
use protocol::pad::DeviceKeys;
use protocol::scene::{ActionBy, ActionDone, SETTINGS_APP};

const PAD: &str = "feed:6060:1";
const KEYBOARD: &str = "046d:c52b@usb-1.2";

fn set(d: &mut Desktop, keys: Value) {
    let keys = keys.as_object().unwrap().iter();
    let keys = keys.map(|(id, v)| (id.clone(), DeviceKeys::read(v).0)).collect();
    d.call(Call::DeviceKeys { keys });
}

fn plug_in(d: &mut Desktop) -> Vec<Out> {
    let device = |number, id: &str, name: &str| Connected { number, id: id.into(), name: name.into() };
    d.set_devices(vec![
        device(0, KEYBOARD, "Keyboard"),
        device(1, PAD, "Pad"),
        device(2, PAD, "Pad Consumer Control"),
    ])
}

fn pad() -> Value {
    json!({PAD: {"name": "Pad", "pad": {
        "Base": {"global": {"183": "undo", "184": ["copy", "find"], "185": "switch-layer:Video", "186": "switch-layer:Gone"}},
        "Video": {"global": {"183": "next-workspace", "185": "switch-layer:Base"}},
    }}})
}

fn button(d: &mut Desktop, code: u32) -> Vec<Out> {
    d.input(Input::PadButton { device: 1, code }).1
}

fn did(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "action").map(|(_, _, v)| v["id"].clone()).collect()
}

#[test]
fn a_pads_buttons_ask_for_actions_by_layer() {
    let mut d = desk();
    let actions = json!([{"id": "undo"}, {"id": "copy"}, {"id": "find"}]);
    open(&mut d, 7, json!([{"op": "set", "id": 1, "props": {"actions": actions}}]));
    plug_in(&mut d);
    assert_eq!(d.pads(), [] as [u32; 0], "until the user says it's one");
    set(&mut d, pad());
    assert_eq!(d.pads(), [1, 2], "all of its parts");
    assert_eq!(did(&button(&mut d, 183)), ["undo"]);
    assert_eq!(did(&button(&mut d, 184)), ["copy", "find"], "a sequence, in order");
    assert_eq!(did(&button(&mut d, 190)), [] as [Value; 0]);
    button(&mut d, 186);
    assert_eq!(did(&button(&mut d, 183)), ["undo"], "there's no such layer");
    button(&mut d, 185);
    assert_eq!(prop(&d, SWITCHER + 10, "text"), "Pad: Video");
    let before = d.workspace;
    assert_eq!(did(&button(&mut d, 183)), [] as [Value; 0]);
    assert_eq!(d.workspace, before + 1, "the system's actions too");
    // The layer goes away with the map it was in.
    set(&mut d, json!({PAD: {"pad": {"Base": {"global": {"183": "undo"}}}}}));
    d.switch_workspace(before);
    assert_eq!(did(&button(&mut d, 183)), ["undo"]);
}

#[test]
fn a_button_does_what_the_app_on_top_has_it_for() {
    let mut d = desk();
    let out = d.call(Call::Request {
        id: 8,
        from: Some(Sender::App { app: "org.example.photos".into(), conn: 3 }),
        method: "open_window".into(),
        params: json!({"title": "Photos", "width": 300, "height": 200}),
        stream: true,
    });
    assert!(matches!(&out[..], [Out::Part { .. }]), "{out:?}");
    let there = json!({"pad": {"Base": {
        "global": {"183": "next-workspace"}, "app:org.example.photos": {"183": "maximize-window"}}}});
    plug_in(&mut d);
    set(&mut d, json!({PAD: there}));
    let before = d.workspace;
    button(&mut d, 183);
    assert_eq!(d.workspace, before);
    let other = open(&mut d, 7, json!([]));
    d.bring_forward(d.apps.frame_of(other).unwrap());
    button(&mut d, 183);
    assert_eq!(d.workspace, before + 1);
}

#[test]
fn a_keyboard_may_have_a_profile_of_its_own() {
    let mut d = desk();
    plug_in(&mut d);
    set(&mut d, json!({KEYBOARD: {"profile": "PC-style"}}));
    assert_eq!(d.mod_keys, ModKeys::MAC);
    d.input(Input::Keyboard { device: 0 });
    assert_eq!(d.mod_keys, ModKeys::PC, "as it's typed on");
    d.input(Input::Keyboard { device: 2 });
    assert_eq!(d.mod_keys, ModKeys::MAC, "and the others have the one in use");
    d.input(Input::Keyboard { device: 0 });
    set(&mut d, json!({KEYBOARD: {"profile": "Gone"}}));
    assert_eq!(d.mod_keys, ModKeys::MAC, "a profile that's gone is none");
}

#[test]
fn settings_hears_of_devices_and_of_buttons_while_its_on_top() {
    let mut d = desk();
    let other = open(&mut d, 7, json!([]));
    let settings = || Some(Sender::App { app: SETTINGS_APP.into(), conn: 4 });
    let ask = |d: &mut Desktop, id, from, method: &str, params| {
        d.call(Call::Request { id, from, method: method.into(), params, stream: true })
    };
    let out =
        ask(&mut d, 4, settings(), "open_window", json!({"title": "Settings", "width": 300, "height": 200}));
    let Some(Out::Part { data, .. }) = out.first() else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let parts = |out: &[Out]| {
        let mine = out.iter().filter_map(|o| match o {
            Out::Part { id: 30, data } => Some(data.clone()),
            _ => None,
        });
        mine.collect::<Vec<_>>()
    };
    let out = ask(&mut d, 30, settings(), "watch_devices", json!({"window": window}));
    assert_eq!(parts(&out), [json!({"kind": "devices", "devices": []})]);
    let devices = json!([{"id": KEYBOARD, "name": "Keyboard"}, {"id": PAD, "name": "Pad"}]);
    let out = plug_in(&mut d);
    assert_eq!(parts(&out), [json!({"kind": "devices", "devices": devices})], "a device's parts are one");
    set(&mut d, pad());
    let before = d.workspace;
    let out = button(&mut d, 185);
    assert_eq!(parts(&out), [json!({"kind": "pressed", "device": PAD, "button": 185})]);
    button(&mut d, 183);
    assert_eq!(d.workspace, before, "shown, not done");
    d.bring_forward(d.apps.frame_of(other).unwrap());
    assert!(parts(&button(&mut d, 185)).is_empty(), "with another window on top it's done");
    button(&mut d, 183);
    assert_eq!(d.workspace, before + 1);
    d.call(Call::Cancel { id: 30 });
    assert!(parts(&plug_in(&mut d)).is_empty());
    let out = ask(
        &mut d,
        31,
        Some(Sender::App { app: "x".into(), conn: 1 }),
        "watch_devices",
        json!({"window": 1}),
    );
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED));
}

#[test]
fn a_script_presses_a_pads_buttons_without_the_pad() {
    let mut d = desk();
    d.injected_input = true;
    open(&mut d, 7, json!([{"op": "set", "id": 1, "props": {"actions": [{"id": "copy"}]}}]));
    set(&mut d, pad());
    let params = json!({"events": [{"kind": "pad_button", "device": PAD, "button": 184}]});
    let out = d.call(Call::Request {
        id: 40,
        from: Some(Sender::Conn(9)),
        method: "inspect_input".into(),
        params,
        stream: false,
    });
    let answer = out.iter().find_map(|o| match o {
        Out::Respond { id: 40, result } => Some(result.clone().unwrap()),
        _ => None,
    });
    let done = |action: &str, by| ActionDone { action: action.into(), by, close: None };
    assert_eq!(
        answer.unwrap()["actions"],
        json!([done("copy", ActionBy::App), done("find", ActionBy::None)])
    );
}
