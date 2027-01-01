//! Tests of the desktop, one file per area. Helpers that more than one file uses are here.

use super::*;

use crate::demo;

use protocol::WindowEvent;

mod animation;
mod app_actions;
mod bound;
mod canvas;
mod canvas_plane;
mod choosing;
mod clip_history;
mod closing;
mod control;
mod desktop_widgets;
mod devices;
mod document;
mod drawing;
mod edit_menu;
mod effects;
mod exports;
mod floating;
mod fullscreen;
mod holds;
mod html;
mod images;
mod inspector;
mod keymaps;
mod keys;
mod lens;
mod listening;
mod lists;
mod objects;
mod paths;
mod pie;
mod placed;
mod plane_plan;
mod pointer;
mod prompts;
mod recording;
mod returning;
mod scroll_plane;
mod scrolling;
mod shortcut_sheet;
mod styles;
mod surfaces;
mod system;
mod terminals;
mod title_bars;
mod top_bar;
mod widgets;
mod windows;

fn app() -> Option<Sender> {
    Some(Sender::App { app: "org.example.test".into(), conn: 3 })
}

/// A desktop with the shell and no demo windows, measuring with the bundled font.
fn desk() -> Desktop {
    let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
    d.scene.apply_all(demo::build(1280.0, 800.0, 0));
    d.set_screen(1280.0, 800.0);
    d
}

fn request(id: u64, method: &str, params: Value, stream: bool) -> Call {
    Call::Request { id, from: app(), method: method.into(), params, stream }
}

/// Open a window for request `request` and commit `ops` to it. Returns its id.
fn open(d: &mut Desktop, request_id: u64, ops: Value) -> u64 {
    let out = d.call(request(
        request_id,
        "open_window",
        json!({"title": "Test", "width": 400, "height": 300}),
        true,
    ));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    let out = d.call(request(request_id + 1000, "commit", json!({"window": window, "ops": ops}), false));
    // Answered; events from laying out what it made (a list's rows) may follow.
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
    // Already open, as most tests want: window_animations tests the animation.
    let frame = d.apps.frame_of(window).unwrap();
    d.scene.end_window_animation(frame);
    window
}

/// The app's id for scene node `global` (tests name nodes by app id).
fn global(d: &Desktop, window: u64, app_id: NodeId) -> NodeId {
    let frame = d.apps.frame_of(window).unwrap();
    d.scene
        .paint_order(frame)
        .into_iter()
        .map(|(id, ..)| id)
        .find(|&id| {
            d.apps
                .event(id, "x", None)
                .is_some_and(|r| matches!(r.event, WindowEvent::Event { node, .. } if node == app_id))
        })
        .unwrap_or_else(|| panic!("no node {app_id}"))
}

fn center(d: &mut Desktop, node: NodeId) -> (f32, f32) {
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&node];
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

fn click(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
    let mut out = d.input(Input::MotionTo { x, y }).1;
    out.extend(d.input(Input::Button { pressed: true }).1);
    out.extend(d.input(Input::Button { pressed: false }).1);
    out
}

fn key(d: &mut Desktop, key: Key) -> Vec<Out> {
    d.input(Input::Key { key, mods: Mods::default() }).1
}

fn typed(d: &mut Desktop, s: &str) -> Vec<Out> {
    s.chars().flat_map(|c| key(d, Key::Char(c))).collect()
}

