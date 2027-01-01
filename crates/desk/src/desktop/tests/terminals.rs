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

/// A window with a terminal attached to pty session 7, showing `rows`;
/// returns the node.
fn terminal_showing(d: &mut Desktop, rows: &[&str]) -> NodeId {
    let out = call(d, 1, "open_window", json!({"title": "Terminal", "width": 500, "height": 320}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 2, "type": "terminal", "props": {"pty": "7", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = call(d, 2, "commit", json!({"window": window, "ops": ops}), false);
    let node =
        out.iter().find_map(|o| if let Out::Attach { node, .. } = o { Some(*node) } else { None }).unwrap();
    let lines: Vec<Value> = rows.iter().enumerate().map(|(i, r)| json!([i, [{"text": r}]])).collect();
    d.call(Call::Screen { node, frame: json!({"cols": 40, "rows": rows.len(), "lines": lines}) });
    d.relayout();
    node
}

/// Where cell (`row`, `col`) of terminal `node` starts on screen, a little in.
fn cell_point(d: &Desktop, node: NodeId, row: f32, col: f32) -> (f32, f32) {
    let (r, _) = d.scene.screen_rects()[&node];
    let cell = d.scene.node(node).unwrap().props["_cell"].clone();
    let (cw, ch) = (cell[0].as_f64().unwrap() as f32, cell[1].as_f64().unwrap() as f32);
    (r.x + crate::terminal::PAD + col * cw + 1.0, r.y + crate::terminal::PAD + row * ch + ch / 2.0)
}

fn press_drag(d: &mut Desktop, from: (f32, f32), to: (f32, f32)) {
    d.input(Input::MotionTo { x: from.0, y: from.1 });
    d.input(Input::Button { pressed: true });
    d.input(Input::MotionTo { x: (from.0 + to.0) / 2.0, y: (from.1 + to.1) / 2.0 });
    d.input(Input::MotionTo { x: to.0, y: to.1 });
    d.input(Input::Button { pressed: false });
}

fn clicked(d: &mut Desktop, at: (f32, f32)) {
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.input(Input::Button { pressed: true });
    d.input(Input::Button { pressed: false });
}

#[test]
fn dragging_over_a_terminal_selects_cells_and_command_c_copies_them() {
    let mut d = desk();
    let node = terminal_showing(&mut d, &["$ ls -l", "total 8", "a.txt  b.txt"]);
    // From "ls" on the first row to the end of "a.txt" on the third.
    let (from, to) = (cell_point(&d, node, 0.0, 2.0), cell_point(&d, node, 2.0, 5.0));
    press_drag(&mut d, from, to);
    assert_eq!(d.focus, Some(node));
    assert_eq!(d.scene.node(node).unwrap().props["_sel"], json!([0, 2, 2, 5]));
    let cmd = Mods { logo: true, ..Mods::default() };
    let out = d.input(Input::Key { key: Key::Char('c'), mods: cmd }).1;
    assert!(writes(&out).is_empty(), "the shell hears nothing");
    assert_eq!(d.clipboard.text, "ls -l\ntotal 8\na.txt");
    // The selection is drawn behind the cells: one box a row.
    let (r, _) = d.scene.screen_rects()[&node];
    let list = d.draw_list();
    let boxes = list
        .layers
        .iter()
        .flat_map(|l| &l.quads)
        .filter(|q| {
            q.rect.y > r.y
                && q.rect.y < r.y + 70.0
                && q.rect.x >= r.x
                && q.rect.h > 10.0
                && q.rect.w < r.w - 4.0
        })
        .count();
    assert!(boxes >= 3, "{boxes}");
    // Ctrl+Shift+C copies too; Ctrl+C alone is still the shell's interrupt.
    d.clipboard.text.clear();
    let ctrl_shift = Mods { ctrl: true, shift: true, ..Mods::default() };
    d.input(Input::Key { key: Key::Char('C'), mods: ctrl_shift });
    assert_eq!(d.clipboard.text, "ls -l\ntotal 8\na.txt");
    let out = d.input(Input::Key { key: Key::Char('c'), mods: Mods { ctrl: true, ..Mods::default() } }).1;
    assert_eq!(writes(&out)[0]["data"], "\x03");
    // Typing dropped the selection.
    assert_eq!(d.scene.node(node).unwrap().props["_sel"], Value::Null);
    d.clipboard.text.clear();
    d.input(Input::Key { key: Key::Char('c'), mods: cmd });
    assert_eq!(d.clipboard.text, "", "nothing selected, nothing copied");
}

#[test]
fn a_double_click_selects_a_word_a_triple_click_a_row_and_command_a_the_screen() {
    let mut d = desk();
    let node = terminal_showing(&mut d, &["$ cat notes.txt", "hello"]);
    let cmd = Mods { logo: true, ..Mods::default() };
    let at = cell_point(&d, node, 0.0, 8.0);
    clicked(&mut d, at);
    clicked(&mut d, at);
    d.input(Input::Key { key: Key::Char('c'), mods: cmd });
    assert_eq!(d.clipboard.text, "notes.txt");
    clicked(&mut d, at);
    d.input(Input::Key { key: Key::Char('c'), mods: cmd });
    assert_eq!(d.clipboard.text, "$ cat notes.txt");
    d.input(Input::Key { key: Key::Char('a'), mods: cmd });
    d.input(Input::Key { key: Key::Char('c'), mods: cmd });
    assert_eq!(d.clipboard.text, "$ cat notes.txt\nhello");
}

#[test]
fn the_shell_writing_over_a_selection_drops_it() {
    let mut d = desk();
    let node = terminal_showing(&mut d, &["one", "two"]);
    let (from, to) = (cell_point(&d, node, 0.0, 0.0), cell_point(&d, node, 0.0, 3.0));
    press_drag(&mut d, from, to);
    assert_eq!(d.scene.node(node).unwrap().props["_sel"], json!([0, 0, 0, 3]));
    d.call(Call::Screen { node, frame: json!({"cols": 40, "rows": 2, "lines": [[1, [{"text": "three"}]]]}) });
    assert_eq!(d.scene.node(node).unwrap().props["_sel"], json!([0, 0, 0, 3]), "written elsewhere: kept");
    d.call(Call::Screen { node, frame: json!({"cols": 40, "rows": 2, "lines": [[0, [{"text": "new"}]]]}) });
    assert_eq!(d.scene.node(node).unwrap().props["_sel"], Value::Null);
}

/// Ctrl and a letter is the shell's even where Ctrl is Mod; Ctrl-Shift-C and -V
/// are the clipboard's whichever Mod is, and the system keeps its chords.
#[test]
fn the_shell_keeps_ctrl_letters_when_ctrl_is_mod() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "terminal", "props": {"pty": "s1", "cols": 20, "rows": 5}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    let term = global(&d, w, 2);
    d.call(Call::Keymaps { chosen: Some("PC-style".into()), doc: None, profiles: vec![] });
    d.set_focus(Some(term));
    let written = |out: &[Out]| {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { method, params, .. } if method == "write" => {
                    params["data"].as_str().map(str::to_owned)
                }
                _ => None,
            })
            .collect::<String>()
    };
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    let mut press = |key, mods| written(&d.input(Input::Key { key, mods }).1);
    assert_eq!(press(Key::Char('c'), ctrl), "\u{3}");
    assert_eq!(press(Key::Char('w'), ctrl), "\u{17}");
    assert_eq!(press(Key::Tab, Mods::default()), "\t");
    assert_eq!(press(Key::Escape, Mods::default()), "\u{1b}");
    d.clipboard = protocol::Clipboard::text("ls".into());
    let out = d.input(Input::Key { key: Key::Char('V'), mods: Mods { shift: true, ..ctrl } }).1;
    assert!(written(&out).contains("ls"), "{out:?}");
    let ctrl_super_left = Input::Key { key: Key::Left, mods: Mods { logo: true, ..ctrl } };
    assert_eq!(written(&d.input(ctrl_super_left).1), "");
    assert_eq!(d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap().x, 0.0, "tiled");
}

