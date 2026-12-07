//! Terminals in windows: attaching ptyd screens, sizing them and typing into them.

use super::*;
use crate::demo;
use crate::input::{Input, Key, Mods};
use serde_json::json;

fn desk() -> Desktop {
    let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
    d.scene.apply_all(demo::build(1280.0, 800.0, 0));
    d.set_screen(1280.0, 800.0);
    d
}

fn app() -> Option<Sender> {
    Some(Sender::App { app: "org.example.terminal".into(), conn: 3 })
}

fn call(d: &mut Desktop, id: u64, method: &str, params: Value, stream: bool) -> Vec<Out> {
    d.call(Call::Request { id, from: app(), method: method.into(), params, stream })
}

fn writes(out: &[Out]) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { to, method, params, .. } if to == "pty" && method == "write" => {
                Some(params.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_terminal_in_an_app_run_as_a_tool_attaches_as_its_connection() {
    let mut d = desk();
    let request = |d: &mut Desktop, id, method: &str, params| {
        d.call(Call::Request {
            id,
            from: Some(Sender::Conn(9)),
            method: method.into(),
            params,
            stream: id == 1,
        })
    };
    let out = request(&mut d, 1, "open_window", json!({"title": "Terminal", "width": 500, "height": 320}));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "terminal", "props": {"pty": "7", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = request(&mut d, 2, "commit", json!({"window": window, "ops": ops}));
    let attach = out.iter().find_map(|o| match o {
        Out::Attach { params, .. } => Some(params.clone()),
        _ => None,
    });
    assert_eq!(attach, Some(json!({"id": "7", "as": "conn:9"})), "ptyd knows the session's owner so");
    let resize = out.iter().find_map(|o| match o {
        Out::Request { method, params, .. } if method == "resize" => Some(params["as"].clone()),
        _ => None,
    });
    assert_eq!(resize, Some(json!("conn:9")));
}

#[test]
fn screenshots_are_for_tools_and_need_a_descriptor_and_a_real_app() {
    let mut d = desk();
    let shot = |d: &mut Desktop, from: Option<Sender>, params: Value, fd: bool| {
        let fd = fd.then(|| std::fs::File::open("/dev/null").unwrap().into());
        let out = d.call(Call::Screenshot { id: 9, from, params, fd });
        match &out[..] {
            [Out::Respond { result: Err(e), .. }] => e.code.clone(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(shot(&mut d, app(), json!({}), true), "permission_denied", "not apps");
    assert_eq!(shot(&mut d, Some(Sender::Conn(4)), json!({}), false), "bad_request", "no descriptor");
    assert_eq!(shot(&mut d, Some(Sender::Conn(4)), json!({"app": 3}), true), "bad_request");
    let missing = json!({"app": "org.example.none"});
    assert_eq!(shot(&mut d, Some(Sender::Service("perm".into())), missing, true), "not_found");
}

#[test]
fn a_terminal_attaches_as_its_app_draws_frames_and_types() {
    let mut d = desk();
    let out = call(&mut d, 1, "open_window", json!({"title": "Terminal", "width": 500, "height": 320}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 2, "type": "terminal", "props": {"pty": "7", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
    let node = out
        .iter()
        .find_map(|o| match o {
            Out::Attach { node, params } => {
                assert_eq!(params, &json!({"id": "7", "as": "org.example.terminal"}));
                Some(*node)
            }
            _ => None,
        })
        .expect("attaches");
    // Laying out the commit tells ptyd the size that fits, as the app.
    let resize = out.iter().find_map(|o| match o {
        Out::Request { method, params, .. } if method == "resize" => Some(params.clone()),
        _ => None,
    });
    let resize = resize.expect("a resize");
    assert_eq!(resize["as"], "org.example.terminal");
    assert!(resize["cols"].as_u64().unwrap() > 20 && resize["rows"].as_u64().unwrap() > 5, "{resize}");

    // A frame becomes the node's lines; the cursor shows.
    let frame = json!({"cols": 40, "rows": 3, "lines": [[0, [{"text": "$ ls"}]], [1, [{"text": "a", "fg": "#cd3131"}]]], "cursor": [0, 4]});
    d.call(Call::Screen { node, frame });
    let p = &d.scene.node(node).unwrap().props;
    assert_eq!(p["_lines"][0][0]["text"], "$ ls");
    assert_eq!(p["_cursor"], json!([0, 4]));
    let list = d.draw_list();
    let texts: Vec<_> = list.layers.iter().flat_map(|l| &l.texts).filter(|t| t.node == node).collect();
    assert!(
        texts.iter().all(|t| t.font.families.iter().any(|f| f == "monospace")),
        "drawn in the monospace family"
    );
    assert!(texts.iter().any(|t| t.text == "$ ls") && texts.iter().any(|t| t.text == "a"));

    // Clicking focuses it; keys go to the shell (Tab and Escape too), as bytes.
    let (r, _) = d.scene.screen_rects()[&node];
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 20.0 });
    d.input(Input::Button { pressed: true });
    d.input(Input::Button { pressed: false });
    let key = |d: &mut Desktop, key, mods| d.input(Input::Key { key, mods }).1;
    let mut sent = Vec::new();
    for (k, m) in [
        (Key::Char('l'), Mods::default()),
        (Key::Tab, Mods::default()),
        (Key::Char('c'), Mods { ctrl: true, ..Mods::default() }),
        (Key::Escape, Mods::default()),
    ] {
        sent.extend(writes(&key(&mut d, k, m)));
    }
    let data: Vec<&str> = sent.iter().map(|w| w["data"].as_str().unwrap()).collect();
    assert_eq!(data, ["l", "\t", "\x03", "\x1b"]);
    assert!(sent.iter().all(|w| w["as"] == "org.example.terminal" && w["id"] == "7"));
    // Pasting sends the clipboard.
    d.clipboard.text = "echo hi\n".into();
    let out = key(&mut d, Key::Char('V'), Mods { ctrl: true, shift: true, ..Mods::default() });
    assert_eq!(writes(&out)[0]["data"], "echo hi\r");

    // When the node goes, so does the attachment.
    let ops = json!([{"op": "destroy", "id": 2}]);
    let out = call(&mut d, 3, "commit", json!({"window": window, "ops": ops}), false);
    assert!(out.contains(&Out::Detach { node }), "{out:?}");
}