/// The (node, event, value) of every window event in `out`.
fn events(out: &[Out]) -> Vec<(NodeId, String, Value)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Part { data, .. } => match serde_json::from_value(data.clone()).ok()? {
                WindowEvent::Event { node, event, value } => {
                    Some((node, event, value.unwrap_or(Value::Null)))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn prop(d: &Desktop, node: NodeId, key: &str) -> Value {
    d.scene.node(node).unwrap().props.get(key).cloned().unwrap_or(Value::Null)
}

fn widgets() -> Value {
    json!([
        {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12, "gap": 10}},
        {"op": "create", "id": 3, "type": "checkbox", "props": {"label": "Wi-Fi"}},
        {"op": "create", "id": 4, "type": "toggle", "props": {"label": "Dark", "checked": true}},
        {"op": "create", "id": 5, "type": "slider", "props": {"min": 0, "max": 10, "step": 1, "value": 2, "w": 200}},
        {"op": "create", "id": 6, "type": "select", "props": {"options": ["A", "B", "C"], "value": "A"}},
        {"op": "create", "id": 7, "type": "text_field", "props": {"placeholder": "Name"}},
        {"op": "create", "id": 8, "type": "button", "props": {"label": "Go"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1},
        {"op": "insert", "parent": 2, "child": 5, "index": 2},
        {"op": "insert", "parent": 2, "child": 6, "index": 3},
        {"op": "insert", "parent": 2, "child": 7, "index": 4},
        {"op": "insert", "parent": 2, "child": 8, "index": 5},
        {"op": "listen", "id": 8, "events": ["click"]}
    ])
}

fn commit(d: &mut Desktop, request_id: u64, window: u64, ops: Value) {
    let out = d.call(request(request_id, "commit", json!({"window": window, "ops": ops}), false));
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
}

/// Each node's rectangle and clip on screen, and each scroll view's content size.
type Placed = (rustc_hash::FxHashMap<NodeId, (Rect, Rect)>, Vec<(NodeId, (f32, f32))>);

/// Where everything is on screen, and how far each scroll view scrolls.
fn placed(d: &Desktop) -> Placed {
    let mut content: Vec<_> =
        d.scene.ids().filter_map(|id| Some((id, d.scene.scroll_content(id)?))).collect();
    content.sort_by_key(|(id, _)| *id);
    (d.scene.screen_rects(), content)
}

/// Let windows finish sliding into place.
fn settle(d: &mut Desktop) {
    d.tick(Instant::now() + Duration::from_secs(5));
}

/// A window with a reorderable list of 20 rows 20 high, 5 showing; rows 0 to 5
/// are made, each a button (id 100 + row, listened to) and a label. Returns
/// the window and the list's scene node.
fn reorderable(d: &mut Desktop) -> (u64, NodeId) {
    // No window rising into place: the rows stay where they're measured.
    d.scene.set_reduce_motion(true);
    let mut ops = vec![
        json!({"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10}}),
        json!({"op": "create", "id": 2, "type": "vlist", "props": {"count": 20, "row_height": 20, "h": 100, "reorder": true}}),
        json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 2, "index": 0}),
    ];
    for i in 0..6u64 {
        ops.extend([
            json!({"op": "create", "id": 10 + i, "type": "hstack", "props": {"index": i}}),
            json!({"op": "create", "id": 100 + i, "type": "button", "props": {"label": format!("Song {i}")}}),
            json!({"op": "create", "id": 200 + i, "type": "label", "props": {"text": "", "grow": 1}}),
            json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}),
            json!({"op": "insert", "parent": 10 + i, "child": 100 + i, "index": 0}),
            json!({"op": "insert", "parent": 10 + i, "child": 200 + i, "index": 1}),
            json!({"op": "listen", "id": 100 + i, "events": ["click"]}),
        ]);
    }
    let w = open(d, 7, Value::Array(ops));
    let list = global(d, w, 2);
    d.relayout();
    (w, list)
}

/// The list's rect on screen.
fn list_rect(d: &mut Desktop, list: NodeId) -> Rect {
    d.relayout();
    d.scene.screen_rects()[&list].0
}

fn press_at(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
    let mut out = d.input(Input::MotionTo { x, y }).1;
    out.extend(d.input(Input::Button { pressed: true }).1);
    out
}

fn move_to(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
    d.input(Input::MotionTo { x, y }).1
}