#[test]
fn a_screenshot_is_what_the_display_showed_where_the_backend_reads_it_back() {
    let mut d = desk();
    let path = std::env::temp_dir().join(format!("shot-{}.png", std::process::id()));
    let ask = |d: &mut Desktop, id, params| {
        let fd = Some(std::fs::File::create(&path).unwrap().into());
        d.call(Call::Screenshot { id, from: Some(Sender::Conn(4)), params, fd })
    };
    d.set_captures(true);
    assert!(ask(&mut d, 1, json!({})).is_empty(), "answered once it's read back");
    let mut shots = d.take_shots();
    assert_eq!(shots.len(), 1);
    assert!(d.take_shots().is_empty(), "each is taken once");
    // A display of two by one pixels, one of them red.
    let shown = crate::headless::Image { width: 2, height: 1, pixels: vec![255, 0, 0, 255, 0, 0, 0, 255] };
    d.finish_shot(shots.remove(0), Some(shown));
    let out = d.take_outs();
    let Ok([Out::Screenshot { id: 1, job }]) = <[Out; 1]>::try_from(out) else { panic!("written elsewhere") };
    assert!(std::fs::read(&path).unwrap().is_empty(), "not on this thread");
    assert_eq!(job.run().unwrap(), json!({"width": 2, "height": 1, "captured": true}));
    assert!(std::fs::read(&path).unwrap().starts_with(b"\x89PNG"));
    // Asked for drawn, it needs no backend.
    ask(&mut d, 2, json!({"drawn": true}));
    assert!(d.take_shots().is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_screenshot_drawn_offscreen_has_the_text_weight() {
    let mut d = desk();
    let path = std::env::temp_dir().join(format!("shot-weight-{}.png", std::process::id()));
    let mut shot = |weight: f32| {
        d.set_text_weight(weight);
        let fd = Some(std::fs::File::create(&path).unwrap().into());
        let out = d.call(Call::Screenshot {
            id: 1,
            from: Some(Sender::Conn(4)),
            params: json!({"drawn": true}),
            fd,
        });
        let job =
            out.into_iter().find_map(|o| if let Out::Screenshot { job, .. } = o { Some(job) } else { None });
        job?.run().unwrap();
        Some(std::fs::read(&path).unwrap())
    };
    // The menu bar's text is dark on light.
    let Some(plain) = shot(0.0) else { return eprintln!("no GPU adapter: skipped") };
    let heavy = shot(1.0).unwrap();
    assert!(plain != heavy, "heavier");
    assert!(plain == shot(0.0).unwrap(), "and as it was");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn only_so_many_screenshots_are_in_hand_at_once() {
    let mut d = desk();
    d.set_captures(true);
    let ask = |d: &mut Desktop, id| {
        let fd = Some(std::fs::File::options().write(true).open("/dev/null").unwrap().into());
        let out = d.call(Call::Screenshot { id, from: Some(Sender::Conn(4)), params: json!({}), fd });
        match &out[..] {
            [] => None,
            [Out::Respond { result: Err(e), .. }] => Some(e.code.clone()),
            other => panic!("{other:?}"),
        }
    };
    for id in 1..=4 {
        assert_eq!(ask(&mut d, id), None);
    }
    assert_eq!(ask(&mut d, 5).as_deref(), Some("limit_exceeded"));
    // Still being written, they count as much as waiting.
    let mut jobs = Vec::new();
    for shot in d.take_shots() {
        let shown = crate::headless::Image { width: 1, height: 1, pixels: vec![255; 4] };
        d.finish_shot(shot, Some(shown));
        jobs.extend(d.take_outs());
    }
    assert_eq!(ask(&mut d, 6).as_deref(), Some("limit_exceeded"));
    let Some(Out::Screenshot { id: 4, job }) = jobs.pop() else { panic!("in the order asked") };
    job.run().unwrap();
    assert_eq!(ask(&mut d, 7), None, "one was written");
}

#[test]
fn a_font_weight_reflows_everything_and_goes_back() {
    let mut d = desk();
    let path = std::env::temp_dir().join(format!("shot-font-{}.png", std::process::id()));
    let mut shot = |weight: u16| {
        d.call(Call::FontWeight { weight });
        let fd = Some(std::fs::File::create(&path).unwrap().into());
        let out = d.call(Call::Screenshot {
            id: 1,
            from: Some(Sender::Conn(4)),
            params: json!({"drawn": true}),
            fd,
        });
        let job =
            out.into_iter().find_map(|o| if let Out::Screenshot { job, .. } = o { Some(job) } else { None });
        job?.run().unwrap();
        Some(std::fs::read(&path).unwrap())
    };
    let Some(plain) = shot(400) else { return eprintln!("no GPU adapter: skipped") };
    assert!(plain != shot(550).unwrap(), "bolder");
    assert!(plain == shot(400).unwrap(), "and as it was");
    let _ = std::fs::remove_file(&path);
}