/// A selectable table of 50 songs (rows 0 to 5 made), 20 pixels a row, its
/// rows a number, a title and a time.
fn song_table(d: &mut Desktop) -> (u64, NodeId) {
    d.scene.set_reduce_motion(true);
    let columns = json!([
        {"key": "n", "title": "#", "width": 40, "align": "right"},
        {"key": "title", "title": "Title", "width": 120, "grow": 1, "sortable": true},
        {"key": "time", "title": "Time", "width": 60, "align": "right", "sortable": true},
    ]);
    let mut ops = vec![
        json!({"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10}}),
        json!({"op": "create", "id": 2, "type": "vlist", "props": {
            "count": 50, "row_height": 20, "h": 200, "selectable": "multiple", "columns": columns}}),
        json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 2, "index": 0}),
    ];
    for i in 0..6u64 {
        ops.extend([
            json!({"op": "create", "id": 10 + i, "type": "hstack", "props": {"index": i}}),
            json!({"op": "create", "id": 100 + i, "type": "label", "props": {"text": format!("{}", i + 1), "align": "right"}}),
            json!({"op": "create", "id": 200 + i, "type": "label", "props": {"text": format!("Song {i}"), "truncate": true}}),
            json!({"op": "create", "id": 300 + i, "type": "label", "props": {"text": "3:30", "align": "right"}}),
            json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}),
            json!({"op": "insert", "parent": 10 + i, "child": 100 + i, "index": 0}),
            json!({"op": "insert", "parent": 10 + i, "child": 200 + i, "index": 1}),
            json!({"op": "insert", "parent": 10 + i, "child": 300 + i, "index": 2}),
        ]);
    }
    let w = open(d, 7, Value::Array(ops));
    let list = global(d, w, 2);
    d.relayout();
    (w, list)
}

/// The middle of row `i` of a table at `r`, in its title column.
fn row_at(r: Rect, i: usize) -> (f32, f32) {
    (r.x + 100.0, r.y + table::HEADER + 20.0 * i as f32 + 10.0)
}

fn right_click(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
    let mut out = d.input(Input::MotionTo { x, y }).1;
    out.extend(d.input(Input::Secondary { pressed: true }).1);
    out.extend(d.input(Input::Secondary { pressed: false }).1);
    out
}

/// Hold the button at `from`, move to `to` in steps, and let go.
fn drag(d: &mut Desktop, from: (f32, f32), to: (f32, f32)) -> Vec<Out> {
    let mut out = d.input(Input::MotionTo { x: from.0, y: from.1 }).1;
    out.extend(d.input(Input::Button { pressed: true }).1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        out.extend(
            d.input(Input::MotionTo { x: from.0 + (to.0 - from.0) * t, y: from.1 + (to.1 - from.1) * t }).1,
        );
    }
    out.extend(d.input(Input::Button { pressed: false }).1);
    out
}

/// The kinds of window events in `out` (`hidden`, `shown`, ...).
fn kinds(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::Part { data, .. } => data["kind"].as_str().map(str::to_owned),
            _ => None,
        })
        .collect()
}

fn layer_effect(d: &mut Desktop, frame: NodeId) -> Option<Option<crate::scene::Effect>> {
    // A hidden window still has a layer, with nothing in it.
    d.draw_list().layers.iter().find(|l| l.key == (frame, 0) && !l.quads.is_empty()).map(|l| l.effect)
}

/// A window with a table (a group that listens for keys) holding a card (an
/// image that listens for clicks), and a toolbar with a button and a field.
fn key_window(d: &mut Desktop, focusable: bool) -> u64 {
    open(
        d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"gap": 8}},
            {"op": "create", "id": 3, "type": "hstack", "props": {"gap": 8}},
            {"op": "create", "id": 4, "type": "button", "props": {"label": "Go"}},
            {"op": "create", "id": 5, "type": "text_field", "props": {"w": 100}},
            {"op": "create", "id": 6, "type": "group", "props": {"w": 300, "h": 200, "focusable": focusable}},
            {"op": "create", "id": 7, "type": "image", "props": {"x": 10, "y": 10, "w": 50, "h": 70}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 4, "index": 0},
            {"op": "insert", "parent": 3, "child": 5, "index": 1},
            {"op": "insert", "parent": 2, "child": 6, "index": 1},
            {"op": "insert", "parent": 6, "child": 7, "index": 0},
            {"op": "listen", "id": 4, "events": ["click"]},
            {"op": "listen", "id": 6, "events": ["key"]},
            {"op": "listen", "id": 7, "events": ["click"]}
        ]),
    )
}

fn keys_heard(out: &[Out]) -> Vec<(NodeId, Value)> {
    events(out).into_iter().filter(|(_, e, _)| e == "key").map(|(n, _, v)| (n, v)).collect()
}

fn grant(d: &mut Desktop, version: i64, grants: Value) {
    d.call(Call::Grants(serde_json::from_value(json!({"version": version, "grants": grants})).unwrap()));
}

fn prompt_call(id: u64, from: Option<Sender>) -> Call {
    let params =
        json!({"app": "org.example.photos", "name": "Photos", "asks": ["read your Image documents"]});
    Call::Request { id, from, method: "prompt".into(), params, stream: false }
}

fn perm() -> Option<Sender> {
    Some(Sender::Service("perm".into()))
}

fn refused(out: &[Out], id: u64) -> String {
    match out.last() {
        Some(Out::Respond { id: i, result: Err(e) }) if *i == id && e.code == "permission_denied" => {
            e.message.clone()
        }
        _ => panic!("expected a refusal of {id}: {out:?}"),
    }
}

fn share_call(id: u64, from: Option<Sender>, method: &str, stream: bool) -> Call {
    Call::Request { id, from, method: method.into(), params: Value::Null, stream }
}

/// Whether `o` is the request that locks the password vault, sent on going to sleep.
fn locks_the_vault(o: &Out) -> bool {
    matches!(o, Out::Request { to, method, .. } if to == "passwords" && method == "lock")
}

/// Put `d` to sleep as a tool would, then pretend the grace period has passed.
fn sleep_past_grace(d: &mut Desktop) {
    let out = d.call(share_call(50, Some(Sender::Conn(9)), "sleep", false));
    assert_eq!(out.last(), Some(&Out::Respond { id: 50, result: Ok(Value::Null) }));
    assert!(out[..out.len() - 1].iter().all(locks_the_vault), "{out:?}");
    assert!(d.asleep());
    d.sleep.wake(Instant::now());
    d.sleep.sleep(Instant::now() - crate::sleep::GRACE);
}

/// Answer the Apps menu's request for the installed apps: one, Notes.
fn answer_apps(d: &mut Desktop, out: &[Out]) {
    let [Out::Request { token, .. }] = out else { panic!("{out:?}") };
    let docs = json!({"docs": [
        {"id": "a", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.moxon-os.notes", "name": "Notes"}}
    ]});
    d.call(Call::Reply { token: *token, result: Ok(docs) });
}

/// The first quad node `node` draws, in `d`'s draw list now.
fn quad_of(d: &mut Desktop, node: NodeId) -> crate::scene::QuadItem {
    d.relayout();
    let (rect, _) = d.scene.screen_rects()[&node];
    d.draw_list()
        .layers
        .iter()
        .flat_map(|l| l.quads.iter())
        .find(|q| q.rect == rect)
        .cloned()
        .unwrap_or_else(|| panic!("node {node} draws no quad at {rect:?}"))
}

/// The shadow window `frame` casts in `d`'s draw list now: its layer's first
/// quad, if that's a shadow. Panics if any other quad anywhere is one.
fn shadow_of(d: &mut Desktop, frame: NodeId) -> Option<crate::scene::QuadItem> {
    shadows_of(d, frame).into_iter().last()
}

/// The shadows root child `frame` casts, the lowest first: its layer's first
/// quads, as nothing else in it or elsewhere is a shadow.
fn shadows_of(d: &mut Desktop, frame: NodeId) -> Vec<crate::scene::QuadItem> {
    d.relayout();
    let list = d.draw_list();
    let Some(layer) = list.layers.iter().find(|l| l.key == (frame, 0)) else { return Vec::new() };
    let cast: Vec<_> = layer.quads.iter().take_while(|q| q.is_shadow()).cloned().collect();
    for l in list.layers.iter().filter(|l| l.key.0 == frame) {
        let skip = if l.key.1 == 0 { cast.len() } else { 0 };
        assert!(l.quads.iter().skip(skip).all(|q| !q.is_shadow()), "only first in its layer");
    }
    cast
}

/// The desktop's rect as drawn: the first quad of the first layer.
fn desktop_quad(d: &mut Desktop) -> crate::scene::QuadItem {
    d.draw_list().layers[0].quads[0].clone()
}

fn background(d: &mut Desktop, value: Value) {
    d.call(Call::Background { value: Some(value) });
}

/// Put an app window's frame at `x`, `y`, `w` wide.
fn place(d: &mut Desktop, frame: NodeId, x: f32, y: f32, w: f32) {
    d.set(frame, json!({"x": x, "y": y, "w": w}));
}

fn key_with(d: &mut Desktop, key: Key, mods: Mods) {
    d.input(Input::Key { key, mods });
}

/// A window with a scroll view of 40 rows; returns it and the scroll view.
fn scrolling(d: &mut Desktop) -> (u64, NodeId) {
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "scroll", "props": {"padding": 4}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
    ];
    for i in 0..40u64 {
        ops.push(
            json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
        );
        ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
    }
    let w = open(d, 7, Value::Array(ops));
    let scroll = d.scene.parent(global(d, w, 10)).unwrap();
    d.relayout();
    (w, scroll)
}

fn audio_status(state: &str, volume: f32) -> Call {
    let status = json!({
        "state": state,
        "queue": [{"id": "t1", "title": "Shadowboxer", "artist": "Fiona Apple"}],
        "current": 0, "position": 0.0, "at": 0, "volume": volume,
        "shuffle": false, "repeat": "off",
    });
    Call::Audio(Some(Box::new(serde_json::from_value(status).unwrap())))
}

/// The audiod requests in `out`, as (method, params).
fn audio_requests(out: &[Out]) -> Vec<(String, Value)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { to, method, params, .. } if to == "audio" => {
                Some((method.clone(), params.clone()))
            }
            _ => None,
        })
        .collect()
}

fn tool(id: u64, method: &str, params: Value) -> Call {
    Call::Request { id, from: Some(Sender::Conn(9)), method: method.into(), params, stream: false }
}

fn answer(out: &[Out]) -> Value {
    match out {
        [Out::Respond { result: Ok(v), .. }] => v.clone(),
        other => panic!("{other:?}"),
    }
}

/// A window with a padded stack of a button, a password field and a long label,
/// done rising into place.
fn inspected(d: &mut Desktop) -> u64 {
    let long = "x".repeat(300);
    let w = open(
        d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10, "gap": 6, "debug": "saveForm"}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "Save", "class": "primary"}},
            {"op": "create", "id": 4, "type": "text_field", "props": {"secret": true, "value": "hunter2"}},
            {"op": "create", "id": 5, "type": "label", "props": {"text": long}},
            {"op": "create", "id": 6, "type": "label", "props": {"text": "gone", "hidden": true}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 2, "child": 5, "index": 2},
            {"op": "insert", "parent": 2, "child": 6, "index": 3}
        ]),
    );
    // Drawing marks it active, which fades its title bar in; let that finish too.
    d.draw_list();
    d.tick(Instant::now() + Duration::from_secs(1));
    w
}
