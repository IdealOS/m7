use super::*;
use crate::demo;
use protocol::WindowEvent;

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

#[test]
fn phases_count_the_work_of_getting_frames_ready() {
    let mut d = desk();
    open(&mut d, 7, widgets());
    d.draw_list();
    let p = d.take_phases();
    assert!(p.styles.runs >= 1 && p.styles.nodes > 0, "{p:?}");
    assert!(p.layout.runs >= 1 && p.layout.nodes >= 7, "the window's stack and widgets: {p:?}");
    assert_eq!(p.draw_list.runs, 1);
    assert!(p.draw_list.nodes > 0, "items drawn");
    // Nothing changed: the frame is drawn from the styles and layout it had.
    d.draw_list();
    let p = d.take_phases();
    assert_eq!((p.styles.runs, p.layout.runs, p.draw_list.runs), (0, 0, 1), "{p:?}");
    // Taking them starts again.
    assert_eq!(d.take_phases(), crate::stats::Phases::default());
}

fn commit(d: &mut Desktop, request_id: u64, window: u64, ops: Value) {
    let out = d.call(request(request_id, "commit", json!({"window": window, "ops": ops}), false));
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
}

/// Each node's rectangle and clip on screen, and each scroll view's content size.
type Placed = (HashMap<NodeId, (Rect, Rect)>, Vec<(NodeId, (f32, f32))>);

/// Where everything is on screen, and how far each scroll view scrolls.
fn placed(d: &Desktop) -> Placed {
    let mut content: Vec<_> =
        d.scene.ids().filter_map(|id| Some((id, d.scene.scroll_content(id)?))).collect();
    content.sort_by_key(|(id, _)| *id);
    (d.scene.screen_rects(), content)
}

/// Lay out what changed, then everything from scratch, and check nothing moved:
/// laying out only the trees a change touches gives what laying out all would.
fn same_as_from_scratch(d: &mut Desktop, after: &str) {
    d.relayout();
    let (rects, content) = placed(d);
    d.scene.relayout_all();
    d.relayout();
    let (fresh, fresh_content) = placed(d);
    let mut moved: Vec<_> = fresh
        .iter()
        .filter(|(id, r)| rects.get(id) != Some(r))
        .map(|(id, r)| (*id, d.kind(*id), rects.get(id).copied(), Some(*r)))
        .collect();
    let gone = rects.iter().filter(|(id, _)| !fresh.contains_key(id));
    moved.extend(gone.map(|(&id, &r)| (id, d.kind(id), Some(r), None)));
    assert!(moved.is_empty(), "after {after}, laid out from scratch, these moved (was, now): {moved:#?}");
    assert_eq!(content, fresh_content, "scroll extents, after {after}");
}

/// Let windows finish sliding into place.
fn settle(d: &mut Desktop) {
    d.tick(Instant::now() + Duration::from_secs(5));
}

#[test]
fn resizing_a_window_lays_out_that_window_alone() {
    let mut d = desk();
    let a = open(&mut d, 7, widgets());
    let b = open(&mut d, 8, widgets());
    settle(&mut d);
    d.draw_list();
    d.take_phases();
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    let b_before: Vec<_> = d.scene.paint_order(fb);
    d.apps.resize(&mut d.scene, a, 520, 380);
    d.draw_list();
    let laid = d.scene.last_laid().to_vec();
    assert!(!laid.is_empty());
    assert!(laid.iter().all(|&id| d.scene.is_within(id, fa)), "only window a's nodes: {laid:?}");
    assert_eq!(d.take_phases().layout.nodes, laid.len());
    assert_eq!(d.scene.paint_order(fb), b_before, "window b is where it was");
    same_as_from_scratch(&mut d, "a resize");
    // A visual change, such as moving a window, lays out nothing.
    d.take_phases();
    d.scene.apply(SceneOp::Set { id: fb, props: json!({"x": 300}).as_object().unwrap().clone() });
    d.draw_list();
    assert_eq!(d.take_phases().layout.runs, 0);
}

#[test]
fn incremental_layout_matches_laying_out_from_scratch() {
    let mut d = desk();
    let a = open(&mut d, 7, widgets());
    let b = open(&mut d, 8, widgets());
    settle(&mut d);
    same_as_from_scratch(&mut d, "opening two windows");
    commit(
        &mut d,
        20,
        a,
        json!([{"op": "set", "id": 8, "props": {"label": "A much longer label than before"}}]),
    );
    same_as_from_scratch(&mut d, "a label grows");
    // The window's stack, a layout root, hidden and shown again.
    commit(&mut d, 21, a, json!([{"op": "set", "id": 2, "props": {"hidden": true}}]));
    same_as_from_scratch(&mut d, "hiding a root");
    commit(&mut d, 22, a, json!([{"op": "set", "id": 2, "props": {"hidden": false}}]));
    same_as_from_scratch(&mut d, "showing it again");
    // Out of its stack, onto the content area, where its own props place it.
    commit(
        &mut d,
        23,
        a,
        json!([
            {"op": "remove", "parent": 2, "child": 8},
            {"op": "set", "id": 8, "props": {"x": 10, "y": 10}},
            {"op": "insert", "parent": 1, "child": 8, "index": 1}
        ]),
    );
    same_as_from_scratch(&mut d, "moving a button out of its stack");
    commit(&mut d, 24, a, json!([{"op": "destroy", "id": 4}]));
    same_as_from_scratch(&mut d, "destroying a toggle");
    // A list with rows, whose width follows the window's.
    commit(
        &mut d,
        25,
        b,
        json!([
            {"op": "create", "id": 20, "type": "vlist", "props": {"count": 3, "row_height": 24}},
            {"op": "insert", "parent": 2, "child": 20, "index": 0},
            {"op": "create", "id": 21, "type": "hstack", "props": {"index": 0}},
            {"op": "create", "id": 22, "type": "label", "props": {"text": "row", "w": "fill"}},
            {"op": "insert", "parent": 21, "child": 22, "index": 0},
            {"op": "insert", "parent": 20, "child": 21, "index": 0}
        ]),
    );
    same_as_from_scratch(&mut d, "adding a list");
    d.apps.resize(&mut d.scene, b, 600, 420);
    same_as_from_scratch(&mut d, "widening the list's window");
    commit(&mut d, 26, b, json!([{"op": "set", "id": 2, "props": {"padding": 40}}]));
    same_as_from_scratch(&mut d, "padding the list's stack");
    // A list beside a label in a row: the label growing narrows the list, though
    // nothing over the list changed, and its rows must follow.
    commit(
        &mut d,
        27,
        b,
        json!([
            {"op": "create", "id": 30, "type": "hstack", "props": {"w": "fill"}},
            {"op": "create", "id": 31, "type": "label", "props": {"text": "short"}},
            {"op": "create", "id": 32, "type": "vlist", "props": {"count": 1, "row_height": 24, "grow": 1, "h": 60}},
            {"op": "create", "id": 33, "type": "hstack", "props": {"index": 0}},
            {"op": "create", "id": 34, "type": "label", "props": {"text": "row", "w": "fill"}},
            {"op": "insert", "parent": 2, "child": 30, "index": 0},
            {"op": "insert", "parent": 30, "child": 31, "index": 0},
            {"op": "insert", "parent": 30, "child": 32, "index": 1},
            {"op": "insert", "parent": 33, "child": 34, "index": 0},
            {"op": "insert", "parent": 32, "child": 33, "index": 0}
        ]),
    );
    same_as_from_scratch(&mut d, "adding a list beside a label");
    commit(
        &mut d,
        28,
        b,
        json!([{"op": "set", "id": 31, "props": {"text": "a label much, much longer than it was"}}]),
    );
    same_as_from_scratch(&mut d, "the label beside a list growing");
    d.scene.set_dark(!d.scene.dark());
    same_as_from_scratch(&mut d, "a theme switch");
}

/// `kept`'s rectangles and clips put where `fresh`'s are when they're within a
/// thousandth of a pixel: a kept layer is drawn at (0, 0) and moved, which can
/// round its fractions differently from drawing it in place.
fn snapped(kept: &crate::scene::Layer, fresh: &crate::scene::Layer) -> crate::scene::Layer {
    let snap = |k: &mut Rect, f: &Rect| {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        if close(k.x, f.x) && close(k.y, f.y) && close(k.w, f.w) && close(k.h, f.h) {
            *k = *f;
        }
    };
    let mut out = kept.clone();
    for (k, f) in out.quads.iter_mut().zip(&fresh.quads) {
        snap(&mut k.rect, &f.rect);
        snap(&mut k.clip, &f.clip);
    }
    for (k, f) in out.texts.iter_mut().zip(&fresh.texts) {
        snap(&mut k.rect, &f.rect);
        snap(&mut k.clip, &f.clip);
    }
    for (k, f) in out.images.iter_mut().zip(&fresh.images) {
        snap(&mut k.rect, &f.rect);
        snap(&mut k.clip, &f.clip);
    }
    out
}

/// Make the draw list, keeping the layers nothing changed in, then draw it all
/// from scratch, each layer in place, and check they're the same. Returns how many items the first
/// drew again.
fn drawn_as_from_scratch(d: &mut Desktop, after: &str) -> usize {
    d.take_phases();
    let kept = d.draw_list();
    let drawn = d.take_phases().draw_list.nodes;
    let fresh = d.scene.draw_list_from_scratch();
    let keys = |l: &crate::scene::DrawList| l.layers.iter().map(|l| l.key).collect::<Vec<_>>();
    assert_eq!(keys(&kept), keys(&fresh), "after {after}, the layers");
    for (k, f) in kept.layers.iter().zip(&fresh.layers) {
        assert_eq!(&snapped(k, f), f, "after {after}, drawn from scratch, layer {:?} differs", f.key);
    }
    drawn
}

#[test]
fn kept_layers_match_drawing_from_scratch() {
    let mut d = desk();
    let mut clock = Instant::now();
    let mut tick = |d: &mut Desktop, ms: u64| {
        clock += Duration::from_millis(ms);
        d.tick(clock);
    };
    let a = open(&mut d, 7, widgets());
    let b = open(&mut d, 8, widgets());
    // Windows slide into place (`open` ends their fading and growing in; that's
    // started again below): halfway, then there.
    tick(&mut d, 60);
    drawn_as_from_scratch(&mut d, "windows sliding in");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "opening two windows");
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    // A window fading and growing in, as a new one does from its first frame.
    d.scene.animate_window(fa, crate::winanim::open(false));
    tick(&mut d, 16);
    drawn_as_from_scratch(&mut d, "a window starting to open");
    tick(&mut d, 60);
    drawn_as_from_scratch(&mut d, "the window growing in");
    assert!(d.draw_list().layers.iter().any(|l| l.effect.is_some()), "an effect on screen");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "the window open");
    let set = |d: &mut Desktop, id: NodeId, props: Value| {
        d.scene.apply(SceneOp::Set { id, props: props.as_object().unwrap().clone() });
    };
    set(&mut d, fa, json!({"x": 100.3, "y": 77.7}));
    assert_eq!(drawn_as_from_scratch(&mut d, "moving a window"), 0, "a move draws nothing again");
    commit(
        &mut d,
        20,
        a,
        json!([{"op": "set", "id": 8, "props": {"label": "A much longer label than before"}}]),
    );
    drawn_as_from_scratch(&mut d, "a label grows");
    commit(&mut d, 21, a, json!([{"op": "set", "id": 2, "props": {"hidden": true}}]));
    drawn_as_from_scratch(&mut d, "hiding a stack");
    commit(&mut d, 22, a, json!([{"op": "set", "id": 2, "props": {"hidden": false}}]));
    drawn_as_from_scratch(&mut d, "showing it again");
    commit(
        &mut d,
        23,
        a,
        json!([
            {"op": "remove", "parent": 2, "child": 8},
            {"op": "set", "id": 8, "props": {"x": 10, "y": 10}},
            {"op": "insert", "parent": 1, "child": 8, "index": 1}
        ]),
    );
    drawn_as_from_scratch(&mut d, "moving a button out of its stack");
    commit(&mut d, 24, a, json!([{"op": "destroy", "id": 4}]));
    drawn_as_from_scratch(&mut d, "destroying a toggle");
    // A hover fades the button's colours: partway, then done.
    let button = global(&d, b, 8);
    set(&mut d, button, json!({"_hover": true}));
    drawn_as_from_scratch(&mut d, "hovering a button");
    tick(&mut d, 60);
    drawn_as_from_scratch(&mut d, "the hover fading in");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "the hover faded in");
    // A colour fading in that nothing set: the desktop started it.
    commit(
        &mut d,
        26,
        b,
        json!([
            {"op": "create", "id": 50, "type": "rect", "props": {"w": 40, "h": 20, "color": "#336699"}},
            {"op": "insert", "parent": 1, "child": 50, "index": 0}
        ]),
    );
    drawn_as_from_scratch(&mut d, "a rect");
    let rect = global(&d, b, 50);
    let clear = crate::anim::Val::Color(crate::scene::Rgba([0x33, 0x66, 0x99, 0]));
    d.scene.animate_from(rect, "color", clear, crate::anim::STATE_FADE, crate::anim::Ease::Out);
    drawn_as_from_scratch(&mut d, "a fade starting");
    tick(&mut d, 60);
    drawn_as_from_scratch(&mut d, "the fade going on");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "the fade done");
    // A root child that draws something itself, coloured and placed.
    d.scene.apply_all([
        SceneOp::Create {
            id: 9000,
            kind: NodeKind::Rect,
            props: props(json!({"x": 5, "y": 600, "w": 50, "h": 50, "color": "#ff0000"})),
        },
        SceneOp::Insert { parent: crate::scene::ROOT, child: 9000, index: usize::MAX },
    ]);
    drawn_as_from_scratch(&mut d, "a rect on the root");
    set(&mut d, 9000, json!({"x": 9, "color": "#00ff00"}));
    drawn_as_from_scratch(&mut d, "recolouring and moving it");
    set(&mut d, 9000, json!({"y": 610.5}));
    assert_eq!(drawn_as_from_scratch(&mut d, "moving it"), 0);
    // Raising and resizing.
    d.scene.raise(fa);
    drawn_as_from_scratch(&mut d, "raising a window");
    d.apps.resize(&mut d.scene, b, 600, 420);
    drawn_as_from_scratch(&mut d, "resizing a window");
    // A dialog starts a layer of its own; moving its window moves both.
    commit(
        &mut d,
        25,
        a,
        json!([
            {"op": "create", "id": 40, "type": "dialog", "props": {"w": 200}},
            {"op": "create", "id": 41, "type": "label", "props": {"text": "Sure?"}},
            {"op": "insert", "parent": 40, "child": 41, "index": 0},
            {"op": "insert", "parent": 1, "child": 40, "index": 9}
        ]),
    );
    drawn_as_from_scratch(&mut d, "a dialog");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "the title bars' fades ending");
    set(&mut d, fa, json!({"x": 240, "y": 31.5}));
    assert_eq!(drawn_as_from_scratch(&mut d, "moving the dialog's window"), 0);
    // A node moved from one window to the other.
    let (stack_a, checkbox_b) = (global(&d, a, 2), global(&d, b, 3));
    d.scene.apply(SceneOp::Insert { parent: stack_a, child: checkbox_b, index: 0 });
    drawn_as_from_scratch(&mut d, "moving a checkbox between windows");
    // Taken out of its window and kept aside.
    commit(&mut d, 27, b, json!([{"op": "remove", "parent": 2, "child": 5}]));
    drawn_as_from_scratch(&mut d, "taking a slider out");
    // A system sheet edit restyles everything at once, with no fade.
    let edits = crate::style::Sheet::parse("button { color: #ff00ff }").strict().unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    drawn_as_from_scratch(&mut d, "editing the system sheet");
    // The theme fading over: partway, then done; then shadows off.
    d.scene.set_dark(!d.scene.dark());
    tick(&mut d, 100);
    drawn_as_from_scratch(&mut d, "the theme fading over");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "a theme switch");
    d.scene.set_shadows(false);
    drawn_as_from_scratch(&mut d, "shadows off");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "the fades ending");
    set(&mut d, fb, json!({"x": 20, "y": 40}));
    assert_eq!(drawn_as_from_scratch(&mut d, "moving the other window"), 0);
    // Minimizing: the window's ghost shrinks into the top bar; restoring grows
    // it back out. Each halfway, then done.
    d.minimize(fb);
    drawn_as_from_scratch(&mut d, "minimizing a window");
    tick(&mut d, 16);
    tick(&mut d, 60);
    drawn_as_from_scratch(&mut d, "the window shrinking away");
    assert!(d.draw_list().layers.iter().any(|l| l.effect.is_some()), "an effect on screen");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "the window minimized");
    d.restore(fb);
    drawn_as_from_scratch(&mut d, "restoring it");
    tick(&mut d, 16);
    tick(&mut d, 60);
    drawn_as_from_scratch(&mut d, "the window growing back");
    assert!(d.draw_list().layers.iter().any(|l| l.effect.is_some()), "an effect on screen");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "the window restored");
    // Closing: its ghost fades and shrinks away.
    d.call(Call::Cancel { id: 7 });
    drawn_as_from_scratch(&mut d, "closing a window");
    tick(&mut d, 16);
    tick(&mut d, 60);
    drawn_as_from_scratch(&mut d, "the window fading away");
    assert!(d.draw_list().layers.iter().any(|l| l.effect.is_some()), "an effect on screen");
    tick(&mut d, 5000);
    drawn_as_from_scratch(&mut d, "the window gone");
    assert!(d.apps.frame_of(a).is_none(), "closed");
    d.scene.apply(SceneOp::Destroy { id: fb });
    drawn_as_from_scratch(&mut d, "a window destroyed");
}

/// Compute every style from scratch, and check each is what computing only what
/// changed gave.
fn styles_as_from_scratch(d: &mut Desktop, after: &str) {
    let incremental = d.scene.styles();
    d.scene.restyle_all();
    let fresh = d.scene.styles();
    let mut wrong: Vec<(NodeId, Option<NodeKind>)> = fresh
        .iter()
        .filter(|(id, s)| !incremental.get(id).is_some_and(|i| i.same(s)))
        .map(|(id, _)| (*id, d.kind(*id)))
        .collect();
    wrong.extend(incremental.keys().filter(|id| !fresh.contains_key(id)).map(|&id| (id, d.kind(id))));
    assert!(wrong.is_empty(), "after {after}, styled from scratch, these differ: {wrong:?}");
}

#[test]
fn incremental_styles_match_styling_from_scratch() {
    let mut d = desk();
    let css = "vstack.warn { color: #ff0000; font-size: 18px } \
               button:hover { color: #00ff00 } \
               checkbox:checked { accent-color: #0000ff }";
    let out = d.call(request(7, "open_window", json!({"title": "Styled", "style": css}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window: w, .. } = serde_json::from_value(data.clone()).unwrap() else {
        panic!()
    };
    commit(&mut d, 8, w, widgets());
    let plain = open(&mut d, 9, widgets());
    styles_as_from_scratch(&mut d, "opening two windows");
    // A class on a stack: what's in it inherits the colour and size.
    commit(&mut d, 20, w, json!([{"op": "set", "id": 2, "props": {"class": "warn"}}]));
    styles_as_from_scratch(&mut d, "a class on the stack");
    commit(&mut d, 21, w, json!([{"op": "set", "id": 3, "props": {"checked": true}}]));
    styles_as_from_scratch(&mut d, "checking a checkbox");
    let set = |d: &mut Desktop, id: NodeId, props: Value| {
        d.scene.apply(SceneOp::Set { id, props: props.as_object().unwrap().clone() });
    };
    let button = global(&d, w, 8);
    set(&mut d, button, json!({"_hover": true}));
    styles_as_from_scratch(&mut d, "hovering a button");
    set(&mut d, button, json!({"_hover": null}));
    styles_as_from_scratch(&mut d, "the pointer leaving it");
    // Out of the stack: no longer inherits from it.
    commit(
        &mut d,
        22,
        w,
        json!([
            {"op": "remove", "parent": 2, "child": 3},
            {"op": "insert", "parent": 1, "child": 3, "index": 1}
        ]),
    );
    styles_as_from_scratch(&mut d, "moving a checkbox out of the stack");
    // Taken out and kept aside: it has no style while it's in no tree.
    commit(&mut d, 23, w, json!([{"op": "remove", "parent": 2, "child": 4}]));
    styles_as_from_scratch(&mut d, "taking a toggle out");
    commit(&mut d, 24, w, json!([{"op": "insert", "parent": 2, "child": 4, "index": 0}]));
    styles_as_from_scratch(&mut d, "putting it back");
    commit(&mut d, 25, w, json!([{"op": "set", "id": 2, "props": {"class": ""}}]));
    styles_as_from_scratch(&mut d, "the class taken off");
    commit(&mut d, 26, plain, json!([{"op": "destroy", "id": 2}]));
    styles_as_from_scratch(&mut d, "destroying a stack");
    d.scene.set_dark(!d.scene.dark());
    styles_as_from_scratch(&mut d, "a theme switch");
}

#[test]
fn moving_a_window_styles_nothing_and_a_hover_styles_little() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    settle(&mut d);
    d.draw_list();
    let total = d.take_phases().styles.nodes;
    let frame = d.apps.frame_of(w).unwrap();
    d.scene
        .apply(SceneOp::Set { id: frame, props: json!({"x": 200, "y": 120}).as_object().unwrap().clone() });
    d.draw_list();
    assert_eq!(d.take_phases().styles.runs, 0, "a move changes no style");
    let button = global(&d, w, 8);
    let at = center(&mut d, button);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.draw_list();
    let p = d.take_phases();
    assert!(p.styles.runs >= 1, "the button is hovered: {p:?}");
    assert!(p.styles.nodes <= 4, "the button, not all {total}: {p:?}");
}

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
    let width = d.scene.layout_rect(area).or_else(|| d.scene.local_rect(area)).unwrap().w - 2.0 * FIELD_PAD;
    let want = fresh.caret_at(5, text, &d.font_of(area), Some(width), text.chars().count());
    assert_eq!(caret[0].as_f64().unwrap() as f32, want.0, "{caret:?} vs {want:?}");
}

#[test]
fn a_window_grows_to_show_all_of_its_scroll_view_and_the_app_hears_the_size() {
    let mut d = desk();
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "vstack", "props": {"padding": 8, "gap": 8}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        json!({"op": "create", "id": 3, "type": "label", "props": {"text": "Above"}}),
        json!({"op": "insert", "parent": 2, "child": 3, "index": 0}),
        json!({"op": "create", "id": 4, "type": "scroll", "props": {"grow": 1}}),
        json!({"op": "insert", "parent": 2, "child": 4, "index": 1}),
        // A scroll view with a set height inside: growing can't show its rows.
        json!({"op": "create", "id": 5, "type": "scroll", "props": {"height": 40}}),
        json!({"op": "insert", "parent": 4, "child": 5, "index": 0}),
    ];
    for i in 0..40u64 {
        let parent = if i < 5 { 5 } else { 4 };
        ops.push(
            json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
        );
        ops.push(json!({"op": "insert", "parent": parent, "child": 10 + i, "index": i + 1}));
    }
    let w = open(&mut d, 7, Value::Array(ops));
    let outer = global(&d, w, 4);
    d.relayout();
    let content = d.scene.scroll_content(outer).unwrap().1;
    assert!(content > d.scene.layout_rect(outer).unwrap().h, "it scrolls to start with");

    let out = d.fit_window_to_content(w);
    let (_, h) = d.apps.size_of(w).unwrap();
    assert!(h > 300, "taller: {h}");
    assert!(d.scene.layout_rect(outer).unwrap().h >= content, "the whole scroll view shows");
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let event: WindowEvent = serde_json::from_value(data.clone()).unwrap();
    assert_eq!(event, WindowEvent::Resized { width: 400, height: h });
    assert!(d.fit_window_to_content(w).is_empty(), "already fits: no change, no event");
}

#[test]
fn scroll_views_scroll_with_the_wheel_and_coast_after_a_drag() {
    let mut d = desk();
    // Dragging content scrolls it on a touchscreen only.
    d.touch = true;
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
    let w = open(&mut d, 7, Value::Array(ops));
    let scroll = d.scene.parent(global(&d, w, 10)).unwrap();
    d.relayout();
    let content = prop(&d, scroll, "_content").as_f64().unwrap();
    assert!(content > 300.0, "40 rows: {content}");
    let at = center(&mut d, scroll);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
    assert_eq!(prop(&d, scroll, "_scroll"), 100.0);
    d.input(Input::Scroll { dx: 0.0, dy: -500.0 });
    assert_eq!(prop(&d, scroll, "_scroll"), 0.0, "clamped at the top");

    // Drag up quickly and let go: it keeps moving, slowing, then stops.
    d.input(Input::Button { pressed: true });
    for step in 1..=4 {
        d.input(Input::MotionTo { x: at.0, y: at.1 - 10.0 * step as f32 });
    }
    d.input(Input::Button { pressed: false });
    let after_drag = prop(&d, scroll, "_scroll").as_f64().unwrap();
    assert_eq!(after_drag, 40.0);
    let t0 = Instant::now();
    d.tick(t0);
    let mut t = t0;
    let mut moving = true;
    for _ in 0..200 {
        t += Duration::from_millis(16);
        moving = d.tick(t);
        if !moving {
            break;
        }
    }
    assert!(!moving, "it comes to rest");
    assert!(prop(&d, scroll, "_scroll").as_f64().unwrap() > after_drag + 20.0, "it coasted on");
}

#[test]
fn virtual_lists_report_their_visible_rows() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 2, "type": "vlist", "props": {"count": 100, "row_height": 20, "h": 100}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    // The commit's own answer carries the rows to make.
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let first = events(&out);
    assert_eq!(first, [(2, "range".into(), json!([0, 4]))]);
    let vlist = global(&d, window, 2);
    let at = center(&mut d, vlist);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    let out = d.input(Input::Scroll { dx: 0.0, dy: 210.0 }).1;
    assert_eq!(events(&out), [(2, "range".into(), json!([10, 15]))]);
}

#[test]
fn the_reverse_scroll_setting_turns_the_wheel_around() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 60.0 });
    let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
    d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
    assert_eq!(scrolled(&d), 100.0);
    d.call(Call::ReverseScroll { on: true });
    d.input(Input::Scroll { dx: 0.0, dy: 60.0 });
    assert_eq!(scrolled(&d), 40.0, "the same way down now scrolls up");
    d.call(Call::ReverseScroll { on: false });
    d.input(Input::Scroll { dx: 0.0, dy: 60.0 });
    assert_eq!(scrolled(&d), 100.0);
}

#[test]
fn a_list_of_pages_scrolls_to_a_row_asked_for_by_keys_and_over_its_pages() {
    // A document's pages: a list the keyboard scrolls, with no selection,
    // whose rows show surfaces that take no input of their own.
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 2, "type": "vlist",
         "props": {"count": 10, "row_height": 200, "h": 300, "scroll_keys": true}},
        {"op": "create", "id": 4, "type": "hstack", "props": {"index": 0}},
        {"op": "create", "id": 5, "type": "surface",
         "props": {"service": "web", "id": "doc/1", "w": 150, "h": 190, "input": false}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 0},
        {"op": "insert", "parent": 4, "child": 5, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "Reader"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let (list, page) = (global(&d, window, 2), global(&d, window, 5));
    let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
    let inputs = |out: &[Out]| {
        out.iter()
            .filter(|o| matches!(o, Out::Request { to, method, .. } if to == "web" && method == "input"))
            .count()
    };
    let commit = |d: &mut Desktop, id: u64, props: Value| {
        let ops = json!([{"op": "set", "id": 2, "props": props}]);
        d.call(request(id, "commit", json!({"window": window, "ops": ops}), false))
    };

    // Asked for row 3: it's at the top, and the app hears which rows show.
    let out = commit(&mut d, 9, json!({"scroll_to_row": 3}));
    d.relayout();
    assert_eq!(scrolled(&d), 600.0);
    assert_eq!(events(&out), [(2, "range".into(), json!([3, 4]))]);
    assert_eq!(prop(&d, list, "scroll_to_row"), Value::Null, "not kept as a prop");
    // Asked again for the same row, after scrolling away: it goes back.
    commit(&mut d, 10, json!({"scroll_to_row": 0}));
    d.relayout();
    assert_eq!(scrolled(&d), 0.0);
    commit(&mut d, 11, json!({"scroll_to_row": 3}));
    d.relayout();
    assert_eq!(scrolled(&d), 600.0);
    // Past the end, as far as it goes: 10 rows of 200 in a view of 300.
    commit(&mut d, 12, json!({"scroll_to_row": 50}));
    d.relayout();
    assert_eq!(scrolled(&d), 1700.0);
    commit(&mut d, 13, json!({"scroll_to_row": 0}));
    d.relayout();

    // The wheel over a page scrolls the list; the page hears nothing.
    let (r, _) = d.scene.screen_rects()[&page];
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 20.0 });
    let out = d.input(Input::Scroll { dx: 0.0, dy: 50.0 }).1;
    assert_eq!(scrolled(&d), 50.0);
    assert_eq!(inputs(&out), 0);
    // A click on a page gives the list the keys, not the page.
    let mut out = d.input(Input::Button { pressed: true }).1;
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert_eq!(inputs(&out), 0, "{out:?}");
    assert_eq!(d.focus, Some(list));
    let key = |d: &mut Desktop, key: Key| {
        d.input(Input::Key { key, mods: Mods::default() });
        prop(d, list, "_scroll").as_f64().unwrap_or(0.0)
    };
    assert_eq!(key(&mut d, Key::PageDown), 350.0, "a view's height");
    assert_eq!(key(&mut d, Key::Down), 390.0);
    assert_eq!(key(&mut d, Key::PageUp), 90.0);
    assert_eq!(key(&mut d, Key::End), 1700.0);
    assert_eq!(key(&mut d, Key::Char(' ')), 1700.0, "no further");
    assert_eq!(key(&mut d, Key::Home), 0.0);
    assert_eq!(key(&mut d, Key::Up), 0.0);
    // Tab reaches the list, never the page.
    let order = d.focusable(d.top_window().unwrap());
    assert!(order.contains(&list) && !order.contains(&page), "{order:?}");
    // The app can give it the keys too.
    d.set_focus(None);
    commit(&mut d, 14, json!({"focus": true}));
    assert_eq!(d.focus, Some(list));
}

#[test]
fn a_shader_draws_the_built_in_effect_it_names_over_its_picture() {
    let mut d = desk();
    let blob = "ab".repeat(32);
    let ops = json!([
        {"op": "create", "id": 2, "type": "shader", "props": {"effect": "invert", "blob": blob, "w": 100, "h": 80}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "Lab"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    // The source is fetched as the app.
    assert!(out.iter().any(|o| matches!(o, Out::FetchBlob { hash, .. } if *hash == blob)), "{out:?}");
    let shader = global(&d, window, 2);
    let drawn = |d: &mut Desktop| {
        let list = d.draw_list();
        list.layers.iter().flat_map(|l| &l.images).find(|i| i.node == shader).cloned()
    };
    // It's drawn as a shader item, by its own texture's name.
    let item = drawn(&mut d).expect("drawn");
    assert_eq!(item.blob, format!("shader:{shader}"));
    assert_eq!(item.shader.as_ref().map(|s| s.code), crate::shader::effect("invert"));
    // An effect it doesn't have draws nothing: apps can't send code.
    let set = json!([{"op": "set", "id": 2, "props": {"effect": "fn effect(uv: vec2f) -> vec4f { return vec4f(1.0); }"}}]);
    d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
    assert!(drawn(&mut d).is_none());
}

#[test]
fn a_scrolled_list_that_gets_shorter_scrolls_back_to_show_its_rows() {
    // A search narrowing a long, scrolled list to a few rows: they're at the
    // top, so the list must scroll back up, not stay scrolled past its end.
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 2, "type": "vlist", "props": {"count": 100, "row_height": 20, "h": 100}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let vlist = global(&d, window, 2);
    let at = center(&mut d, vlist);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.input(Input::Scroll { dx: 0.0, dy: 600.0 });
    assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(600.0));
    let set = json!([{"op": "set", "id": 2, "props": {"count": 2}}]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
    assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(0.0), "back at the top");
    assert_eq!(events(&out), [(2, "range".into(), json!([0, 1]))], "the two rows to show");
    // Shorter but still longer than the view: as far down as it goes.
    let set = json!([{"op": "set", "id": 2, "props": {"count": 100}}]);
    d.call(request(10, "commit", json!({"window": window, "ops": set}), false));
    d.input(Input::Scroll { dx: 0.0, dy: 1500.0 });
    let set = json!([{"op": "set", "id": 2, "props": {"count": 20}}]);
    d.call(request(11, "commit", json!({"window": window, "ops": set}), false));
    assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(300.0), "20 rows of 20, in a view of 100");
}

#[test]
fn a_virtual_list_whose_count_comes_later_reports_rows_at_once() {
    // An app's list of what it hasn't loaded yet starts empty; the rows to
    // make must follow the count, with no input or other call needed.
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "vlist", "props": {"row_height": 20, "h": 100}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(events(&d.call(request(8, "commit", json!({"window": window, "ops": ops}), false))).is_empty());
    let set = json!([{"op": "set", "id": 2, "props": {"count": 3}}]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
    assert_eq!(events(&out), [(2, "range".into(), json!([0, 2]))]);
}

#[test]
fn a_virtual_lists_rows_span_the_list() {
    // A list sized only by growing, and a row that is a stack: a spacer that
    // grows pushes the row's last label to the list's right edge.
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 3, "type": "vlist", "props": {"count": 1, "row_height": 30, "grow": 1}},
            {"op": "create", "id": 4, "type": "hstack", "props": {"index": 0}},
            {"op": "create", "id": 5, "type": "label", "props": {"text": "Title"}},
            {"op": "create", "id": 6, "type": "label", "props": {"text": "", "grow": 1}},
            {"op": "create", "id": 7, "type": "label", "props": {"text": "3:59"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 4, "index": 0},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "insert", "parent": 4, "child": 6, "index": 1},
            {"op": "insert", "parent": 4, "child": 7, "index": 2}
        ]),
    );
    d.relayout();
    let rects = d.scene.screen_rects();
    let (list, row, time) =
        (rects[&global(&d, w, 3)].0, rects[&global(&d, w, 4)].0, rects[&global(&d, w, 7)].0);
    assert!(list.w > 300.0, "{list:?}");
    assert_eq!((row.w, row.h), (list.w, 30.0));
    assert!((time.x + time.w - (list.x + list.w)).abs() < 1.0, "time {time:?} in list {list:?}");
}

#[test]
fn dialogs_block_the_rest_of_their_window_and_escape_cancels() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "Behind"}},
            {"op": "create", "id": 4, "type": "dialog", "props": {"w": 200}},
            {"op": "create", "id": 5, "type": "button", "props": {"label": "OK"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 1, "child": 4, "index": 1},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "listen", "id": 3, "events": ["click"]},
            {"op": "listen", "id": 5, "events": ["click"]}
        ]),
    );
    let behind = global(&d, w, 3);
    let ok = global(&d, w, 5);
    let at = center(&mut d, behind);
    let got = events(&click(&mut d, at));
    assert!(got.is_empty(), "blocked by the dialog: {got:?} at {at:?}");
    let at = center(&mut d, ok);
    assert_eq!(events(&click(&mut d, at)), [(5, "click".into(), Value::Null)]);
    assert_eq!(events(&key(&mut d, Key::Escape)), [(4, "cancel".into(), Value::Null)]);
}

/// A dialog deep in the window's layout, as an app builds one beside its
/// content: its selects and text fields still take presses.
#[test]
fn widgets_in_a_nested_dialog_take_presses() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 3, "type": "label", "props": {"text": "Content", "grow": 1}},
            {"op": "create", "id": 4, "type": "dialog", "props": {"w": 300}},
            {"op": "create", "id": 5, "type": "vstack", "props": {}},
            {"op": "create", "id": 6, "type": "hstack", "props": {}},
            {"op": "create", "id": 7, "type": "select", "props": {"options": ["A", "B"], "value": "A"}},
            {"op": "create", "id": 8, "type": "text_field", "props": {}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "insert", "parent": 5, "child": 6, "index": 0},
            {"op": "insert", "parent": 6, "child": 7, "index": 0},
            {"op": "insert", "parent": 5, "child": 8, "index": 1}
        ]),
    );
    let field = global(&d, w, 8);
    let at = center(&mut d, field);
    click(&mut d, at);
    assert_eq!(d.focus, Some(field), "the text field takes the focus");
    let select = global(&d, w, 7);
    let at = center(&mut d, select);
    click(&mut d, at);
    assert!(d.menu.is_some(), "the select opens");
}

#[test]
fn split_dividers_drag_and_windows_resize_maximize_and_change_workspace() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.5}},
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 4, "type": "vstack", "props": {}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]),
    );
    let split = global(&d, w, 2);
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&split];
    let divider = r.x + prop(&d, split, "_divider").as_f64().unwrap() as f32 + DIVIDER / 2.0;
    d.input(Input::MotionTo { x: divider, y: r.y + 50.0 });
    d.input(Input::Button { pressed: true });
    let out = d.input(Input::MotionTo { x: r.x + r.w * 0.25, y: r.y + 50.0 }).1;
    d.input(Input::Button { pressed: false });
    assert_eq!(events(&out), [(2, "change".into(), json!(0.25))]);

    // Resize from the bottom-right corner: the app hears the new size as it
    // changes (at most every LIVE_RESIZE), and nothing more on letting go when
    // it already knows it.
    let frame = d.apps.frame_of(w).unwrap();
    let f = d.scene.local_rect(frame).unwrap();
    let grip = (f.x + f.w - 1.0, f.y + f.h - 1.0);
    d.input(Input::MotionTo { x: grip.0, y: grip.1 });
    d.input(Input::Button { pressed: true });
    let moving = d.input(Input::MotionTo { x: grip.0 + 100.0, y: grip.1 + 50.0 }).1;
    assert_eq!(moving.len(), 1);
    assert!(
        matches!(&moving[0], Out::Part { data, .. } if data["kind"] == "resized" && data["width"] == 500)
    );
    let done = d.input(Input::Button { pressed: false }).1;
    assert!(done.is_empty(), "{done:?}");

    // Ctrl+Alt+Up maximizes the top window.
    let out = d.input(Input::Key { key: Key::Up, mods: Mods { ctrl: true, alt: true, ..Mods::default() } }).1;
    assert!(matches!(&out[..], [Out::Part { data, .. }] if data["width"] == 1280));

    // Workspaces: moving the window to 2 hides it; switching shows it.
    let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
    d.input(Input::Key { key: Key::Char('@'), mods: Mods { shift: true, ..ctrl_alt } });
    assert_eq!(prop(&d, frame, "hidden"), true);
    d.input(Input::Key { key: Key::Right, mods: ctrl_alt });
    assert_eq!(d.workspace, 2);
    assert_eq!(prop(&d, frame, "hidden"), false);
    assert_eq!(d.apps.workspace, 2, "new windows open here");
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

/// Where the drop line is, on screen, if it shows.
fn drop_line(d: &mut Desktop) -> Option<Rect> {
    d.relayout();
    d.scene.screen_rects().get(&(DROP + 2)).map(|r| r.0)
}

fn press_at(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
    let mut out = d.input(Input::MotionTo { x, y }).1;
    out.extend(d.input(Input::Button { pressed: true }).1);
    out
}

fn move_to(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
    d.input(Input::MotionTo { x, y }).1
}

fn reorders(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "reorder").map(|(_, _, v)| v).collect()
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

fn selections(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "selection").map(|(_, _, v)| v).collect()
}

fn activations(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "activate").map(|(_, _, v)| v).collect()
}

fn with_mods(d: &mut Desktop, mods: Mods, at: (f32, f32)) -> Vec<Out> {
    d.input(Input::Modifiers(mods));
    let out = click(d, at);
    d.input(Input::Modifiers(Mods::default()));
    out
}

#[test]
fn clicks_select_rows_shift_extends_command_toggles_and_a_double_click_activates() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    assert_eq!(selections(&click(&mut d, row_at(r, 2))), [json!([[2, 2]])]);
    assert_eq!(prop(&d, list, "_focus"), json!(true), "the list takes the focus");
    let shift = Mods { shift: true, ..Mods::default() };
    assert_eq!(selections(&with_mods(&mut d, shift, row_at(r, 4))), [json!([[2, 4]])]);
    let cmd = Mods { logo: true, ..Mods::default() };
    assert_eq!(selections(&with_mods(&mut d, cmd, row_at(r, 0))), [json!([[0, 0], [2, 4]])]);
    assert_eq!(selections(&with_mods(&mut d, cmd, row_at(r, 3))), [json!([[0, 0], [2, 2], [4, 4]])]);
    // A second press on the same row soon after activates it, and leaves
    // the selection as the first press made it.
    assert_eq!(selections(&click(&mut d, row_at(r, 5))), [json!([[5, 5]])]);
    let out = click(&mut d, row_at(r, 5));
    assert_eq!((activations(&out), selections(&out)), (vec![json!(5)], vec![]));
    // Below the last row made, but within the 50: still a row.
    assert_eq!(selections(&click(&mut d, row_at(r, 7))), [json!([[7, 7]])]);
}

fn right_click(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
    let mut out = d.input(Input::MotionTo { x, y }).1;
    out.extend(d.input(Input::Secondary { pressed: true }).1);
    out.extend(d.input(Input::Secondary { pressed: false }).1);
    out
}

fn contexts(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == "context").map(|(_, _, v)| v).collect()
}

#[test]
fn a_right_click_opens_the_context_menu_at_the_pointer_and_reports_the_choice() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    d.set(list, json!({"context_menu": ["Play next", "Add to Up Next", "Remove"]}));
    let r = list_rect(&mut d, list);
    let at = row_at(r, 1);
    assert!(contexts(&right_click(&mut d, at)).is_empty(), "nothing chosen yet");
    let m = d.menu.as_ref().expect("the menu opens").rect;
    assert_eq!((m.x, m.y), at, "at the pointer");
    // Clicking an item chooses it, telling the list's app.
    let out = click(&mut d, (m.x + 20.0, m.y + 4.0 + 1.5 * ROW));
    assert_eq!(contexts(&out), [json!("Add to Up Next")]);
    assert!(d.menu.is_none());

    // Held, dragged to an item and let go: that chooses too.
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.input(Input::Secondary { pressed: true });
    let m = d.menu.as_ref().expect("open").rect;
    d.input(Input::MotionTo { x: m.x + 20.0, y: m.y + 4.0 + 2.5 * ROW });
    let out = d.input(Input::Secondary { pressed: false }).1;
    assert_eq!(contexts(&out), [json!("Remove")]);

    // Escape closes it, choosing nothing; and where there's no menu, none opens.
    right_click(&mut d, at);
    assert!(contexts(&key(&mut d, Key::Escape)).is_empty());
    assert!(d.menu.is_none());
    d.set(list, json!({"context_menu": []}));
    right_click(&mut d, at);
    assert!(d.menu.is_none(), "an empty menu doesn't open");
}

#[test]
fn a_right_click_selects_an_unselected_row_but_keeps_a_selection_it_is_in() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    d.set(list, json!({"context_menu": ["Play next"]}));
    let r = list_rect(&mut d, list);
    assert_eq!(selections(&right_click(&mut d, row_at(r, 2))), [json!([[2, 2]])], "selects the row");
    assert!(d.menu.is_some(), "and opens the menu");
    d.close_menu();
    let shift = Mods { shift: true, ..Mods::default() };
    with_mods(&mut d, shift, row_at(r, 4));
    assert!(selections(&right_click(&mut d, row_at(r, 3))).is_empty(), "inside the selection: kept");
    assert_eq!(prop(&d, list, "_selected"), json!([[2, 4]]));
    d.close_menu();
    assert_eq!(
        selections(&right_click(&mut d, row_at(r, 0))),
        [json!([[0, 0]])],
        "outside it: just that row"
    );
}

/// A sidebar list (app id 4: five rows of 20, rows 1 and 2 taking drops)
/// beside a list of songs (app id 2: 50 rows of 20, selectable, drag-out).
fn sidebar_and_songs(d: &mut Desktop) -> (NodeId, NodeId) {
    d.scene.set_reduce_motion(true);
    let mut ops = vec![
        json!({"op": "create", "id": 3, "type": "hstack", "props": {"padding": 10, "gap": 10}}),
        json!({"op": "create", "id": 4, "type": "vlist", "props": {
            "count": 5, "row_height": 20, "w": 100, "h": 100, "selectable": "single", "drop_rows": [1, 2]}}),
        json!({"op": "create", "id": 2, "type": "vlist", "props": {
            "count": 50, "row_height": 20, "w": 240, "h": 200, "selectable": "multiple", "drag_out": true}}),
        json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 4, "index": 0}),
        json!({"op": "insert", "parent": 3, "child": 2, "index": 1}),
    ];
    for i in 0..5u64 {
        ops.push(json!({"op": "create", "id": 20 + i, "type": "label", "props": {"text": format!("List {i}"), "index": i}}));
        ops.push(json!({"op": "insert", "parent": 4, "child": 20 + i, "index": i}));
    }
    for i in 0..6u64 {
        ops.push(json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Song {i}"), "index": i}}));
        ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
    }
    let w = open(d, 7, Value::Array(ops));
    d.relayout();
    (global(d, w, 4), global(d, w, 2))
}

/// The middle of row `i` of a list with no header at `r`, 20 pixels a row.
fn plain_row(r: Rect, i: usize) -> (f32, f32) {
    (r.x + 40.0, r.y + 20.0 * i as f32 + 10.0)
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

fn drops(out: &[Out]) -> Vec<(NodeId, Value)> {
    events(out).into_iter().filter(|(_, e, _)| e == "drop").map(|(n, _, v)| (n, v)).collect()
}

#[test]
fn a_selection_drags_onto_another_lists_row_and_that_list_hears_the_drop() {
    let mut d = desk();
    let (side, songs) = sidebar_and_songs(&mut d);
    let (b, s) = (list_rect(&mut d, side), list_rect(&mut d, songs));
    click(&mut d, plain_row(s, 1));
    with_mods(&mut d, Mods { shift: true, ..Mods::default() }, plain_row(s, 3));

    // Pressing inside the selection keeps it, so all of it can be dragged.
    d.input(Input::MotionTo { x: plain_row(s, 2).0, y: plain_row(s, 2).1 });
    assert!(selections(&d.input(Input::Button { pressed: true }).1).is_empty());
    assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]));
    let target = plain_row(b, 1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        let (x, y) = plain_row(s, 2);
        d.input(Input::MotionTo { x: x + (target.0 - x) * t, y: y + (target.1 - y) * t });
    }
    let outline = d.scene.screen_rects()[&(DROP + 1)].0;
    assert!(outline.contains(target.0, target.1), "the row it would drop on shows: {outline:?}");
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(drops(&out), [(4, json!({"row": 1, "source": 2}))]);
    assert!(reorders(&out).is_empty() && selections(&out).is_empty());
    assert!(d.scene.node(DROP).is_none(), "the outline goes");
    assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]), "the songs stay selected");
    assert_eq!(d.focus, Some(songs), "and their list keeps the focus");
}

#[test]
fn rows_that_take_no_drops_and_escape_drop_nothing() {
    let mut d = desk();
    let (side, songs) = sidebar_and_songs(&mut d);
    let (b, s) = (list_rect(&mut d, side), list_rect(&mut d, songs));
    let out = drag(&mut d, plain_row(s, 0), plain_row(b, 0));
    assert!(drops(&out).is_empty(), "row 0 takes no drops");
    assert!(drops(&drag(&mut d, plain_row(s, 0), plain_row(s, 4))).is_empty(), "nor the list itself");

    d.input(Input::MotionTo { x: plain_row(s, 0).0, y: plain_row(s, 0).1 });
    d.input(Input::Button { pressed: true });
    d.input(Input::MotionTo { x: plain_row(b, 2).0, y: plain_row(b, 2).1 });
    assert!(d.scene.node(DROP).is_some());
    key(&mut d, Key::Escape);
    assert!(d.scene.node(DROP).is_none(), "Escape cancels");
    assert!(drops(&d.input(Input::Button { pressed: false }).1).is_empty());
}

#[test]
fn a_click_inside_a_selection_of_a_drag_out_list_selects_just_that_row_on_letting_go() {
    let mut d = desk();
    let (_, songs) = sidebar_and_songs(&mut d);
    let s = list_rect(&mut d, songs);
    click(&mut d, plain_row(s, 1));
    with_mods(&mut d, Mods { shift: true, ..Mods::default() }, plain_row(s, 3));
    d.input(Input::MotionTo { x: plain_row(s, 2).0, y: plain_row(s, 2).1 });
    d.input(Input::Button { pressed: true });
    assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]), "not yet");
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(selections(&out), [json!([[2, 2]])]);
}

#[test]
fn a_menu_opened_near_the_bottom_of_the_screen_goes_up_to_stay_on_it() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let items: Vec<String> = (0..6).map(|i| format!("Item {i}")).collect();
    d.set(list, json!({"context_menu": items}));
    let r = list_rect(&mut d, list);
    // Move the window down so its rows are near the bottom of the screen.
    let frame = d.apps.frame_of(d.apps.windows().next().unwrap()).unwrap();
    d.set(frame, json!({"y": 800.0 - r.h - 60.0}));
    let r = list_rect(&mut d, list);
    right_click(&mut d, row_at(r, 5));
    let m = d.menu.as_ref().expect("open").rect;
    assert!(m.y + m.h <= 800.0, "on screen: {m:?}");
}

#[test]
fn keys_move_through_a_focused_list_and_keep_the_row_in_view() {
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 1));
    assert_eq!(selections(&key(&mut d, Key::Down)), [json!([[2, 2]])]);
    let shift = Mods { shift: true, ..Mods::default() };
    key_with(&mut d, Key::Down, shift);
    let out = d.input(Input::Key { key: Key::Down, mods: shift }).1;
    assert_eq!(selections(&out), [json!([[2, 4]])]);
    let out = d.input(Input::Key { key: Key::Char('a'), mods: Mods { logo: true, ..Mods::default() } }).1;
    assert_eq!(selections(&out), [json!([[0, 49]])], "Command-A selects every row, made or not");
    assert_eq!(activations(&key(&mut d, Key::Enter)), [json!(4)], "Enter plays the row the keyboard is on");
    // End goes to the last row, scrolling it into view: 50 rows of 20 in
    // 200 - 28 pixels of rows.
    assert_eq!(selections(&key(&mut d, Key::End)), [json!([[49, 49]])]);
    assert_eq!(prop(&d, list, "_scroll"), json!(1000.0 - (200.0 - table::HEADER)));
    key(&mut d, Key::Home);
    assert_eq!(prop(&d, list, "_scroll"), json!(0.0));
}

#[test]
fn an_apps_late_echo_of_a_selection_leaves_it_but_a_new_one_replaces_it() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 1));
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    let set = |d: &mut Desktop, v: Value| {
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"selected": v}}]});
        d.call(request(9, "commit", ops, false));
    };
    set(&mut d, json!([[1, 1]]));
    assert_eq!(prop(&d, list, "_selected"), json!([[3, 3]]), "an old echo changes nothing");
    set(&mut d, json!([[2, 2]]));
    set(&mut d, json!([[3, 3]]));
    assert_eq!(prop(&d, list, "_selected"), json!([[3, 3]]));
    set(&mut d, json!([[10, 12]]));
    assert_eq!(prop(&d, list, "_selected"), json!([[10, 12]]), "the app's own selection");
}

#[test]
fn a_selection_the_app_chooses_is_scrolled_into_view() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let set = |d: &mut Desktop, props: Value| {
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": props}]});
        d.call(request(9, "commit", ops, false));
        d.relayout();
    };
    let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
    let view = table::body(list_rect(&mut d, list), &d.scene.node(list).unwrap().props).h as f64;
    // Row 30 is far below: it's scrolled to, just enough to show it at the bottom.
    set(&mut d, json!({"selected": [[30, 30]]}));
    assert_eq!(scrolled(&d), 31.0 * 20.0 - view);
    assert_eq!(prop(&d, list, "_reveal_row"), Value::Null, "done once, not kept");
    // A row already showing doesn't move the list.
    let before = scrolled(&d);
    set(&mut d, json!({"selected": [[28, 28]]}));
    assert_eq!(scrolled(&d), before);
    // One above it: scrolled up, to show it at the top.
    set(&mut d, json!({"selected": [[2, 4]]}));
    assert_eq!(scrolled(&d), 40.0);
    // Scrolled to a row the app asks for, that one wins.
    set(&mut d, json!({"selected": [[45, 45]], "scroll_to_row": 10}));
    assert_eq!(scrolled(&d), 200.0);
    // No selection: nothing to show.
    set(&mut d, json!({"selected": []}));
    assert_eq!(scrolled(&d), 200.0);
}

#[test]
fn a_selection_the_user_made_isnt_scrolled_back_to_by_the_apps_echo() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 1));
    // The user scrolls the selected row out of view, then the app repeats
    // the selection it heard: the list stays where the user put it.
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 60.0 });
    d.input(Input::Scroll { dx: 0.0, dy: 300.0 });
    d.relayout();
    let scrolled = prop(&d, list, "_scroll");
    assert!(scrolled.as_f64().unwrap_or(0.0) > 100.0, "{scrolled}");
    let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"selected": [[1, 1]]}}]});
    d.call(request(9, "commit", ops, false));
    d.relayout();
    assert_eq!(prop(&d, list, "_scroll"), scrolled);
}

#[test]
fn a_tree_hears_left_and_right_and_its_apps_selection_moves_the_keyboard() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let set = |d: &mut Desktop, props: Value| {
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": props}]});
        d.call(request(9, "commit", ops, false));
    };
    set(&mut d, json!({"tree": true}));
    let r = list_rect(&mut d, list);
    click(&mut d, row_at(r, 3));
    let expands = |out: &[Out]| -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "expand").map(|(_, _, v)| v).collect()
    };
    assert_eq!(expands(&key(&mut d, Key::Right)), vec![json!([3, true])]);
    assert_eq!(expands(&key(&mut d, Key::Left)), vec![json!([3, false])]);
    assert_eq!(prop(&d, list, "_scroll_x"), Value::Null, "a tree doesn't scroll sideways on them");
    // The app moves to the row's parent: the arrows go on from there.
    set(&mut d, json!({"selected": [[1, 1]]}));
    assert_eq!(prop(&d, list, "_cursor_row"), json!(1));
    assert_eq!(selections(&key(&mut d, Key::Down)), vec![json!([[2, 2]])]);
    assert_eq!(expands(&key(&mut d, Key::Right)), vec![json!([2, true])]);
}

#[test]
fn a_table_narrower_than_its_columns_scrolls_sideways() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10, "align": "start"}},
        {"op": "create", "id": 2, "type": "vlist", "props": {
            "count": 3, "row_height": 20, "h": 120, "w": 150, "selectable": "single",
            "columns": [
                {"key": "n", "title": "#", "width": 40},
                {"key": "title", "title": "Title", "width": 120, "grow": 1},
                {"key": "time", "title": "Time", "width": 60},
            ]}},
        {"op": "create", "id": 10, "type": "hstack", "props": {"index": 0}},
        {"op": "create", "id": 100, "type": "label", "props": {"text": "1"}},
        {"op": "create", "id": 200, "type": "label", "props": {"text": "Song", "truncate": true}},
        {"op": "create", "id": 300, "type": "label", "props": {"text": "3:30"}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 10, "index": 0},
        {"op": "insert", "parent": 10, "child": 100, "index": 0},
        {"op": "insert", "parent": 10, "child": 200, "index": 1},
        {"op": "insert", "parent": 10, "child": 300, "index": 2}
    ]);
    let w = open(&mut d, 7, ops);
    let list = global(&d, w, 2);
    let r = list_rect(&mut d, list);
    assert_eq!(r.w, 150.0);
    let time = |d: &mut Desktop| {
        d.relayout();
        d.scene.screen_rects()[&global(d, w, 300)].0.x - r.x
    };
    // The columns are 220 wide in all: the time column starts past the edge.
    assert_eq!(time(&mut d), 168.0);
    move_to(&mut d, (r.x + 50.0, r.y + 50.0));
    d.input(Input::Scroll { dx: 30.0, dy: 2.0 });
    assert_eq!(prop(&d, list, "_scroll_x"), json!(30.0), "a trackpad's sideways scroll");
    assert_eq!(time(&mut d), 138.0, "the rows move with it");
    d.input(Input::Modifiers(Mods { shift: true, ..Mods::default() }));
    d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
    d.input(Input::Modifiers(Mods::default()));
    assert_eq!(
        prop(&d, list, "_scroll_x"),
        json!(70.0),
        "Shift turns the wheel sideways, as far as the columns go"
    );
    // The header moves too: its right end is now the Time column's.
    assert_eq!(
        table::header_hit(&d.scene.node(list).unwrap().props, r, r.x + 140.0, r.y + 5.0),
        Some(table::Hit::Title(2))
    );
    // Left and Right scroll a focused table.
    click(&mut d, (r.x + 50.0, r.y + table::HEADER + 10.0));
    key(&mut d, Key::Left);
    assert_eq!(prop(&d, list, "_scroll_x"), json!(22.0));
    // The thumb along the bottom drags; pressing the track jumps there.
    let bottom = r.y + r.h - 4.0;
    press_at(&mut d, (r.x + 145.0, bottom));
    assert_eq!(prop(&d, list, "_thumb_x"), json!("active"));
    assert_eq!(prop(&d, list, "_scroll_x"), json!(70.0));
    move_to(&mut d, (r.x - 50.0, bottom));
    d.input(Input::Button { pressed: false });
    assert_eq!((prop(&d, list, "_scroll_x"), prop(&d, list, "_thumb_x")), (json!(0.0), Value::Null));
    assert_eq!(prop(&d, list, "_selected"), json!([[0, 0]]), "presses on the scrollbar select nothing");
    // Narrower columns that fit bring it back.
    d.input(Input::Scroll { dx: 50.0, dy: 0.0 });
    let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"columns": [{"key": "n", "title": "#", "width": 40}]}}]});
    d.call(request(9, "commit", ops, false));
    d.relayout();
    assert_eq!(prop(&d, list, "_scroll_x"), json!(0.0));
}

#[test]
fn a_tables_cells_fill_its_columns_and_its_header_sorts_and_resizes_them() {
    let mut d = desk();
    let (w, list) = song_table(&mut d);
    let r = list_rect(&mut d, list);
    let cell = |d: &mut Desktop, app_id: NodeId| {
        d.relayout();
        d.scene.screen_rects()[&global(d, w, app_id)].0
    };
    // 40 + (grow) + 60 across the list, each cell inset 8 either side.
    let (n, title, time) = (cell(&mut d, 100), cell(&mut d, 200), cell(&mut d, 300));
    assert_eq!((n.x - r.x, n.w), (8.0, 24.0));
    assert_eq!((title.x - r.x, title.w), (48.0, r.w - 100.0 - 16.0));
    assert_eq!((time.x - r.x, time.w), (r.w - 60.0 + 8.0, 44.0));
    assert_eq!(cell(&mut d, 10).y, r.y + table::HEADER, "rows start below the header");

    // Clicking a sortable title asks the app to sort by it; others do nothing.
    let header = |x: f32| (r.x + x, r.y + table::HEADER / 2.0);
    let sorts = |out: &[Out]| {
        events(out).into_iter().filter(|(_, e, _)| e == "sort").map(|(_, _, v)| v).collect::<Vec<_>>()
    };
    assert_eq!(sorts(&click(&mut d, header(r.w - 30.0))), [json!("time")]);
    assert_eq!(sorts(&click(&mut d, header(20.0))), Vec::<Value>::new());
    // Pressed and dragged off the title before letting go: no sort.
    press_at(&mut d, header(100.0));
    assert_eq!(prop(&d, list, "_header_pressed"), json!(1));
    move_to(&mut d, (r.x + 100.0, r.y + 120.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert!(sorts(&out).is_empty());
    assert_eq!(prop(&d, list, "_header_pressed"), Value::Null);

    // Dragging the divider after # widens it, and the title column, which
    // takes what's left, gives way; the app hears once, at the end.
    press_at(&mut d, header(40.0));
    let out = move_to(&mut d, (r.x + 70.0, r.y + 10.0));
    assert!(events(&out).is_empty());
    assert_eq!((cell(&mut d, 100).w, cell(&mut d, 200).x - r.x), (54.0, 78.0));
    let out = d.input(Input::Button { pressed: false }).1;
    let widths: Vec<_> =
        events(&out).into_iter().filter(|(_, e, _)| e == "columns").map(|(_, _, v)| v).collect();
    assert_eq!(widths, [json!({"n": 70.0, "title": 120.0, "time": 60.0})]);
    // New columns from the app replace the widths dragged.
    let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"columns": [{"key": "n", "title": "#", "width": 50}]}}]});
    d.call(request(9, "commit", ops, false));
    assert_eq!(prop(&d, list, "_widths"), Value::Null);
    assert_eq!(cell(&mut d, 100).w, 34.0);
}

#[test]
fn dragging_a_lists_row_moves_it_and_the_app_hears_once_on_drop() {
    let mut d = desk();
    let (_, list) = reorderable(&mut d);
    let r = list_rect(&mut d, list);
    // Hold row 1 by its blank part, away from its button.
    let x = r.x + r.w - 60.0;
    let out = press_at(&mut d, (x, r.y + 30.0));
    assert!(events(&out).is_empty(), "{out:?}");
    // A small wobble is still a click, not a drag.
    move_to(&mut d, (x, r.y + 32.0));
    assert!(d.scene.node(DROP).is_none());
    // Down past row 3's middle: the line shows below row 2, where the row will
    // go, and the app hears nothing while the drag goes on.
    let mut out = move_to(&mut d, (x, r.y + 50.0));
    out.extend(move_to(&mut d, (x, r.y + 62.0)));
    assert!(events(&out).is_empty(), "nothing to the app mid-drag: {out:?}");
    let line = drop_line(&mut d).expect("the drop line shows");
    assert!((line.y + line.h / 2.0 - (r.y + 60.0)).abs() < 0.5, "between rows 2 and 3: {line:?} in {r:?}");
    let outline = d.scene.screen_rects()[&(DROP + 1)].0;
    assert_eq!((outline.y, outline.h), (r.y + 20.0, 20.0), "the row being dragged is outlined");
    // Next to where it started, it wouldn't move: no line.
    move_to(&mut d, (x, r.y + 38.0));
    assert!(drop_line(&mut d).is_none());
    assert!(d.scene.node(DROP + 1).is_some(), "still dragging");
    // Up above row 0, and let go: one event, and the indicator goes.
    move_to(&mut d, (x, r.y + 4.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(reorders(&out), [json!([1, 0])]);
    assert!(d.scene.node(DROP).is_none());
    // Dropped next to itself: nothing to tell.
    press_at(&mut d, (x, r.y + 50.0));
    move_to(&mut d, (x, r.y + 58.0));
    assert!(reorders(&d.input(Input::Button { pressed: false }).1).is_empty());
}

/// A table of draggable "cards": 5 and 6 in pile "a" (6 on 5, lower down),
/// 7 in pile "b", each a drop target for its pile, sliding when moved.
fn card_table(d: &mut Desktop) -> u64 {
    let slide = json!({"x": [180, "ease-out"], "y": [180, "ease-out"]});
    let card = |id: u64, pile: &str, rank: u32, x: u32, y: u32| {
        json!({"op": "create", "id": id, "type": "rect", "props": {
            "x": x, "y": y, "w": 50, "h": 70, "color": "#ffffff",
            "drag": {"group": pile, "rank": rank}, "drop_target": pile, "transition": slide}})
    };
    open(
        d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "group", "props": {"w": 300, "h": 250}},
            card(5, "a", 0, 10, 10),
            card(6, "a", 1, 10, 30),
            card(7, "b", 0, 100, 10),
            {"op": "create", "id": 8, "type": "rect", "props": {"x": 200, "y": 10, "w": 50, "h": 70, "drop_target": "c"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 8, "index": 0},
            {"op": "insert", "parent": 2, "child": 5, "index": 1},
            {"op": "insert", "parent": 2, "child": 6, "index": 2},
            {"op": "insert", "parent": 2, "child": 7, "index": 3},
            {"op": "listen", "id": 5, "events": ["click"]},
            {"op": "listen", "id": 6, "events": ["click"]},
            {"op": "listen", "id": 7, "events": ["click"]}
        ]),
    )
}

/// Where on screen the top 10 pixels of card `id` are (the part card 6 doesn't cover).
fn card_top(d: &mut Desktop, w: u64, id: NodeId) -> (f32, f32) {
    let node = global(d, w, id);
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&node];
    (r.x + 25.0, r.y + 10.0)
}

fn xy(d: &Desktop, node: NodeId) -> (f64, f64) {
    (prop(d, node, "x").as_f64().unwrap(), prop(d, node, "y").as_f64().unwrap())
}

#[test]
fn a_dragged_node_takes_the_ones_above_it_and_its_app_hears_where_it_was_dropped() {
    let mut d = desk();
    let w = card_table(&mut d);
    let [c5, c6, c7] = [5, 6, 7].map(|id| global(&d, w, id));
    let group = d.scene.parent(c5).unwrap();
    let at = card_top(&mut d, w, 5);
    press_at(&mut d, at);
    assert_eq!(prop(&d, c5, "pressed"), true);
    move_to(&mut d, (at.0 + 2.0, at.1 + 2.0));
    assert_eq!(xy(&d, c5), (10.0, 10.0), "two pixels is still a click");
    move_to(&mut d, (at.0 + 90.0, at.1 + 5.0));
    assert_eq!(prop(&d, c5, "pressed"), false, "the drag took the press");
    assert_eq!(xy(&d, c5), (100.0, 15.0), "it follows the pointer, not sliding");
    assert_eq!(xy(&d, c6), (100.0, 35.0), "and takes the card on it");
    assert_eq!(xy(&d, c7), (100.0, 10.0), "but not another pile's");
    assert!(!d.scene.animating());
    let children = &d.scene.node(group).unwrap().children;
    assert_eq!(&children[2..], [c5, c6], "drawn over the rest");
    // Let go over pile "b": its app hears that, once, and no click.
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), [(5, "drag_drop".into(), json!({"target": "b"}))]);
    let children = &d.scene.node(group).unwrap().children;
    assert_eq!(&children[1..], [c5, c6, c7], "back in their places among the rest");
    assert_eq!(xy(&d, c5), (100.0, 15.0), "waiting where it was let go for the app's answer");
    // The app's answer: the cards go to pile "b", sliding from where they were let go.
    commit(
        &mut d,
        50,
        w,
        json!([{"op": "set", "id": 5, "props": {"x": 100, "y": 30}}, {"op": "set", "id": 6, "props": {"x": 100, "y": 50}}]),
    );
    assert_eq!(xy(&d, c5), (100.0, 30.0));
    assert_eq!(xy(&d, c6), (100.0, 50.0));
    assert!(d.scene.animating(), "sliding there");
    assert!(d.scene.overridden(c5).is_none(), "nothing of the drag is left on it");
}

#[test]
fn dropped_nodes_the_app_doesnt_move_slide_back_and_a_set_during_the_drag_waits() {
    let mut d = desk();
    let w = card_table(&mut d);
    let c6 = global(&d, w, 6);
    let at = card_top(&mut d, w, 6);
    press_at(&mut d, at);
    move_to(&mut d, (at.0 + 200.0, at.1));
    assert_eq!(xy(&d, c6), (210.0, 30.0));
    // The app moves it mid-drag: that waits until the drag is over.
    commit(&mut d, 50, w, json!([{"op": "set", "id": 6, "props": {"y": 32}}]));
    assert_eq!(xy(&d, c6), (210.0, 30.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), [(6, "drag_drop".into(), json!({"target": "c"}))], "a target that isn't a card");
    // No answer: after a while it slides back, to the place the app gave it.
    d.tick(Instant::now() + SETTLE + Duration::from_millis(10));
    assert_eq!(xy(&d, c6), (10.0, 32.0));
    assert!(d.scene.animating());
}

#[test]
fn letting_go_over_nothing_names_no_target_and_escape_cancels_a_drag() {
    let mut d = desk();
    let w = card_table(&mut d);
    let c7 = global(&d, w, 7);
    let at = card_top(&mut d, w, 7);
    press_at(&mut d, at);
    move_to(&mut d, (at.0, at.1 + 150.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), [(7, "drag_drop".into(), json!({"target": null}))]);
    assert_eq!(xy(&d, c7), (100.0, 160.0), "waiting for the app");
    // No answer: it slides back.
    let now = Instant::now();
    d.tick(now + SETTLE + Duration::from_millis(10));
    d.tick(now + Duration::from_secs(2));
    assert_eq!(xy(&d, c7), (100.0, 10.0));
    let at = card_top(&mut d, w, 7);
    // Escape: it slides back, and letting go is neither a drop nor a click.
    press_at(&mut d, at);
    move_to(&mut d, (at.0 + 60.0, at.1 + 60.0));
    assert_ne!(xy(&d, c7), (100.0, 10.0));
    assert!(events(&key(&mut d, Key::Escape)).is_empty());
    assert_eq!(xy(&d, c7), (100.0, 10.0));
    assert!(d.scene.animating(), "sliding back");
    let out = d.input(Input::Button { pressed: false }).1;
    assert!(events(&out).is_empty(), "{out:?}");
    // A press that doesn't move is a click, as before.
    d.tick(Instant::now() + Duration::from_secs(2));
    let at = card_top(&mut d, w, 7);
    let out = click(&mut d, at);
    assert_eq!(events(&out), [(7, "click".into(), Value::Null)]);
}

#[test]
fn a_rows_button_clicks_when_let_go_and_drags_the_row_when_moved() {
    let mut d = desk();
    let (w, list) = reorderable(&mut d);
    let r = list_rect(&mut d, list);
    let button = global(&d, w, 100);
    let at = center(&mut d, button);
    let out = click(&mut d, at);
    assert_eq!(events(&out), [(100, "click".into(), Value::Null)], "a click is a click");
    // Pressed, then dragged down to below row 3: the row moves; no click.
    press_at(&mut d, at);
    assert_eq!(prop(&d, button, "pressed"), true);
    move_to(&mut d, (at.0, r.y + 50.0));
    assert_eq!(prop(&d, button, "pressed"), false, "the drag took the press");
    assert_eq!(d.focus, None, "and the focus the press gave the button");
    move_to(&mut d, (at.0, r.y + 78.0));
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(events(&out), [(2, "reorder".into(), json!([0, 3]))]);
}

#[test]
fn escape_cancels_dragging_a_row_and_other_lists_dont_drag() {
    let mut d = desk();
    let (w, list) = reorderable(&mut d);
    let r = list_rect(&mut d, list);
    let x = r.x + r.w - 60.0;
    press_at(&mut d, (x, r.y + 10.0));
    move_to(&mut d, (x, r.y + 62.0));
    assert!(drop_line(&mut d).is_some());
    assert!(events(&key(&mut d, Key::Escape)).is_empty());
    assert!(d.scene.node(DROP).is_none(), "the indicator goes");
    // Moving on and letting go does nothing more.
    let mut out = move_to(&mut d, (x, r.y + 90.0));
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert!(reorders(&out).is_empty(), "{out:?}");
    assert!(d.scene.node(DROP).is_none());
    // A list that doesn't ask can't be reordered.
    let set = json!([{"op": "set", "id": 2, "props": {"reorder": false}}]);
    d.call(request(9, "commit", json!({"window": w, "ops": set}), false));
    press_at(&mut d, (x, r.y + 10.0));
    move_to(&mut d, (x, r.y + 62.0));
    assert!(d.scene.node(DROP).is_none());
    assert!(reorders(&d.input(Input::Button { pressed: false }).1).is_empty());
    // A list that goes away mid-drag takes the drag with it.
    let set = json!([{"op": "set", "id": 2, "props": {"reorder": true}}]);
    d.call(request(10, "commit", json!({"window": w, "ops": set}), false));
    press_at(&mut d, (x, r.y + 10.0));
    move_to(&mut d, (x, r.y + 62.0));
    assert!(drop_line(&mut d).is_some());
    let gone = json!([{"op": "destroy", "id": 3}]);
    d.call(request(11, "commit", json!({"window": w, "ops": gone}), false));
    assert!(d.scene.node(DROP).is_none());
    assert!(events(&d.input(Input::Button { pressed: false }).1).is_empty());
}

#[test]
fn holding_a_dragged_row_near_the_lists_edge_scrolls_it() {
    let mut d = desk();
    let (_, list) = reorderable(&mut d);
    let r = list_rect(&mut d, list);
    let x = r.x + r.w - 60.0;
    press_at(&mut d, (x, r.y + 30.0));
    move_to(&mut d, (x, r.y + 50.0));
    let t0 = Instant::now();
    assert!(!d.tick(t0), "in the middle, nothing scrolls");
    assert_eq!(prop(&d, list, "_scroll"), Value::Null);
    // At the bottom edge, it scrolls on every frame, telling the app new rows.
    move_to(&mut d, (x, r.y + r.h - 1.0));
    assert!(d.next_wake(t0) <= t0 + Duration::from_millis(16), "frames come while it scrolls");
    let mut out = Vec::new();
    let mut t = t0;
    for _ in 0..10 {
        t += Duration::from_millis(16);
        assert!(d.tick(t));
        out.extend(d.drain());
    }
    let scrolled = prop(&d, list, "_scroll").as_f64().unwrap();
    assert!(scrolled > 50.0, "it scrolled: {scrolled}");
    assert!(events(&out).iter().any(|(_, e, _)| e == "range"), "the app makes the rows coming into view");
    assert!(reorders(&out).is_empty());
    // The line follows: it stays under the pointer as the rows go by.
    let line = drop_line(&mut d).expect("shows");
    assert!(line.y > r.y + r.h - 25.0 && line.y + line.h <= r.y + r.h, "in view: {line:?} in {r:?}");
    // Back in the middle, it stops.
    move_to(&mut d, (x, r.y + 50.0));
    t += Duration::from_millis(16);
    d.tick(t);
    let stopped = prop(&d, list, "_scroll").as_f64().unwrap();
    t += Duration::from_millis(16);
    d.tick(t);
    assert_eq!(prop(&d, list, "_scroll").as_f64().unwrap(), stopped);
    // Let go: the row goes to the gap nearest the pointer, scrolling counted.
    let gap = ((50.0 + stopped) / 20.0).round() as u64;
    let out = d.input(Input::Button { pressed: false }).1;
    assert_eq!(reorders(&out), [json!([1, gap - 1])]);
    // Up at the top edge, it scrolls back, and stops at the top.
    press_at(&mut d, (x, r.y + 50.0));
    move_to(&mut d, (x, r.y + 30.0));
    move_to(&mut d, (x, r.y - 40.0));
    for _ in 0..100 {
        t += Duration::from_millis(16);
        if !d.tick(t) {
            break;
        }
    }
    assert_eq!(prop(&d, list, "_scroll").as_f64().unwrap(), 0.0);
    assert!(!d.tick(t + Duration::from_millis(16)), "at the top it stops asking for frames");
    key(&mut d, Key::Escape);
}

#[test]
fn the_switcher_shows_briefly_and_the_launcher_lists_and_launches_apps() {
    let mut d = desk();
    open(&mut d, 7, json!([]));
    open(&mut d, 20, json!([]));
    let effect = d.input(Input::Key { key: Key::Tab, mods: Mods { alt: true, ..Mods::default() } }).0;
    assert!(effect.raised.is_some());
    assert!(d.scene.node(SWITCHER).is_some());
    d.tick(Instant::now() + Duration::from_secs(2));
    assert!(d.scene.node(SWITCHER).is_none(), "gone after a moment");

    let out = click(&mut d, (20.0, 15.0));
    let [Out::Request { token, to, method, .. }] = &out[..] else { panic!("{out:?}") };
    assert_eq!((to.as_str(), method.as_str()), ("db", "query"));
    let docs = json!({"docs": [
        {"id": "a", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.idealos.notes", "name": "Notes"}},
        {"id": "b", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.idealos.counter", "name": "Counter"}}
    ]});
    d.call(Call::Reply { token: *token, result: Ok(docs) });
    assert!(d.scene.node(MENU).is_some());
    let out = key(&mut d, Key::Down);
    assert!(out.is_empty());
    let out = key(&mut d, Key::Enter);
    assert_eq!(
        out,
        [Out::Request {
            token: 0,
            to: "session".into(),
            method: "launch".into(),
            params: json!({"app": "org.idealos.notes"})
        }],
        "sorted by name: Counter, Notes"
    );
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

#[test]
fn a_new_window_waits_for_its_first_frame_then_fades_and_grows_in() {
    let mut d = desk();
    let t0 = Instant::now();
    d.tick(t0);
    let opened = |d: &mut Desktop, id: u64| -> (u64, NodeId) {
        let params = json!({"title": "Slow", "width": 300, "height": 200});
        let out = d.call(request(id, "open_window", params, true));
        let window = out
            .iter()
            .find_map(|o| match o {
                Out::Part { data, .. } => data["window"].as_u64(),
                _ => None,
            })
            .unwrap();
        (window, d.apps.frame_of(window).unwrap())
    };
    let (window, frame) = opened(&mut d, 7);
    assert_eq!(layer_effect(&mut d, frame), None, "not drawn before its app's first frame");
    assert!(d.next_wake(t0) <= t0 + REVEAL_WAIT + Duration::from_millis(50), "it won't wait forever");
    let ops = json!([{"op": "create", "id": 2, "type": "label", "props": {"text": "hello"}},
                     {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    d.tick(t0 + Duration::from_millis(16));
    let e = layer_effect(&mut d, frame).expect("drawn").expect("animating");
    assert_eq!(e.opacity, 0.0, "from transparent");
    assert!(e.to.w < e.from.w, "and smaller");
    d.tick(t0 + Duration::from_millis(116));
    let e = layer_effect(&mut d, frame).unwrap().unwrap();
    assert!(e.opacity > 0.5 && e.to.w > e.from.w * 0.95, "{e:?}");
    // Clicks during it go by where the window really is.
    let r = d.scene.local_rect(frame).unwrap();
    assert_eq!(d.wm.window_at(&d.scene, r.x + 2.0, r.y + 2.0), Some(frame));
    d.tick(t0 + Duration::from_millis(216));
    assert_eq!(layer_effect(&mut d, frame), Some(None), "open");

    // An app that sends nothing: its frame and title fade in after a moment.
    let (_, slow) = opened(&mut d, 20);
    let t1 = t0 + Duration::from_millis(300);
    d.tick(t1);
    assert_eq!(layer_effect(&mut d, slow), None);
    d.tick(t1 + REVEAL_WAIT + Duration::from_millis(100));
    d.tick(t1 + REVEAL_WAIT + Duration::from_millis(116));
    assert!(layer_effect(&mut d, slow).expect("shown").is_some(), "fading in");
}

#[test]
fn a_closed_windows_ghost_fades_out_and_the_window_below_is_active_at_once() {
    let mut d = desk();
    let a = open(&mut d, 7, json!([]));
    let b = open(&mut d, 20, json!([]));
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    let t0 = Instant::now();
    d.tick(t0);
    // Its app goes (closed, crashed or killed: the request ends either way).
    d.call(Call::Cancel { id: 20 });
    assert!(d.scene.node(fb).is_none());
    assert_eq!(d.active_window, Some(a), "the window below, at once");
    assert_eq!(d.top_window(), Some(fa));
    d.tick(t0 + Duration::from_millis(16));
    d.tick(t0 + Duration::from_millis(91));
    let e = layer_effect(&mut d, fb).expect("its ghost").expect("animating");
    assert!(e.opacity < 1.0 && e.to.w < e.from.w, "fading and shrinking: {e:?}");
    let (x, y) = (e.from.x + e.from.w / 2.0, e.from.y + e.from.h / 2.0);
    assert_ne!(d.wm.window_at(&d.scene, x, y), Some(fb), "the ghost takes no input");
    d.tick(t0 + Duration::from_millis(200));
    assert_eq!(layer_effect(&mut d, fb), None, "gone");
}

#[test]
fn windows_minimize_from_the_title_bar_and_keys_and_restore_from_the_bar_and_switcher() {
    let mut d = desk();
    let a = open(&mut d, 7, json!([]));
    let field = json!([{"op": "create", "id": 2, "type": "text_field", "props": {"value": "x"}},
                       {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
    let b = open(&mut d, 20, field);
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    let t0 = Instant::now();
    d.tick(t0);
    let text = global(&d, b, 2);
    d.set_focus(Some(text));

    // The title bar's minimize button.
    let min = d.apps.frame_buttons(b)[2];
    let at = center(&mut d, min);
    let out = click(&mut d, at);
    assert!(kinds(&out).contains(&"hidden".to_owned()), "the app hears it's hidden: {out:?}");
    assert!(d.wm.is_minimized(fb) && !wm::is_window(&d.scene, fb));
    assert_eq!(d.focus, None, "the keyboard leaves it");
    assert_eq!((d.active_window, d.top_window()), (Some(a), Some(fa)));
    let entry = shell::minimized_rect(&d.scene, fb).expect("an entry in the top bar");
    d.tick(t0 + Duration::from_millis(16));
    d.tick(t0 + Duration::from_millis(141));
    let e = layer_effect(&mut d, fb).expect("its ghost").expect("animating");
    assert!(e.to.y < e.from.y && e.to.w < e.from.w, "shrinking toward the bar: {e:?}");
    // Minimized windows stay hidden across workspaces.
    d.switch_workspace(2);
    d.switch_workspace(1);
    assert!(!wm::is_window(&d.scene, fb));

    // Its entry restores it, raised and active, growing out of the entry.
    let out = click(&mut d, (entry.x + 10.0, entry.y + 10.0));
    assert!(kinds(&out).contains(&"shown".to_owned()), "{out:?}");
    assert!(!d.wm.is_minimized(fb) && wm::is_window(&d.scene, fb));
    assert_eq!(shell::minimized_rect(&d.scene, fb), None);
    assert_eq!((d.active_window, d.top_window()), (Some(b), Some(fb)));
    d.tick(t0 + Duration::from_millis(300));
    let e = layer_effect(&mut d, fb).expect("drawn").expect("growing back");
    assert!(e.to.w < e.from.w);
    d.tick(t0 + Duration::from_millis(600));

    // Command-M, then the switcher (Alt-Tab) visits it and restores it.
    d.input(Input::Key { key: Key::Char('m'), mods: Mods { logo: true, ..Mods::default() } });
    assert!(d.wm.is_minimized(fb));
    let tab = Input::Key { key: Key::Tab, mods: Mods { alt: true, ..Mods::default() } };
    d.input(tab);
    assert!(d.wm.is_minimized(fb), "the bottom window first");
    d.input(tab);
    assert!(!d.wm.is_minimized(fb) && d.top_window() == Some(fb), "then the minimized one");
    // Ctrl-Alt-Down minimizes too.
    d.input(Input::Key { key: Key::Down, mods: Mods { ctrl: true, alt: true, ..Mods::default() } });
    assert!(d.wm.is_minimized(fb));
    // Closed while minimized, its entry goes, with no ghost.
    d.call(Call::Cancel { id: 20 });
    assert_eq!(shell::minimized_rect(&d.scene, fb), None);
    assert!(!d.wm.is_minimized(fb));
}

#[test]
fn with_reduce_motion_windows_open_close_and_minimize_by_fading_in_place() {
    let mut d = desk();
    d.call(Call::ReduceMotion { on: true });
    let a = open(&mut d, 7, json!([]));
    let fa = d.apps.frame_of(a).unwrap();
    let t0 = Instant::now();
    d.tick(t0);
    d.minimize(fa);
    d.tick(t0 + Duration::from_millis(16));
    d.tick(t0 + Duration::from_millis(80));
    let e = layer_effect(&mut d, fa).expect("its ghost").expect("fading");
    assert_eq!(e.to, e.from, "no movement");
    assert!(e.opacity < 1.0);
    d.tick(t0 + Duration::from_millis(170));
    assert_eq!(layer_effect(&mut d, fa), None, "faded out within 150 ms");
    d.restore(fa);
    d.tick(t0 + Duration::from_millis(186));
    d.tick(t0 + Duration::from_millis(250));
    let e = layer_effect(&mut d, fa).unwrap().expect("fading in");
    assert_eq!(e.to, e.from);
    d.tick(t0 + Duration::from_millis(400));
    d.call(Call::Cancel { id: 7 });
    d.tick(t0 + Duration::from_millis(416));
    d.tick(t0 + Duration::from_millis(480));
    let e = layer_effect(&mut d, fa).expect("its ghost").expect("fading");
    assert_eq!(e.to, e.from);
}

#[test]
fn bound_text_fields_load_their_document_and_send_splices() {
    let mut d = desk();
    let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body.text"}, "w": 300, "h": 120}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let token = out
        .iter()
        .find_map(|o| match o {
            Out::Request { token, method, params, .. } if method == "get" && params["id"] == "d1" => {
                assert_eq!(params["as"], "org.example.test", "read as the app");
                Some(*token)
            }
            _ => None,
        })
        .expect("asks for the document");
    d.call(Call::Reply { token, result: Ok(json!({"id": "d1", "data": {"body": {"text": "héllo"}}})) });
    let area = global(&d, window, 2);
    assert_eq!(prop(&d, area, "_value"), "héllo");
    let at = center(&mut d, area);
    click(&mut d, at);
    key(&mut d, Key::End);
    let out = typed(&mut d, "!");
    let splice = out.iter().find(|o| matches!(o, Out::Request { method, .. } if method == "splice")).unwrap();
    let Out::Request { to, params, .. } = splice else { unreachable!() };
    assert_eq!(
        (to.as_str(), params),
        (
            "db",
            &json!({"id": "d1", "path": "body.text", "at": 5, "delete": 0, "insert": "!", "as": "org.example.test"})
        ),
        "positions in characters, written as the app"
    );
    let out = key(&mut d, Key::Enter);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { params, .. } if params["insert"] == "\n")),
        "a newline"
    );
}

/// A refused splice doesn't leave the field out of step with its document.
/// Once the edits sent after it are answered (refused too: their offsets
/// came from text db never got), the field reads the document again and
/// shows it, so the next keystroke's splice lands where db expects.
#[test]
fn a_refused_splice_brings_the_field_back_to_its_document() {
    let mut d = desk();
    let requests = |out: &[Out], m: &str| -> Vec<(u64, Value)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { token, method, params, .. } if method == m => Some((*token, params.clone())),
                _ => None,
            })
            .collect()
    };
    let busy = || Err(BusError { code: "busy".into(), message: "database is locked".into() });
    let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body"}, "w": 300, "h": 120}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let get = requests(&out, "get")[0].0;
    let doc =
        |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": text}});
    d.call(Call::Reply { token: get, result: Ok(doc("hello")) });
    let area = global(&d, window, 2);
    d.call(Call::Doc { node: area, event: json!({"kind": "initial", "as_of": 4, "docs": [doc("hello")]}) });
    let at = center(&mut d, area);
    click(&mut d, at);
    key(&mut d, Key::End);

    // "!" is refused (busy), and "?", sent before that answer, after it.
    let bang = requests(&typed(&mut d, "!"), "splice")[0].0;
    let what = requests(&typed(&mut d, "?"), "splice")[0].clone();
    assert_eq!(what.1["at"], 6);
    let out = d.call(Call::Reply { token: bang, result: busy() });
    assert!(requests(&out, "get").is_empty(), "not read again while \"?\" is in flight");
    // Typing meanwhile sends nothing: its offsets would be wrong too.
    assert!(requests(&typed(&mut d, "x"), "splice").is_empty());
    let past_end =
        BusError { code: "bad_request".into(), message: "characters 6..6 are past the end".into() };
    let out = d.call(Call::Reply { token: what.0, result: Err(past_end) });
    let reread = requests(&out, "get");
    assert_eq!(reread.len(), 1, "read again once nothing is in flight: {out:?}");
    assert_eq!(reread[0].1, json!({"id": "d1", "as": "org.example.test"}));

    // db's text shows, the caret where the lost text was, and the app hears.
    let out = d.call(Call::Reply { token: reread[0].0, result: Ok(doc("hello")) });
    assert_eq!(prop(&d, area, "_value"), "hello");
    assert_eq!(d.edits[&area].caret(), 5);
    assert!(
        out.iter().any(
            |o| matches!(o, Out::Part { data, .. } if data["event"] == "change" && data["value"] == "hello")
        ),
        "the app hears the field's real text: {out:?}"
    );

    // The next keystroke's splice fits the document.
    let next = requests(&typed(&mut d, "!"), "splice");
    assert_eq!(next.len(), 1);
    assert_eq!((next[0].1["at"].clone(), next[0].1["delete"].clone()), (json!(5), json!(0)));
    d.call(Call::Reply { token: next[0].0, result: Ok(json!({"change_set": 5})) });
    d.call(Call::Doc {
        node: area,
        event: json!({"kind": "diff", "as_of": 5, "added": [], "changed": [doc("hello!")], "removed": []}),
    });
    assert_eq!(prop(&d, area, "_value"), "hello!", "and it follows the document as before");
}

/// A bound field follows its document: another writer's change shows, with
/// the caret kept on its character; the field's own echoes, and anything that
/// arrives while its edits are in flight, wait until db has answered them.
#[test]
fn bound_text_fields_follow_their_document() {
    let mut d = desk();
    let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body.text"}, "w": 300, "h": 120}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let get = out.iter().find_map(|o| match o {
        Out::Request { token, method, .. } if method == "get" => Some(*token),
        _ => None,
    });
    let doc = |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": {"text": text}}});
    let diff = |text: &str| json!({"kind": "diff", "added": [], "changed": [doc(text)], "removed": []});
    let out = d.call(Call::Reply { token: get.unwrap(), result: Ok(doc("héllo")) });
    let area = global(&d, window, 2);
    assert_eq!(
        out.iter().filter(|o| matches!(o, Out::Follow { .. })).collect::<Vec<_>>(),
        [&Out::Follow {
            node: area,
            params: json!({"type": "Note", "where": {"$id": "d1"}, "as": "org.example.test"})
        }],
        "a live query for the one document, as the app"
    );
    // The first part is what get said: nothing to do.
    let out = d.call(Call::Doc { node: area, event: json!({"kind": "initial", "docs": [doc("héllo")]}) });
    assert!(!out.iter().any(|o| matches!(o, Out::Part { .. })), "{out:?}");

    // Another writer adds text before the caret: it shows, the caret moves along.
    let at = center(&mut d, area);
    click(&mut d, at);
    key(&mut d, Key::End);
    let out = d.call(Call::Doc { node: area, event: diff("well, héllo") });
    assert_eq!(prop(&d, area, "_value"), "well, héllo");
    assert_eq!(d.edits[&area].caret(), 11);
    assert!(
        out.iter().any(|o| matches!(o, Out::Part { data, .. } if data["event"] == "change" && data["value"] == "well, héllo")),
        "the app hears of it: {out:?}"
    );

    // Typing sends a splice. Parts that arrive before db answers it (an
    // older text, then the echo with a third writer's change folded in)
    // leave the shown text alone until the answer comes.
    let out = typed(&mut d, "!");
    let splice = out.iter().find_map(|o| match o {
        Out::Request { token, method, .. } if method == "splice" => Some(*token),
        _ => None,
    });
    d.call(Call::Doc { node: area, event: diff("well, héllo") });
    assert_eq!(prop(&d, area, "_value"), "well, héllo!", "an older text doesn't undo typing");
    d.call(Call::Doc { node: area, event: diff("Oh well, héllo!") });
    assert_eq!(prop(&d, area, "_value"), "well, héllo!", "held while the edit is in flight");
    d.call(Call::Reply { token: splice.unwrap(), result: Ok(json!({})) });
    assert_eq!(prop(&d, area, "_value"), "Oh well, héllo!", "then the newest text shows");
    assert_eq!(d.edits[&area].caret(), 15);
    // The field's own echo is no change at all.
    let out = d.call(Call::Doc { node: area, event: diff("Oh well, héllo!") });
    assert!(!out.iter().any(|o| matches!(o, Out::Part { .. })), "{out:?}");

    // When the field goes, so does its live query.
    let ops = json!([{"op": "destroy", "id": 2}]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    assert!(out.contains(&Out::Detach { node: area }), "{out:?}");
}

/// Fast typing keeps its order. db answers a splice at once and sends the
/// document's new text a moment later, separately, so text made before a
/// splice can arrive after its answer. Shown, it would take the newest
/// characters back, and the next one would land before them.
#[test]
fn text_older_than_a_fields_own_edits_doesnt_undo_them() {
    let mut d = desk();
    let requests = |out: &[Out], m: &str| -> Vec<(u64, Value)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { token, method, params, .. } if method == m => Some((*token, params.clone())),
                _ => None,
            })
            .collect()
    };
    let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body"}, "w": 300, "h": 120}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let get = requests(&out, "get")[0].0;
    let doc =
        |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": text}});
    let diff = |text: &str, as_of: i64| json!({"kind": "diff", "as_of": as_of, "added": [], "changed": [doc(text)], "removed": []});
    d.call(Call::Reply { token: get, result: Ok(doc("")) });
    let area = global(&d, window, 2);
    d.call(Call::Doc { node: area, event: json!({"kind": "initial", "as_of": 4, "docs": [doc("")]}) });
    let at = center(&mut d, area);
    click(&mut d, at);

    // "a" is answered as change set 5; "b" is sent before its text comes.
    let a = requests(&typed(&mut d, "a"), "splice")[0].0;
    d.call(Call::Reply { token: a, result: Ok(json!({"change_set": 5})) });
    let b = requests(&typed(&mut d, "b"), "splice")[0].0;
    // The part with "a" alone comes while "b" is in flight, and is held...
    d.call(Call::Doc { node: area, event: diff("a", 5) });
    assert_eq!(prop(&d, area, "_value"), "ab");
    // ...and it's older than "b", so "b"'s answer doesn't show it.
    d.call(Call::Reply { token: b, result: Ok(json!({"change_set": 6})) });
    assert_eq!(prop(&d, area, "_value"), "ab", "held text from before b doesn't take b back");
    // Nor does a part from before "b" that comes after its answer.
    d.call(Call::Doc { node: area, event: diff("a", 5) });
    assert_eq!(prop(&d, area, "_value"), "ab", "late text from before b doesn't take b back");

    // So the next character goes after "b".
    let c = requests(&typed(&mut d, "c"), "splice");
    assert_eq!((c[0].1["at"].clone(), c[0].1["insert"].clone()), (json!(2), json!("c")));
    d.call(Call::Reply { token: c[0].0, result: Ok(json!({"change_set": 7})) });

    // Text as new as the field's edits shows, another writer's change and all.
    d.call(Call::Doc { node: area, event: diff("abc", 7) });
    assert_eq!(prop(&d, area, "_value"), "abc");
    d.call(Call::Doc { node: area, event: diff("abc, said Ada", 8) });
    assert_eq!(prop(&d, area, "_value"), "abc, said Ada");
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
fn images_load_their_blob_once_and_draw_its_pixels() {
    let mut d = desk();
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 3, 2);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[200u8; 18]).unwrap();
    }
    let hash = "ab".repeat(32);
    let out = d.call(request(7, "open_window", json!({"title": "Pics"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let ops = json!([
        {"op": "create", "id": 2, "type": "vstack", "props": {}},
        {"op": "create", "id": 3, "type": "image", "props": {"blob": hash}},
        {"op": "create", "id": 4, "type": "image", "props": {"blob": hash}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let fetches: Vec<_> = out.iter().filter(|o| matches!(o, Out::FetchBlob { .. })).collect();
    let me = Some("org.example.test".to_owned());
    assert_eq!(
        fetches,
        [&Out::FetchBlob { hash: hash.clone(), app: me.clone() }],
        "once for both, as the app"
    );
    assert!(d.draw_list().layers.iter().all(|l| l.images.is_empty()), "a placeholder until it loads");
    d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(png) });
    let img = global(&d, window, 3);
    assert!(d.prop(img, "_px").is_none(), "still a placeholder while it decodes");
    assert_eq!(prop(&d, img, "_iw"), json!(3), "though laid out at its size, from its header");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!((prop(&d, img, "_iw"), prop(&d, img, "_ih")), (json!(3), json!(2)));
    let list = d.draw_list();
    let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
    assert_eq!(drawn.len(), 2);
    assert!(drawn.iter().all(|i| i.pixels.as_ref().is_some_and(|p| p.width == 3)));
    // A bad blob is logged and leaves the placeholder.
    d.call(Call::Blob { hash: "cd".repeat(32), app: me.clone(), result: Ok(b"junk".to_vec()) });
    d.call(Call::Blob { hash: "é".repeat(40), app: me.clone(), result: Err("gone".into()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert!(!d.decoding_images());
    // A name that isn't a hash (here, one a byte-slicing log line would have
    // cut mid-character) is never fetched.
    let ops = json!([
        {"op": "create", "id": 5, "type": "image", "props": {"blob": "é".repeat(40)}},
        {"op": "create", "id": 6, "type": "image", "props": {"blob": "../../etc/passwd"}},
        {"op": "insert", "parent": 2, "child": 5, "index": 2},
        {"op": "insert", "parent": 2, "child": 6, "index": 3}
    ]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
}

#[test]
fn an_image_given_another_blob_loads_and_draws_the_new_one() {
    let mut d = desk();
    let png = |w: u32| {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![50u8; 3 * w as usize]).unwrap();
        out
    };
    let (back, face) = ("ba".repeat(32), "fa".repeat(32));
    let out = d.call(request(7, "open_window", json!({"title": "Cards"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let ops = json!([
        {"op": "create", "id": 2, "type": "image", "props": {"blob": back}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let me = Some("org.example.test".to_owned());
    d.call(Call::Blob { hash: back.clone(), app: me.clone(), result: Ok(png(2)) });
    assert!(d.finish_decoding(DECODE_WAIT));
    // Turned face up: the same node shows another blob.
    let ops = json!([{"op": "set", "id": 2, "props": {"blob": face}}]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    let fetches: Vec<_> = out.iter().filter(|o| matches!(o, Out::FetchBlob { .. })).collect();
    assert_eq!(fetches, [&Out::FetchBlob { hash: face.clone(), app: me.clone() }], "the new blob is fetched");
    d.call(Call::Blob { hash: face.clone(), app: me.clone(), result: Ok(png(5)) });
    assert!(d.finish_decoding(DECODE_WAIT));
    let img = global(&d, window, 2);
    assert_eq!(prop(&d, img, "_iw"), json!(5), "laid out at the new picture's size");
    let list = d.draw_list();
    let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
    assert_eq!(drawn.len(), 1);
    assert_eq!(drawn[0].blob, face);
    assert!(drawn[0].pixels.as_ref().is_some_and(|p| p.width == 5), "drawing the new pixels");
    // Back again: already loaded, so nothing to fetch.
    let ops = json!([{"op": "set", "id": 2, "props": {"blob": back}}]);
    let out = d.call(request(10, "commit", json!({"window": window, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
    assert_eq!(prop(&d, img, "_iw"), json!(2));
}

fn grant(d: &mut Desktop, version: i64, grants: Value) {
    d.call(Call::Grants(serde_json::from_value(json!({"version": version, "grants": grants})).unwrap()));
}

#[test]
fn an_apps_images_show_only_once_it_may_read_them() {
    let mut d = desk();
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 1, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[9u8; 3]).unwrap();
    }
    let hash = "ef".repeat(32);
    let image = json!([{"op": "create", "id": 2, "type": "image", "props": {"blob": hash}}, {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
    let a = open(&mut d, 10, image.clone());
    d.call(Call::Blob { hash: hash.clone(), app: Some("org.example.test".into()), result: Ok(png.clone()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(1));
    // Another app showing the same blob is checked on its own: the cached
    // pixels aren't shown until db says it may read it.
    let other = Some(Sender::App { app: "org.example.other".into(), conn: 4 });
    let out = d.call(Call::Request {
        id: 20,
        from: other.clone(),
        method: "open_window".into(),
        params: json!({"title": "B"}),
        stream: true,
    });
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let b = data["window"].as_u64().unwrap();
    let out = d.call(Call::Request {
        id: 21,
        from: other,
        method: "commit".into(),
        params: json!({"window": b, "ops": image}),
        stream: false,
    });
    assert!(
        out.contains(&Out::FetchBlob { hash: hash.clone(), app: Some("org.example.other".into()) }),
        "{out:?}"
    );
    assert!(d.prop(global(&d, b, 2), "_iw").is_none(), "nothing shown yet");
    d.call(Call::Blob {
        hash: hash.clone(),
        app: Some("org.example.other".into()),
        result: Err("permission_denied".into()),
    });
    assert!(d.prop(global(&d, b, 2), "_iw").is_none(), "denied: still nothing");
    assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(1), "the first app's stays");
    // When the first app's grants change, its image is checked again.
    grant(
        &mut d,
        3,
        json!([{"id": 1, "app": "org.example.test", "capability": "network", "granted": 0, "by": "t"}]),
    );
    assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(0));
}

/// Long enough for a worker to decode a few small PNGs on a loaded machine.
const DECODE_WAIT: Duration = Duration::from_secs(20);

/// A grey PNG `w` by `h`.
fn grey_png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&vec![99; (w * h) as usize]).unwrap();
    out
}

/// A window of `n` image nodes (ids 10 on), each its own blob, and the blobs.
fn image_grid(d: &mut Desktop, request_id: u64, n: usize) -> (u64, Vec<String>) {
    let hashes: Vec<String> = (0..n).map(|i| format!("{request_id:032x}{:032x}", i + 1)).collect();
    let mut ops = vec![json!({"op": "create", "id": 2, "type": "grid", "props": {"columns": 8}})];
    ops.push(json!({"op": "insert", "parent": 1, "child": 2, "index": 0}));
    for (i, hash) in hashes.iter().enumerate() {
        let id = 10 + i as u64;
        ops.push(
            json!({"op": "create", "id": id, "type": "image", "props": {"blob": hash, "w": 40, "h": 40}}),
        );
        ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
    }
    (open(d, request_id, Value::Array(ops)), hashes)
}

/// Start decoding what's arrived, as the next frame would, and wait for it
/// all, without showing any of it.
fn decode_all(d: &mut Desktop) {
    d.relayout();
    d.start_arrived();
    assert!(d.decodes.wait(DECODE_WAIT));
}

/// How many of the window's image nodes show their pixels.
fn images_shown(d: &mut Desktop) -> usize {
    d.draw_list().layers.iter().flat_map(|l| &l.images).filter(|i| i.pixels.is_some()).count()
}

#[test]
fn images_decode_off_the_frame_loop_and_show_placeholders_until_then() {
    let mut d = desk();
    let (w, hashes) = image_grid(&mut d, 30, 3);
    let me = Some("org.example.test".to_owned());
    let placeholders = |d: &mut Desktop| {
        let list = d.draw_list();
        let quads =
            list.layers.iter().flat_map(|l| &l.quads).filter(|q| q.rect.w == 40.0 && q.rect.h == 40.0);
        quads.count()
    };
    assert_eq!(placeholders(&mut d), 3, "grey boxes until the blobs come");
    for hash in &hashes {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(40, 40)) });
    }
    // Arriving decodes nothing here: the tiles are still boxes, however long
    // the workers take, until a frame picks the pixels up.
    assert!(d.decoding_images());
    assert_eq!(images_shown(&mut d), 0);
    assert_eq!(placeholders(&mut d), 3);
    let now = Instant::now();
    assert!(d.next_wake(now) <= now + Duration::from_millis(16), "frames come while images decode");
    decode_all(&mut d);
    assert_eq!(images_shown(&mut d), 0, "decoded, but not until the next frame");
    d.tick(Instant::now());
    assert_eq!(images_shown(&mut d), 3);
    assert_eq!(placeholders(&mut d), 0);
    assert_eq!(prop(&d, global(&d, w, 10), "_iw"), json!(40));
    assert!(!d.decoding_images());
    // (Once the window has finished opening.)
    let later = Instant::now() + Duration::from_secs(5);
    d.tick(later);
    assert!(d.next_wake(later) > later + Duration::from_millis(16), "and no more frames for them");
    // Shown again, they come from the cache, at once.
    let ops = json!([
        {"op": "create", "id": 50, "type": "image", "props": {"blob": hashes[0]}},
        {"op": "insert", "parent": 2, "child": 50, "index": 3}
    ]);
    let out = d.call(request(31, "commit", json!({"window": w, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
    assert_eq!(prop(&d, global(&d, w, 50), "_iw"), json!(40));
    assert!(!d.decoding_images());
}

#[test]
fn a_frame_uploads_only_a_few_new_images() {
    let mut d = desk();
    // 256x256 is 256 KB of pixels: four fit in a megabyte.
    d.set_upload_budget(1024 * 1024, 16);
    let (_, hashes) = image_grid(&mut d, 30, 18);
    let me = Some("org.example.test".to_owned());
    for hash in &hashes {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(256, 256)) });
    }
    decode_all(&mut d);
    let mut shown = Vec::new();
    while d.decoding_images() {
        d.tick(Instant::now());
        shown.push(images_shown(&mut d));
    }
    assert_eq!(shown, [4, 8, 12, 16, 18], "four a frame");
}

/// A 32x16 JPEG, red on the left and blue on the right.
const COLOR_JPEG: &[u8] = include_bytes!("../../testdata/color.jpg");

/// A window with image nodes (ids 10 on) of `sizes`, each with `fit`, all
/// showing one blob; returns the window, the blob, and the fetch answered.
fn same_blob_at(d: &mut Desktop, sizes: &[(u32, u32)], fit: &str) -> (u64, String) {
    let hash = "4a".repeat(32);
    let mut ops = vec![json!({"op": "create", "id": 2, "type": "vstack", "props": {}})];
    ops.push(json!({"op": "insert", "parent": 1, "child": 2, "index": 0}));
    for (i, (w, h)) in sizes.iter().enumerate() {
        let id = 10 + i as u64;
        let props = json!({"blob": hash, "w": w, "h": h, "fit": fit});
        ops.push(json!({"op": "create", "id": id, "type": "image", "props": props}));
        ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
    }
    let w = open(d, 40, Value::Array(ops));
    let me = Some("org.example.test".to_owned());
    d.call(Call::Blob { hash: hash.clone(), app: me, result: Ok(COLOR_JPEG.to_vec()) });
    (w, hash)
}

/// The size of the pixels the desktop holds for `hash`.
fn decoded_size(d: &Desktop, hash: &str) -> Option<(u32, u32)> {
    d.images.get(hash)?.image.as_ref().map(|i| (i.width, i.height))
}

#[test]
fn images_decode_at_the_size_they_are_shown() {
    let mut d = desk();
    // Shown 4x2, the 32x16 JPEG decodes at an eighth; laid out at its own
    // size from its header first, though its node gives a box.
    let (w, hash) = same_blob_at(&mut d, &[(4, 2)], "fill");
    let img = global(&d, w, 10);
    assert_eq!((prop(&d, img, "_iw"), prop(&d, img, "_ih")), (json!(32), json!(16)));
    assert!(prop(&d, img, "_px").is_null());
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((4, 2)));
    assert_eq!(prop(&d, img, "_px"), json!(true));
    assert_eq!(prop(&d, img, "_iw"), json!(32), "still its own size, not the decoded one");

    // Grown, it's fetched again and decoded bigger; the small one shows
    // meanwhile.
    let ops = json!([{"op": "set", "id": 10, "props": {"w": 16, "h": 8}}]);
    let out = d.call(request(41, "commit", json!({"window": w, "ops": ops}), false));
    let me = Some("org.example.test".to_owned());
    assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: me.clone() }), "{out:?}");
    assert_eq!(images_shown(&mut d), 1, "the small pixels, stretched, until then");
    d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(COLOR_JPEG.to_vec()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
    let list = d.draw_list();
    let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
    assert_eq!(drawn[0].pixels.as_ref().map(|p| p.width), Some(16), "drawn with the new pixels");

    // Shrunk again, it keeps the bigger pixels (no decoding back and forth).
    let ops = json!([{"op": "set", "id": 10, "props": {"w": 4, "h": 2}}]);
    let out = d.call(request(42, "commit", json!({"window": w, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
    assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
    // Shown whole, it decodes whole, and that's as big as it gets.
    let ops = json!([{"op": "set", "id": 10, "props": {"w": 64, "h": 32}}]);
    d.call(request(43, "commit", json!({"window": w, "ops": ops}), false));
    d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(COLOR_JPEG.to_vec()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((32, 16)));
    let ops = json!([{"op": "set", "id": 10, "props": {"w": 128, "h": 64}}]);
    let out = d.call(request(44, "commit", json!({"window": w, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "already whole: {out:?}");
}

#[test]
fn one_blob_shown_at_two_sizes_decodes_once_for_the_bigger() {
    let mut d = desk();
    let (_, hash) = same_blob_at(&mut d, &[(4, 2), (16, 8)], "fill");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
    assert_eq!(images_shown(&mut d), 2);
    d.relayout();
    assert!(!d.take_outs().iter().any(|o| matches!(o, Out::FetchBlob { .. })), "nothing to grow");
    // At a 2x scale both need twice the pixels.
    let mut d2 = desk();
    d2.set_pixel_scale(2.0);
    let (_, hash) = same_blob_at(&mut d2, &[(4, 2), (8, 4)], "fill");
    assert!(d2.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d2, &hash), Some((16, 8)));
}

#[test]
fn cover_crops_to_the_box_and_contain_fits_inside_it() {
    let mut d = desk();
    // The 32x16 picture in 10x10 boxes.
    let (_, hash) = same_blob_at(&mut d, &[(10, 10)], "cover");
    assert!(d.finish_decoding(DECODE_WAIT));
    // Covering a 10x10 box it's drawn 20x10, more than a half (16x8) gives,
    // so it decodes whole.
    assert_eq!(decoded_size(&d, &hash), Some((32, 16)));
    let list = d.draw_list();
    let item = list.layers.iter().flat_map(|l| &l.images).next().unwrap().clone();
    assert_eq!((item.rect.w, item.rect.h), (10.0, 10.0), "the box");
    assert_eq!(item.uv, crate::scene::Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 }, "the middle half");

    let mut d = desk();
    let (_, _) = same_blob_at(&mut d, &[(10, 10)], "contain");
    assert!(d.finish_decoding(DECODE_WAIT));
    let list = d.draw_list();
    let item = list.layers.iter().flat_map(|l| &l.images).next().unwrap().clone();
    assert_eq!((item.rect.w, item.rect.h), (10.0, 5.0), "all of it, inside the box");
    assert_eq!(item.uv, crate::scene::Rect::UNIT);
}

#[test]
fn decodes_for_images_gone_are_cancelled() {
    let mut d = desk();
    let (w, hashes) = image_grid(&mut d, 30, 40);
    let me = Some("org.example.test".to_owned());
    for hash in &hashes {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(256, 256)) });
    }
    // All but the first two go, before (most likely) the workers reach them.
    let ops: Vec<Value> = (12..50).map(|id| json!({"op": "destroy", "id": id})).collect();
    let out = d.call(request(31, "commit", json!({"window": w, "ops": ops}), false));
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
    d.tick(Instant::now());
    assert!(d.decodes.has(&hashes[0]) || d.images.contains_key(&hashes[0]));
    assert!(hashes[2..].iter().all(|h| !d.decodes.has(h)), "cancelled");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(images_shown(&mut d), 2);
    // What the workers had finished of the rest is thrown away, not cached.
    std::thread::sleep(Duration::from_millis(100));
    d.tick(Instant::now());
    assert!(!d.decoding_images());
    assert!(hashes[2..].iter().all(|h| !d.images.contains_key(h)), "none of the rest cached");
    // A window closed with its decodes under way leaves nothing behind either.
    let (_, more) = image_grid(&mut d, 33, 5);
    for hash in &more {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(64, 64)) });
    }
    d.call(Call::Cancel { id: 33 });
    d.tick(Instant::now());
    assert!(!d.decoding_images(), "cancelled with the window");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert!(more.iter().all(|h| !d.images.contains_key(h)));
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
    assert_eq!(shown, ["•••••••"]);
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

#[test]
fn apps_can_ask_about_the_screen() {
    let mut d = desk();
    let out = d.call(request(1, "screen", Value::Null, false));
    assert_eq!(
        out,
        [Out::Respond {
            id: 1,
            result: Ok(json!({"width": 1280, "height": 800, "workspaces": 4, "workspace": 1}))
        }]
    );
}

#[test]
fn reading_the_clipboard_takes_a_grant() {
    let mut d = desk();
    d.call(request(1, "set_clipboard", json!({"text": "secret"}), false));
    let out = d.call(request(2, "get_clipboard", Value::Null, false));
    assert!(
        matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"),
        "{out:?}"
    );
    grant(
        &mut d,
        1,
        json!([{"id": 1, "app": "org.example.test", "capability": "clipboard", "granted": 0, "by": "t"}]),
    );
    let out = d.call(request(3, "get_clipboard", Value::Null, false));
    assert_eq!(out, [Out::Respond { id: 3, result: Ok(json!({"text": "secret"})) }]);
    // An older table doesn't undo a newer one.
    grant(&mut d, 0, json!([]));
    assert!(matches!(
        &d.call(request(4, "get_clipboard", Value::Null, false))[..],
        [Out::Respond { result: Ok(_), .. }]
    ));
}

fn prompt_call(id: u64, from: Option<Sender>) -> Call {
    let params =
        json!({"app": "org.example.photos", "name": "Photos", "asks": ["read your Image documents"]});
    Call::Request { id, from, method: "prompt".into(), params, stream: false }
}

fn perm() -> Option<Sender> {
    Some(Sender::Service("perm".into()))
}

#[test]
fn prompts_come_only_from_perm_and_take_all_input_until_answered() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let out = d.call(prompt_call(1, app()));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"));
    assert!(d.scene.node(prompt::PROMPT).is_none());

    assert!(d.call(prompt_call(2, perm())).is_empty(), "waits for the user");
    assert!(d.call(prompt_call(3, perm())).is_empty(), "queued behind the first");
    // It's drawn over everything, the top bar included.
    let list = d.draw_list();
    let last = list.layers.last().unwrap();
    assert!(last.texts.iter().any(|t| t.text == "“Photos” would like to"), "the top layer");
    // Clicking a window under it does nothing.
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    let out = click(&mut d, at);
    assert!(out.is_empty(), "{out:?}");
    // Enter refuses (Don't allow has the focus); then Tab and Enter allow the next.
    let (_, out) = d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
    assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"allow": false})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_some(), "the next one");
    d.input(Input::Key { key: Key::Tab, mods: Mods::default() });
    let (_, out) = d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
    assert_eq!(out, [Out::Respond { id: 3, result: Ok(json!({"allow": true})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
    assert!(!click(&mut d, at).is_empty(), "windows hear presses again");
}

fn inject(id: u64, from: Option<Sender>, events: Value) -> Call {
    Call::Request {
        id,
        from,
        method: "inspect_input".into(),
        params: json!({ "events": events }),
        stream: false,
    }
}

fn refused(out: &[Out], id: u64) -> String {
    match out.last() {
        Some(Out::Respond { id: i, result: Err(e) }) if *i == id && e.code == "permission_denied" => {
            e.message.clone()
        }
        _ => panic!("expected a refusal of {id}: {out:?}"),
    }
}

#[test]
fn injected_clicks_reach_apps_as_a_persons_do() {
    let mut d = desk();
    d.allow_injected_input(true);
    let w = open(&mut d, 7, widgets());
    let button = global(&d, w, 3);
    let (x, y) = center(&mut d, button);
    let out = d.call(inject(1, Some(Sender::Conn(9)), json!([{"kind": "click", "x": x, "y": y}])));
    let (answer, sent) = out.split_last().unwrap();
    assert_eq!(answer, &Out::Respond { id: 1, result: Ok(json!({"applied": 1})) });
    // What the click sent the app goes out ahead of the answer, as a real click's would.
    let mut real = desk();
    let rw = open(&mut real, 7, widgets());
    let rb = global(&real, rw, 3);
    let at = center(&mut real, rb);
    assert_eq!(sent, &click(&mut real, at)[..]);
    assert!(!sent.is_empty());
    // Unreadable events are refused before any is handled.
    let out = d.call(inject(2, Some(Sender::Conn(9)), json!([{"kind": "key", "key": "hyper"}])));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "bad_request"), "{out:?}");
}

#[test]
fn injected_input_is_refused_unless_allowed_and_never_from_apps() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let b = global(&d, w, 3);
    let at = center(&mut d, b);
    let click_at = json!([{"kind": "click", "x": at.0, "y": at.1}]);
    // Off unless the backend was started with --inject.
    assert!(refused(&d.call(inject(1, Some(Sender::Conn(9)), click_at.clone())), 1).contains("--inject"));
    d.allow_injected_input(true);
    // No app may, whatever it's granted.
    assert!(refused(&d.call(inject(2, app(), click_at.clone())), 2).contains("may not inject"));
    assert!(matches!(d.call(inject(3, perm(), click_at)).last(), Some(Out::Respond { result: Ok(_), .. })));
}

#[test]
fn injected_input_never_answers_a_prompt() {
    let mut d = desk();
    d.allow_injected_input(true);
    assert!(d.call(prompt_call(2, perm())).is_empty(), "waits for the person");
    let out = d.call(inject(
        1,
        Some(Sender::Conn(9)),
        json!([{"kind": "key", "key": "tab"}, {"kind": "key", "key": "enter"}]),
    ));
    assert!(refused(&out, 1).contains("prompt"));
    assert_eq!(out.len(), 1, "nothing answered the prompt: {out:?}");
    assert!(d.scene.node(prompt::PROMPT).is_some(), "still asking");
}

#[test]
fn a_dragged_rows_line_follows_the_system_sheets_edits_unlike_the_prompt() {
    let mut d = desk();
    let (_, list) = reorderable(&mut d);
    d.call(Call::StyleSheets { sheets: vec![("system".into(), ":root { --accent: #ff0000 }".into())] });
    let red = crate::scene::Rgba([255, 0, 0, 255]);
    let r = list_rect(&mut d, list);
    press_at(&mut d, (r.x + r.w - 60.0, r.y + 30.0));
    move_to(&mut d, (r.x + r.w - 60.0, r.y + 50.0));
    assert!(d.scene.node(DROP + 2).is_some(), "the line shows");
    assert_eq!(d.scene.style(DROP + 2).var("accent"), red, "the line is in the edited accent");
    // The prompt keeps the built-in look, whatever the edits say.
    d.input(Input::Button { pressed: false });
    d.call(prompt_call(1, perm()));
    assert_ne!(d.scene.style(prompt::PROMPT).var("accent"), red);
}

#[test]
fn prompts_answer_to_presses_and_go_when_perm_gives_up() {
    let mut d = desk();
    d.call(prompt_call(5, perm()));
    let shown = d.shown_prompt.unwrap();
    let mid = |r: Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let (x, y) = mid(shown.allow);
    d.input(Input::MotionTo { x, y });
    let (_, out) = d.input(Input::Button { pressed: true });
    assert_eq!(out, [Out::Respond { id: 5, result: Ok(json!({"allow": true})) }]);
    d.call(prompt_call(6, perm()));
    d.call(Call::Cancel { id: 6 });
    assert!(d.scene.node(prompt::PROMPT).is_none(), "taken down");
    d.call(prompt_call(7, perm()));
    let (_, out) = d.input(Input::Key { key: Key::Escape, mods: Mods::default() });
    assert_eq!(out, [Out::Respond { id: 7, result: Ok(json!({"allow": false})) }]);
}

fn share_call(id: u64, from: Option<Sender>, method: &str, stream: bool) -> Call {
    Call::Request { id, from, method: method.into(), params: Value::Null, stream }
}

/// Put `d` to sleep as a tool would, then pretend the grace period has passed.
fn sleep_past_grace(d: &mut Desktop) {
    let out = d.call(share_call(50, Some(Sender::Conn(9)), "sleep", false));
    assert_eq!(out, [Out::Respond { id: 50, result: Ok(Value::Null) }]);
    assert!(d.asleep());
    d.sleep.wake(Instant::now());
    d.sleep.sleep(Instant::now() - crate::sleep::GRACE);
}

#[test]
fn the_display_sleeps_by_itself_after_no_input_for_the_set_time() {
    let mut d = desk();
    d.call(Call::SleepAfter { after: Some(Duration::from_secs(60)) });
    let t0 = Instant::now();
    assert!(d.next_wake(t0) <= t0 + Duration::from_secs(60), "the frame loop comes back for it");
    d.tick(t0 + Duration::from_secs(30));
    assert!(!d.asleep());
    // Input puts it off.
    d.input(Input::Motion { dx: 1.0, dy: 0.0 });
    let t1 = Instant::now();
    d.tick(t1 + Duration::from_secs(59));
    assert!(!d.asleep());
    d.tick(t1 + Duration::from_secs(60));
    assert!(d.asleep());
    // Set to never, it doesn't.
    d.wake();
    d.call(Call::SleepAfter { after: None });
    d.tick(Instant::now() + Duration::from_secs(24 * 60 * 60));
    assert!(!d.asleep());
}

#[test]
fn a_shared_screen_doesnt_sleep_by_itself() {
    let mut d = desk();
    d.call(Call::SleepAfter { after: Some(Duration::from_secs(60)) });
    d.share_available(5900);
    d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
    assert!(d.share_wanted());
    let later = Instant::now() + Duration::from_secs(600);
    d.tick(later);
    assert!(!d.asleep());
    assert!(d.next_wake(later) > later, "and nothing's due");
}

#[test]
fn apps_may_not_put_the_display_to_sleep() {
    let mut d = desk();
    for method in ["sleep", "wake"] {
        let out = d.call(share_call(1, settings(), method, false));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
            "{out:?}"
        );
    }
    assert!(!d.asleep());
    // A tool may, and may wake it too.
    d.call(share_call(2, Some(Sender::Conn(9)), "sleep", false));
    assert!(d.asleep());
    let out = d.call(share_call(3, Some(Sender::Conn(9)), "wake", false));
    assert_eq!(out, [Out::Respond { id: 3, result: Ok(Value::Null) }]);
    assert!(!d.asleep());
}

#[test]
fn the_click_that_wakes_the_display_lands_nowhere() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let go = global(&d, w, 8);
    let at = center(&mut d, go);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    sleep_past_grace(&mut d);
    // Pressed and let go on the button, but the display was dark.
    let mut out = d.input(Input::Button { pressed: true }).1;
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert!(events(&out).is_empty(), "{out:?}");
    assert!(!d.asleep());
    assert!(d.scene.is_dirty(), "waking redraws");
    // Awake, the next click is the button's.
    let out = click(&mut d, at);
    assert_eq!(events(&out), [(8, "click".into(), Value::Null)]);
}

#[test]
fn the_key_that_wakes_the_display_types_nothing() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let field = global(&d, w, 7);
    let at = center(&mut d, field);
    click(&mut d, at);
    sleep_past_grace(&mut d);
    assert!(typed(&mut d, "x").is_empty());
    assert!(!d.asleep());
    assert_eq!(prop(&d, field, "_value"), Value::Null, "the waking key typed nothing");
    let out = typed(&mut d, "y");
    assert!(events(&out).iter().any(|(_, e, v)| e == "change" && v == "y"), "{out:?}");
}

#[test]
fn asleep_media_keys_work_and_input_in_the_grace_period_is_ignored() {
    let mut d = desk();
    d.call(share_call(1, Some(Sender::Conn(9)), "sleep", false));
    // Just gone to sleep: the hand leaving the mouse doesn't wake it.
    d.input(Input::Motion { dx: 3.0, dy: 1.0 });
    assert!(d.asleep());
    let (_, out) = d.input(Input::Media(crate::input::MediaKey::PlayPause));
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, .. } if to == protocol::audio::SERVICE)),
        "{out:?}"
    );
    assert!(d.asleep(), "media keys don't wake it");
}

/// Answer the Apps menu's request for the installed apps: one, Notes.
fn answer_apps(d: &mut Desktop, out: &[Out]) {
    let [Out::Request { token, .. }] = out else { panic!("{out:?}") };
    let docs = json!({"docs": [
        {"id": "a", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.idealos.notes", "name": "Notes"}}
    ]});
    d.call(Call::Reply { token: *token, result: Ok(docs) });
}

#[test]
fn the_apps_menu_ends_with_sleep_and_shut_down() {
    let mut d = desk();
    let out = click(&mut d, (20.0, 15.0));
    answer_apps(&mut d, &out);
    assert_eq!(d.menu.as_ref().unwrap().labels, ["Notes", "Sleep", "Shut Down"]);
    key(&mut d, Key::Down);
    let out = key(&mut d, Key::Enter);
    assert!(out.is_empty(), "launches nothing: {out:?}");
    assert!(d.asleep());
    assert!(d.scene.node(MENU).is_none());
}

#[test]
fn shut_down_asks_first_and_then_asks_session() {
    let shutdowns = |out: &[Out]| {
        out.iter()
            .filter(
                |o| matches!(o, Out::Request { to, method, .. } if to == "session" && method == "shutdown"),
            )
            .count()
    };
    let mut d = desk();
    let choose_shut_down = |d: &mut Desktop| {
        let out = click(d, (20.0, 15.0));
        answer_apps(d, &out);
        key(d, Key::End);
        key(d, Key::Up);
        key(d, Key::Down);
        key(d, Key::Down);
        key(d, Key::Enter)
    };
    // Chosen: nothing stops yet; a prompt asks, with Cancel focused.
    let out = choose_shut_down(&mut d);
    assert_eq!(shutdowns(&out), 0);
    assert!(d.scene.node(prompt::PROMPT).is_some(), "asks first");
    let out = key(&mut d, Key::Enter);
    assert_eq!(shutdowns(&out), 0, "Enter is Cancel");
    assert!(d.scene.node(prompt::PROMPT).is_none());
    // Chosen again and Shut Down pressed: session is asked to shut down.
    choose_shut_down(&mut d);
    let shown = d.shown_prompt.unwrap();
    let (x, y) = (shown.allow.x + 10.0, shown.allow.y + 10.0);
    d.input(Input::MotionTo { x, y });
    let mut out = d.input(Input::Button { pressed: true }).1;
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert_eq!(shutdowns(&out), 1, "{out:?}");
    assert!(d.scene.node(prompt::PROMPT).is_none());
}

#[test]
fn a_right_click_on_the_desktop_opens_the_apps_menu_there() {
    let mut d = desk();
    let out = right_click(&mut d, (600.0, 500.0));
    answer_apps(&mut d, &out);
    let m = d.menu.as_ref().expect("the menu is open");
    assert_eq!(m.labels, ["Notes", "Sleep", "Shut Down"]);
    assert_eq!((m.rect.x, m.rect.y), (600.0, 500.0), "at the pointer");
    let out = key(&mut d, Key::Enter);
    assert!(
        out.iter()
            .any(|o| matches!(o, Out::Request { to, method, .. } if to == "session" && method == "launch")),
        "{out:?}"
    );
    // Not on the top bar.
    assert!(right_click(&mut d, (600.0, 10.0)).is_empty());
}

fn settings() -> Option<Sender> {
    Some(Sender::App { app: "org.idealos.settings".into(), conn: 4 })
}

#[test]
fn only_tools_and_apps_granted_share_may_turn_sharing_on() {
    let mut d = desk();
    d.share_available(5901);
    let denied = d.call(share_call(1, settings(), "share_start", false));
    assert!(
        matches!(&denied[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
        "{denied:?}"
    );
    assert!(!d.share_wanted());
    grant(
        &mut d,
        1,
        json!([{"id": 1, "app": "org.idealos.settings", "capability": "share", "granted": 0, "by": "t"}]),
    );
    assert!(d.call(share_call(2, settings(), "share_start", false)).is_empty(), "waits for the backend");
    assert!(d.share_wanted());
    let not_streamed = d.call(share_call(3, settings(), "share_watch", false));
    assert!(matches!(&not_streamed[..], [Out::Respond { result: Err(_), .. }]), "{not_streamed:?}");
    // A tool may too.
    let watch = d.call(share_call(4, Some(Sender::Conn(9)), "share_watch", true));
    assert_eq!(watch, [Out::Part { id: 4, data: json!({"state": "off", "port": 5901}) }]);
}

#[test]
fn sharing_is_unavailable_until_the_backend_says_it_can() {
    let mut d = desk();
    let out = d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "unavailable"), "{out:?}");
    assert!(!d.share_wanted());
}

#[test]
fn a_viewer_is_asked_about_and_the_top_bar_stops_sharing() {
    let mut d = desk();
    d.share_available(5901);
    let tool = || Some(Sender::Conn(9));
    d.call(share_call(1, tool(), "share_start", false));
    d.share_started(Ok(()));
    let out = d.take_outs();
    assert!(matches!(&out[..], [Out::Respond { id: 1, result: Ok(_) }]), "{out:?}");
    assert_eq!(prop(&d, 25, "label"), "● Sharing");
    assert_eq!(prop(&d, 25, "hidden"), false);

    // A viewer connects: the trusted prompt asks, and it gets nothing yet.
    assert!(d.share_viewer_joined(7, "192.168.1.30:51234"));
    let list = d.draw_list();
    let top = list.layers.last().unwrap();
    assert!(top.texts.iter().any(|t| t.text == "Let another computer watch your screen?"));
    assert!(top.texts.iter().any(|t| t.text == "Connected to screen sharing from 192.168.1.30:51234"));
    assert!(d.take_share_verdicts().is_empty());
    // Enter refuses (Don't allow has the focus), and the address can't ask again soon.
    d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
    assert_eq!(d.take_share_verdicts(), [(7, false)]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
    assert!(!d.share_viewer_joined(8, "192.168.1.30:51300"), "turned down a moment ago");
    assert!(d.scene.node(prompt::PROMPT).is_none());

    // Another computer, allowed.
    assert!(d.share_viewer_joined(9, "192.168.1.40:40000"));
    d.input(Input::Key { key: Key::Tab, mods: Mods::default() });
    d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
    assert_eq!(d.take_share_verdicts(), [(9, true)]);
    d.take_outs();
    assert_eq!(prop(&d, 25, "label"), "● Sharing, watched");

    // A viewer that leaves while being asked about takes its prompt with it.
    assert!(d.share_viewer_joined(10, "192.168.1.50:1"));
    d.share_viewer_left(10);
    assert!(d.scene.node(prompt::PROMPT).is_none());

    // The indicator stops sharing.
    let at = center(&mut d, 25);
    click(&mut d, at);
    assert!(!d.share_wanted());
    d.take_outs();
    assert_eq!(prop(&d, 25, "hidden"), true);
}

#[test]
fn stopping_sharing_takes_down_the_viewer_prompt_but_not_permds() {
    let mut d = desk();
    d.share_available(5901);
    d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
    d.share_started(Ok(()));
    d.call(prompt_call(2, perm()));
    assert!(d.share_viewer_joined(7, "10.0.0.2:5"));
    d.call(share_call(3, Some(Sender::Conn(9)), "share_stop", false));
    assert_eq!(d.prompts.len(), 1, "permd's prompt stays");
    let (_, out) = d.input(Input::Key { key: Key::Escape, mods: Mods::default() });
    assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"allow": false})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none(), "nothing left to ask");
}

#[test]
fn the_clipboard_is_shared_with_apps_and_bad_requests_get_errors() {
    let mut d = desk();
    grant(
        &mut d,
        1,
        json!([{"id": 1, "app": "org.example.test", "capability": "clipboard", "granted": 0, "by": "t"}]),
    );
    d.call(request(1, "set_clipboard", json!({"text": "copied", "doc": "d9"}), false));
    let out = d.call(request(2, "get_clipboard", Value::Null, false));
    assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"text": "copied", "doc": "d9"})) }]);
    let err = |out: Vec<Out>| match &out[..] {
        [Out::Respond { result: Err(e), .. }] => e.message.clone(),
        other => panic!("{other:?}"),
    };
    assert!(err(d.call(request(3, "open_window", json!({"title": "x"}), false))).contains("streamed"));
    assert!(err(d.call(request(4, "commit", json!({"window": 5, "ops": []}), false))).contains("no window"));
    assert!(err(d.call(request(5, "explode", Value::Null, false))).contains("no method"));
    assert!(
        err(d.call(Call::Request {
            id: 6,
            from: None,
            method: "get_clipboard".into(),
            params: Value::Null,
            stream: false
        }))
        .contains("sender")
    );
}

#[test]
fn styles_follow_the_theme_and_an_apps_own_sheet() {
    use crate::scene::Rgba;
    let hex = |h: &str| Rgba::parse(h).unwrap();
    let mut d = desk();
    let css = ":root { --accent: #ff0000 } label.big { color: var(--accent); font-size: 20px }";
    let out = d.call(request(7, "open_window", json!({"title": "Styled", "style": css}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    let ops = json!([
        {"op": "create", "id": 2, "type": "label", "props": {"text": "Hi", "class": "big"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let label = global(&d, window, 2);
    let s = d.scene.style(label);
    assert_eq!((s.color, s.font.size), (hex("#ff0000"), 20.0));
    // The app's sheet stops at its content area: the frame keeps the system's.
    let frame = d.apps.frame_of(window).unwrap();
    assert_eq!(d.scene.style(frame).var("accent"), hex("#3b82f6"));
    // A mistake doesn't fail open_window: it leaves out only what it's in, and
    // comes back with the opened window, saying where it is.
    let out = d.call(request(
        9,
        "open_window",
        json!({"title": "x", "style": "label {\n  colour: #fff; color: #00ff00 }"}),
        true,
    ));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { style_errors, .. } = serde_json::from_value(data.clone()).unwrap() else {
        panic!("{data}")
    };
    let at: Vec<(u32, u32)> = style_errors.iter().map(|e| (e.line, e.col)).collect();
    assert_eq!(at, [(2, 3)], "{style_errors:?}");
    assert!(style_errors[0].message.contains("no property \"colour\""), "{style_errors:?}");
    // The dark theme restyles everything, the desktop included, fading over
    // THEME_FADE: both ends of its gradient.
    let desktop = |d: &mut Desktop| {
        let q = d.draw_list().layers[0].quads[0].clone();
        let stops = q.gradient.expect("the desktop is a gradient").stops(1.0).to_vec();
        (stops[0].color, stops[stops.len() - 1].color)
    };
    let light = (hex("#e6edf5"), hex("#b3c2d6"));
    let dark = (hex("#1b2a44"), hex("#070b14"));
    let t0 = Instant::now();
    d.tick(t0);
    assert_eq!(desktop(&mut d), light);
    d.call(Call::Theme { dark: true });
    assert_eq!(desktop(&mut d), light, "it starts from where it was");
    d.tick(t0 + crate::anim::THEME_FADE / 2);
    let (top, bottom) = desktop(&mut d);
    assert!(top != light.0 && top != dark.0, "{top:?}");
    assert!(bottom != light.1 && bottom != dark.1, "{bottom:?}");
    d.tick(t0 + crate::anim::THEME_FADE);
    assert_eq!(desktop(&mut d), dark);
    assert_eq!(d.scene.style(label).color, hex("#ff0000"), "the app's own colour stays");
}

#[test]
fn the_control_under_the_pointer_shows_its_hover_style() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "button", "props": {"label": "Go", "x": 20, "y": 20, "w": 80, "h": 32}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let window = open(&mut d, 7, ops);
    let button = global(&d, window, 2);
    let at = center(&mut d, button);
    let plain = d.scene.style(button).background;
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    assert_eq!(d.scene.node(button).unwrap().props.get("_hover"), Some(&json!(true)));
    let hovered = d.scene.style(button);
    assert_eq!(hovered.background, Some(hovered.var("control-hover")));
    assert_ne!(hovered.background, plain);
    d.input(Input::MotionTo { x: 5.0, y: 790.0 });
    assert_ne!(d.scene.node(button).unwrap().props.get("_hover"), Some(&json!(true)));
    assert_eq!(d.scene.style(button).background, plain);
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

#[test]
fn a_declared_transition_moves_a_prop_to_its_new_value() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "rect",
         "props": {"x": 0, "y": 0, "w": 40, "h": 20, "color": "#000000", "transition": {"x": 100, "color": [100, "linear"]}}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let window = open(&mut d, 7, ops);
    let rect = global(&d, window, 2);
    let t0 = Instant::now();
    d.tick(t0);
    let x0 = quad_of(&mut d, rect).rect.x;
    let set = json!([{"op": "set", "id": 2, "props": {"x": 100, "color": "#ffffff"}}]);
    d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
    assert_eq!(d.scene.node(rect).unwrap().props["x"], 100, "the prop holds where it ends up");
    assert_eq!(quad_of(&mut d, rect).rect.x, x0, "drawn where it was");
    d.tick(t0 + Duration::from_millis(50));
    let mid = quad_of(&mut d, rect);
    assert!(mid.rect.x > x0 + 10.0 && mid.rect.x < x0 + 100.0, "{:?}", mid.rect);
    assert!(mid.color.0[0] > 60 && mid.color.0[0] < 200, "halfway grey: {:?}", mid.color);
    assert!(d.tick(t0 + Duration::from_millis(60)), "still moving");
    assert!(d.next_wake(t0) <= t0 + Duration::from_millis(16), "frames come while it moves");
    d.tick(t0 + Duration::from_millis(100));
    let end = quad_of(&mut d, rect);
    assert_eq!((end.rect.x, end.color), (x0 + 100.0, crate::scene::Rgba::parse("#ffffff").unwrap()));
    assert!(!d.tick(t0 + MOVE + Duration::from_millis(10)), "and stops");
}

#[test]
fn a_groups_turn_moves_with_a_transition_from_upright() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "group", "props": {"x": 0, "y": 0, "w": 40, "h": 20, "transition": {"rotate": [100, "linear"]}}},
        {"op": "create", "id": 3, "type": "rect", "props": {"w": 40, "h": 20, "color": "#000000"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0}
    ]);
    let window = open(&mut d, 7, ops);
    let group = global(&d, window, 2);
    let t0 = Instant::now();
    d.tick(t0);
    let turn = |d: &mut Desktop| {
        let list = d.draw_list();
        list.layers.iter().find_map(|l| l.transform).map_or(0.0, |t| t.b.atan2(t.a).to_degrees())
    };
    assert_eq!(turn(&mut d), 0.0, "upright to start");
    let set = json!([{"op": "set", "id": 2, "props": {"rotate": 90}}]);
    d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
    assert_eq!(d.scene.node(group).unwrap().props["rotate"], 90);
    d.tick(t0 + Duration::from_millis(50));
    let mid = turn(&mut d);
    assert!((mid - 45.0).abs() < 2.0, "halfway round: {mid}");
    d.tick(t0 + Duration::from_millis(100));
    assert!((turn(&mut d) - 90.0).abs() < 1e-3);
}

#[test]
fn the_buffered_windows_setting_switches_drawing_and_redraws() {
    let mut d = desk();
    assert!(!d.buffered_windows(), "off unless asked for");
    d.scene.clear_dirty();
    d.call(Call::BufferedWindows { on: true });
    assert!(d.buffered_windows());
    assert!(d.scene.is_dirty(), "a frame follows, drawn the new way");
    d.scene.clear_dirty();
    d.call(Call::BufferedWindows { on: true });
    assert!(!d.scene.is_dirty(), "the same again draws nothing");
    d.call(Call::BufferedWindows { on: false });
    assert!(!d.buffered_windows() && d.scene.is_dirty());
}

#[test]
fn the_curve_text_overlay_setting_tints_text_from_the_next_frame() {
    let mut d = desk();
    assert!(!d.curve_overlay(), "off unless asked for");
    d.scene.clear_dirty();
    d.call(Call::CurveTextOverlay { on: true });
    assert!(d.curve_overlay() && d.scene.is_dirty(), "a frame follows, tinted");
    d.scene.clear_dirty();
    d.call(Call::CurveTextOverlay { on: true });
    assert!(!d.scene.is_dirty(), "the same again draws nothing");
}

/// The shadow window `frame` casts in `d`'s draw list now: its layer's first
/// quad, if that's a shadow. Panics if any other quad anywhere is one.
fn shadow_of(d: &mut Desktop, frame: NodeId) -> Option<crate::scene::QuadItem> {
    d.relayout();
    let list = d.draw_list();
    for l in &list.layers {
        let stray = l.quads.iter().skip(usize::from(l.key.0 == frame && l.key.1 == 0));
        assert!(stray.clone().all(|q| !q.is_shadow() || l.key.0 != frame), "only first in its layer");
    }
    let layer = list.layers.iter().find(|l| l.key == (frame, 0))?;
    layer.quads.first().filter(|q| q.is_shadow()).cloned()
}

#[test]
fn a_window_casts_a_shadow_under_its_frame_but_not_maximized() {
    use crate::theme::shadow;
    let mut d = desk();
    // Opened at once, not sliding in, so the frame is where it'll stay.
    d.call(Call::ReduceMotion { on: true });
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    let q = shadow_of(&mut d, frame).expect("a shadow");
    // The frame's own body comes right after it, so it draws over the shadow.
    let list = d.draw_list();
    let layer = list.layers.iter().find(|l| l.key == (frame, 0)).unwrap();
    let at = layer.quads[1].rect;
    assert_eq!(at, d.scene.local_rect(frame).unwrap(), "the frame next, over it");
    // Its rect is the frame moved down, grown by the blur, which it fades over.
    let shape = Rect { y: at.y + shadow::OFFSET_Y, ..at };
    assert_eq!(q.rect, shape.expand(shadow::BLUR));
    assert_eq!(q.blur, shadow::BLUR);
    assert_eq!(q.color, shadow::LIGHT);
    // Nothing that isn't a window has one: the wallpaper, top bar and dock.
    for l in list.layers.iter().filter(|l| l.key.0 != frame) {
        assert!(l.quads.iter().all(|q| !q.is_shadow()), "shell layer {:?} has none", l.key);
    }
    // It isn't a node: clicking where only the shadow is hits nothing in the window.
    let below = at.y + at.h + shadow::OFFSET_Y;
    assert_eq!(d.wm.window_at(&d.scene, at.x + at.w / 2.0, below), None);
    // Maximized, none; restored, back.
    d.maximize_top();
    assert!(d.apps.is_maximized(window));
    assert_eq!(shadow_of(&mut d, frame), None, "maximized casts none");
    d.maximize_top();
    assert!(shadow_of(&mut d, frame).is_some(), "restored casts one again");
    // The dark theme's is darker.
    d.call(Call::Theme { dark: true });
    assert_eq!(shadow_of(&mut d, frame).unwrap().color, shadow::DARK);
}

#[test]
fn a_menu_casts_a_tighter_shadow_that_fades_in_with_it() {
    use crate::theme::{radius, shadow};
    let mut d = desk();
    let (_, list) = song_table(&mut d);
    d.set(list, json!({"context_menu": ["Play next", "Remove"]}));
    let at = row_at(list_rect(&mut d, list), 1);
    d.scene.set_reduce_motion(false); // the table turns it on
    right_click(&mut d, at);
    let m = d.menu.as_ref().expect("the menu opens").rect;
    // Just opened, it and its shadow are still clear; once faded in, the shadow
    // is the theme's, nearer and tighter than a window's.
    let t0 = Instant::now();
    d.tick(t0);
    let start = shadow_of(&mut d, MENU).expect("a menu casts one");
    assert!(start.color.0[3] < shadow::LIGHT.0[3] / 2, "fading in: {:?}", start.color);
    d.tick(t0 + Duration::from_millis(60));
    let mid = shadow_of(&mut d, MENU).unwrap().color.0[3];
    assert!(mid > start.color.0[3] && mid < shadow::LIGHT.0[3], "part way: {mid}");
    d.tick(t0 + Duration::from_millis(400));
    let q = shadow_of(&mut d, MENU).unwrap();
    assert_eq!(q.color, shadow::LIGHT);
    assert_eq!((q.radius, q.blur), (radius::M, shadow::MENU_BLUR));
    const { assert!(shadow::MENU_BLUR < shadow::BLUR && shadow::MENU_OFFSET_Y < shadow::OFFSET_Y) };
    assert_eq!(q.rect, Rect { y: m.y + shadow::MENU_OFFSET_Y, ..m }.expand(shadow::MENU_BLUR));
    assert!(q.is_shadow(), "so occlusion and buffering never count it opaque");
    // The same setting as windows' turns it off.
    d.call(Call::WindowShadows { on: false });
    assert_eq!(shadow_of(&mut d, MENU), None);
    d.call(Call::WindowShadows { on: true });
    assert!(shadow_of(&mut d, MENU).is_some());
    key(&mut d, Key::Escape);
    assert_eq!(shadow_of(&mut d, MENU), None, "gone with it");
}

#[test]
fn the_window_shadows_setting_turns_them_off_and_on_at_once() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    assert!(d.scene.shadows(), "on unless turned off");
    assert!(shadow_of(&mut d, frame).is_some());
    d.scene.clear_dirty();
    d.call(Call::WindowShadows { on: false });
    assert!(d.scene.is_dirty(), "a frame follows, without them");
    assert_eq!(shadow_of(&mut d, frame), None);
    assert!(d.draw_list().layers.iter().flat_map(|l| &l.quads).all(|q| !q.is_shadow()));
    d.scene.clear_dirty();
    d.call(Call::WindowShadows { on: false });
    assert!(!d.scene.is_dirty(), "the same again draws nothing");
    d.call(Call::WindowShadows { on: true });
    assert!(d.scene.is_dirty() && shadow_of(&mut d, frame).is_some());
}

/// The desktop's rect as drawn: the first quad of the first layer.
fn desktop_quad(d: &mut Desktop) -> crate::scene::QuadItem {
    d.draw_list().layers[0].quads[0].clone()
}

fn background(d: &mut Desktop, value: Value) {
    d.call(Call::Background { value: Some(value) });
}

/// A radial gradient's rings fill the screen round its middle, drawn by the
/// backdrop; going back to straight bands, or another kind, leaves none behind.
#[test]
fn a_radial_gradient_background_rings_the_middle_of_the_screen() {
    use crate::scene::{Extent, GradientShape};
    let mut d = desk();
    for (shape, circle) in [("circle", true), ("ellipse", false)] {
        background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "shape": shape}));
        let q = desktop_quad(&mut d);
        let want = GradientShape::Radial {
            circle,
            center: [crate::scene::Length::fraction(0.5); 2],
            size: Extent::FarthestCorner,
        };
        assert_eq!(q.gradient.expect("a gradient").shape, want);
        let list = d.draw_list();
        assert!(crate::render::backdrop(&list, (1280, 800), 1.0).is_some(), "the backdrop's rings draw it");
    }
    background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "angle": 90}));
    assert_eq!(desktop_quad(&mut d).gradient.unwrap().shape, GradientShape::Linear { angle: 90.0 });
    background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "shape": "circle"}));
    background(&mut d, json!({"kind": "drift", "palette": "ocean"}));
    assert!(
        matches!(desktop_quad(&mut d).gradient.unwrap().shape, GradientShape::Linear { .. }),
        "drift is straight"
    );
}

#[test]
fn choosing_a_colour_or_a_gradient_changes_the_desktop_at_once() {
    let mut d = desk();
    d.scene.clear_dirty();
    background(&mut d, json!({"kind": "color", "color": "#336699"}));
    assert!(d.scene.is_dirty());
    let q = desktop_quad(&mut d);
    assert_eq!((q.color, q.gradient), (crate::scene::Rgba([0x33, 0x66, 0x99, 255]), None));

    background(
        &mut d,
        json!({"kind": "gradient", "colors": ["#000000", "#ff0000", "#ffffff"], "stops": [0, 0.2, 1], "angle": 90}),
    );
    let g = desktop_quad(&mut d).gradient.expect("a gradient");
    assert_eq!(g.stops(1.0).len(), 3);
    assert_eq!(g.stops(1.0)[1].at, 0.2);
    assert_eq!(g.shape, crate::scene::GradientShape::Linear { angle: 90.0 }, "to the right");

    // No setting: the theme's gradient, as before.
    d.call(Call::Background { value: None });
    let theme = desktop_quad(&mut d);
    assert!(theme.gradient.is_some());
    assert_eq!(theme.color, d.scene.style(DESKTOP).resolve("$desktop").unwrap());
    let list = d.draw_list();
    assert_eq!((list.particles, list.backdrop_damage), (None, None), "a still background is still");
    // The menu bar's clock wakes it at the next minute, as little as a second
    // away; frames would be 16 ms apart.
    let now = Instant::now();
    assert!(d.next_wake(now) >= now + Duration::from_millis(500), "and wants no frames");
}

#[test]
fn a_photo_background_is_an_image_over_the_desktop_the_compositor_fetches() {
    let mut d = desk();
    let hash = "ab".repeat(32);
    let mut out = d.call(Call::Background {
        value: Some(json!({"kind": "photo", "blob": hash, "fit": "contain", "fill": "#102030"})),
    });
    let node = d.scene.node(DESKTOP_PHOTO).expect("an image node");
    assert_eq!(node.kind, NodeKind::Image);
    assert_eq!(node.props.get("fit"), Some(&json!("contain")));
    assert_eq!((num(&node.props, "w", 0.0), num(&node.props, "h", 0.0)), (1280.0, 800.0));
    assert_eq!(d.scene.top_level()[..2], [DESKTOP, DESKTOP_PHOTO], "just over the desktop");
    assert_eq!(desktop_quad(&mut d).color, crate::scene::Rgba([0x10, 0x20, 0x30, 255]), "on the fill");
    d.relayout();
    out.extend(d.take_outs());
    assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: None }), "{out:?}");

    // The screen growing grows it.
    d.scene.apply_all(demo::resize(1600.0, 900.0));
    d.tick(Instant::now());
    let p = &d.scene.node(DESKTOP_PHOTO).unwrap().props;
    assert_eq!((num(p, "w", 0.0), num(p, "h", 0.0)), (1600.0, 900.0));

    background(&mut d, json!({"kind": "color", "color": "#000000"}));
    assert!(d.scene.node(DESKTOP_PHOTO).is_none(), "another kind takes it away");
}

#[test]
fn a_background_set_before_the_desktop_exists_waits_for_it() {
    let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
    background(&mut d, json!({"kind": "color", "color": "#336699"}));
    d.scene.apply_all(demo::build(1280.0, 800.0, 0));
    d.set_screen(1280.0, 800.0);
    d.tick(Instant::now());
    assert_eq!(desktop_quad(&mut d).color, crate::scene::Rgba([0x33, 0x66, 0x99, 255]));
}

#[test]
fn a_drifting_gradient_changes_at_its_rate_and_damages_only_the_desktop() {
    let mut d = desk();
    background(&mut d, json!({"kind": "drift", "palette": "ocean", "speed": "fast"}));
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    let list = d.draw_list();
    let shows = list.backdrop_damage.clone().expect("where the desktop shows");
    let layer = list.layers.iter().find(|l| l.key.0 == frame).expect("the window's layer");
    let body = layer
        .quads
        .iter()
        .filter(|q| !q.is_shadow())
        .map(|q| q.rect)
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap();
    let middle = Rect { x: body.x + 20.0, y: body.y + 40.0, w: body.w - 40.0, h: body.h - 60.0 };
    assert!(shows.iter().all(|r| r.intersect(&middle).is_empty()), "not under the window: {shows:?}");
    assert!(!shows.is_empty());

    let t0 = Instant::now();
    d.tick(t0);
    assert!(d.next_wake(t0) <= t0 + background::DRIFT_RATE);
    let before = desktop_quad(&mut d).gradient;
    d.scene.clear_dirty();
    d.tick(t0 + background::DRIFT_RATE / 2);
    assert!(!d.scene.is_dirty(), "not due yet");
    d.tick(t0 + background::DRIFT_RATE);
    assert!(d.scene.is_dirty());
    assert_ne!(desktop_quad(&mut d).gradient, before, "it moved on");

    // What that change damages: the desktop that shows, not the window.
    let before = d.draw_list();
    d.tick(t0 + background::DRIFT_RATE * 2);
    let rects = crate::damage::diff(&before, &d.draw_list()).unwrap();
    assert!(!rects.is_empty());
    assert!(rects.iter().all(|r| r.intersect(&middle).is_empty()), "{rects:?}");
}

#[test]
fn an_animated_background_pauses_with_reduce_motion_asleep_and_covered() {
    let mut d = desk();
    background(&mut d, json!({"kind": "drift"}));
    d.draw_list();
    let t0 = Instant::now();
    d.tick(t0);
    let soon = |d: &Desktop, at: Instant| d.next_wake(at) <= at + background::DRIFT_RATE;
    assert!(soon(&d, t0));
    let moves = |d: &mut Desktop, at: Instant| {
        let before = desktop_quad(d).gradient;
        d.tick(at);
        desktop_quad(d).gradient != before
    };
    let mut t = t0;
    let mut step = || {
        t += background::DRIFT_RATE;
        t
    };

    d.call(Call::ReduceMotion { on: true });
    let at = step();
    assert!(!moves(&mut d, at), "reduce motion stops it");
    assert!(!soon(&d, at), "and its frames");
    d.call(Call::ReduceMotion { on: false });
    let at = step();
    d.tick(at);
    let at = step();
    assert!(moves(&mut d, at), "and it carries on");

    // A maximized window hides the whole desktop.
    open(&mut d, 1, json!([]));
    d.maximize_top();
    d.tick(step());
    let shows: f32 = d.draw_list().backdrop_damage.unwrap().iter().map(Rect::area).sum();
    assert!(shows < COVERED * 1280.0 * 800.0, "next to nothing of it shows: {shows}");
    let at = step();
    assert!(!moves(&mut d, at));
    assert!(!soon(&d, at));
    d.maximize_top();
    d.draw_list();
    let at = step();
    d.tick(at);
    let at = step();
    assert!(moves(&mut d, at), "restored, it moves again");

    d.take_outs();
    sleep_past_grace(&mut d);
    let at = step();
    assert!(!moves(&mut d, at), "asleep, it stops");
}

#[test]
fn the_inspector_sees_what_the_background_costs_and_why_it_paused() {
    let mut d = desk();
    let report = |d: &mut Desktop| -> protocol::scene::InspectBackgroundResult {
        d.take_outs();
        serde_json::from_value(answer(&d.call(tool(1, "inspect_background", json!({}))))).unwrap()
    };
    let still = report(&mut d);
    assert_eq!((still.kind.as_str(), still.rate, still.paused, still.frames), ("theme", None, None, 0));

    background(&mut d, json!({"kind": "snow"}));
    d.draw_list();
    let t0 = Instant::now();
    d.tick(t0);
    d.drew_frame(Instant::now(), Duration::from_millis(5));
    assert_eq!(report(&mut d).frames, 0, "a frame before it moved isn't its");
    d.tick(t0 + background::SNOW_RATE);
    d.drew_frame(Instant::now(), Duration::from_millis(20));
    d.drew_frame(Instant::now(), Duration::from_millis(7));
    let r = report(&mut d);
    assert_eq!(
        (r.kind.as_str(), r.paused.as_deref(), r.frames),
        ("snow", None, 1),
        "only the frame it moved in"
    );
    assert!((r.rate.unwrap() - 1.0 / background::SNOW_RATE.as_secs_f64()).abs() < 1e-9, "{r:?}");
    assert!((r.frame_ms - 20.0).abs() < 1e-9 && (r.share - 0.02).abs() < 1e-9, "{r:?}");

    d.call(Call::ReduceMotion { on: true });
    assert_eq!(report(&mut d).paused.as_deref(), Some("reduce motion is on"));
    d.call(Call::ReduceMotion { on: false });
    open(&mut d, 1, json!([]));
    d.maximize_top();
    d.draw_list();
    assert_eq!(report(&mut d).paused.as_deref(), Some("windows cover the desktop"));
    // A still background is never paused, covered or not.
    background(&mut d, json!({"kind": "color", "color": "#336699"}));
    assert_eq!(report(&mut d).paused, None);
}

#[test]
fn snow_falls_in_the_draw_list_at_its_rate() {
    let mut d = desk();
    background(&mut d, json!({"kind": "snow", "density": "heavy", "speed": "slow"}));
    let list = d.draw_list();
    let p = list.particles.expect("snow");
    assert_eq!((p.time, p.per_megapixel), (0.0, background::Density::Heavy.per_megapixel()));
    assert!(desktop_quad(&mut d).gradient.is_some(), "over a night sky");
    let t0 = Instant::now();
    d.tick(t0);
    assert!(d.next_wake(t0) <= t0 + background::SNOW_RATE);
    d.scene.clear_dirty();
    d.tick(t0 + background::SNOW_RATE);
    assert!(d.scene.is_dirty(), "a frame follows");
    let p = d.draw_list().particles.unwrap();
    assert!((p.time - background::SNOW_RATE.as_secs_f32() * 0.5).abs() < 1e-4, "slow is half speed: {p:?}");
}

/// Heavy, fast snow for `seconds` of the desktop's clock from `t0`, a step at
/// a time; returns the time it got to.
fn snow_for(d: &mut Desktop, t0: Instant, seconds: f32) -> Instant {
    let mut t = t0;
    while t < t0 + Duration::from_secs_f32(seconds) {
        d.tick(t);
        t += background::SNOW_RATE;
    }
    t
}

fn heavy_snow(d: &mut Desktop) {
    background(d, json!({"kind": "snow", "density": "heavy", "speed": "fast"}));
    d.draw_list();
}

/// Put an app window's frame at `x`, `y`, `w` wide.
fn place(d: &mut Desktop, frame: NodeId, x: f32, y: f32, w: f32) {
    d.set(frame, json!({"x": x, "y": y, "w": w}));
}

fn cap_of(d: &Desktop, frame: NodeId) -> Option<&Cap> {
    d.snow_caps.get(&frame).map(|(c, _)| c)
}

#[test]
fn snow_settles_on_a_windows_top_while_it_snows() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(&mut d, frame, 300.0, 300.0, 500.0);
    heavy_snow(&mut d);
    let t = snow_for(&mut d, Instant::now(), 20.0);
    let cap = cap_of(&d, frame).expect("a cap").clone();
    assert_eq!(cap.heights().len(), 125, "as wide as the window");
    assert!(cap.area() > 500.0, "snow settled: {}", cap.area());
    // What osctl and the Inspector see.
    d.take_outs();
    let r: protocol::scene::InspectBackgroundResult =
        serde_json::from_value(answer(&d.call(tool(9, "inspect_background", json!({}))))).unwrap();
    let settled = r.settled.expect("settled snow");
    assert_eq!(settled.windows, 1);
    assert!((settled.area - f64::from(cap.area())).abs() < 1e-3);
    // A still background settles none, and what had melts away.
    background(&mut d, json!({"kind": "color", "color": "#336699"}));
    let t = snow_for(&mut d, t, 1.0);
    let melting = cap_of(&d, frame).expect("melting, not gone at once").area();
    assert!(melting < cap.area(), "{melting} of {}", cap.area());
    assert!(d.tick(t), "it wants frames while it melts");
    assert_eq!(d.next_wake(t), t + Duration::from_millis(16));
    let t = snow_for(&mut d, t, 3.0);
    assert!(d.snow_caps.is_empty());
    assert!(d.next_wake(t) > t + Duration::from_millis(16));
}

#[test]
fn turning_settling_off_melts_the_caps_but_the_snow_falls_on() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(&mut d, frame, 300.0, 300.0, 500.0);
    heavy_snow(&mut d);
    let t = snow_for(&mut d, Instant::now(), 10.0);
    assert!(cap_of(&d, frame).unwrap().area() > 0.0);
    d.fill_snow_caps();
    let settled = cap_of(&d, frame).unwrap().area();
    let falling = d.background_clock.seconds();
    background(&mut d, json!({"kind": "snow", "density": "heavy", "speed": "fast", "settle": false}));
    assert_eq!(d.background_clock.seconds(), falling, "the snow's clock isn't reset");
    let t = snow_for(&mut d, t, 1.0);
    assert!(cap_of(&d, frame).unwrap().area() < settled, "melting");
    snow_for(&mut d, t, 4.0);
    assert!(d.snow_caps.is_empty(), "melted, and none settles");
}

/// A window with a full cap, at 300, 300, 500 wide.
fn capped(d: &mut Desktop) -> NodeId {
    let window = open(d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(d, frame, 300.0, 300.0, 500.0);
    d.relayout();
    d.fill_snow_caps();
    frame
}

#[test]
fn minimizing_a_window_bursts_its_snow_off() {
    let mut d = desk();
    let frame = capped(&mut d);
    d.minimize_top();
    assert!(cap_of(&d, frame).is_none());
    assert!(d.flying_snow() > 0);
}

#[test]
fn closing_a_window_bursts_its_snow_off() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    d.call(Call::Cancel { id: 1 });
    assert!(cap_of(&d, frame).is_none());
    assert!(d.flying_snow() > 0);
}

#[test]
fn with_reduce_motion_a_closing_windows_snow_fades_with_it() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    d.call(Call::Cancel { id: 1 });
    assert_eq!(d.flying_snow(), 0);
    // Its layer fades with the window's ghost, then it's forgotten.
    let t = Instant::now();
    d.tick(t);
    d.tick(t + Duration::from_millis(30));
    let list = d.draw_list();
    let effect = |key| list.layers.iter().find(|l| l.key == key).map(|l| l.effect);
    if let Some(e) = effect((frame, 0)) {
        assert_eq!(effect((frame, CAP_PART)), Some(e));
    }
    d.tick(t + Duration::from_secs(3));
    d.draw_list();
    assert!(d.snow_caps.is_empty());
}

#[test]
fn narrowing_a_window_spills_its_snow_off_the_end_as_it_goes() {
    let mut d = desk();
    let frame = capped(&mut d);
    let full = cap_of(&d, frame).unwrap().area();
    place(&mut d, frame, 300.0, 300.0, 300.0);
    d.draw_list();
    let left = cap_of(&d, frame).unwrap();
    assert_eq!(left.heights().len(), 75);
    assert!(left.area() < full * 0.7);
    assert!(d.flying_snow() > 0, "spilled at once, not at the next snowfall step");
    // Widened again, it spills nothing.
    let flying = d.flying_snow();
    place(&mut d, frame, 300.0, 300.0, 500.0);
    d.draw_list();
    assert_eq!(d.flying_snow(), flying);
}

#[test]
fn with_reduce_motion_spilled_snow_just_goes() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let frame = capped(&mut d);
    place(&mut d, frame, 300.0, 300.0, 300.0);
    d.draw_list();
    assert_eq!(cap_of(&d, frame).unwrap().heights().len(), 75);
    d.minimize_top();
    assert_eq!(d.flying_snow(), 0);
}

#[test]
fn snow_settles_only_where_no_other_window_is_over_the_edge() {
    let mut d = desk();
    let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    // b, on top, holds a's top edge from 200 to 600; a, under it, holds b's
    // edge nowhere (b's top is above a's).
    place(&mut d, fa, 200.0, 400.0, 800.0);
    place(&mut d, fb, 100.0, 200.0, 500.0);
    heavy_snow(&mut d);
    snow_for(&mut d, Instant::now(), 40.0);
    let (ca, cb) = (cap_of(&d, fa).unwrap(), cap_of(&d, fb).unwrap());
    assert!(cb.area() > 500.0 && ca.area() > 500.0, "{} {}", ca.area(), cb.area());
    // a's columns under b (to x 600: 100 columns) have only what rolled there.
    let under: f32 = ca.heights()[..90].iter().sum();
    assert_eq!(under, 0.0, "none under the window on top: {:?}", &ca.heights()[..100]);
    assert!(ca.heights()[110..190].iter().sum::<f32>() > 0.0, "some where it's open");
}

#[test]
fn no_snow_settles_on_an_edge_inside_a_window_below() {
    // b is on top, but its top edge lies across a's middle: flakes there have
    // fallen (or drifted) behind a, so none land on b.
    let mut d = desk();
    let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    place(&mut d, fa, 200.0, 200.0, 800.0);
    let a_rect = d.scene.local_rect(fa).unwrap();
    assert!(a_rect.h > 150.0);
    place(&mut d, fb, 400.0, 300.0, 400.0);
    let edges = d.snow_edges();
    let eb = edges.iter().find(|e| e.key == fb).unwrap();
    assert!(eb.open.is_empty(), "{:?}", eb.open);
    heavy_snow(&mut d);
    snow_for(&mut d, Instant::now(), 20.0);
    assert!(cap_of(&d, fb).unwrap().is_bare());
    assert!(cap_of(&d, fa).unwrap().area() > 100.0);
}

#[test]
fn a_cap_moves_with_its_window_and_keeps_its_snow_on_a_resize() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(&mut d, frame, 300.0, 300.0, 400.0);
    heavy_snow(&mut d);
    let mut t = snow_for(&mut d, Instant::now(), 30.0);
    let before = cap_of(&d, frame).unwrap().clone();
    assert!(before.area() > 500.0);
    // Moved: the same snow, carried along (and some more lands).
    background(&mut d, json!({"kind": "snow", "density": "light", "speed": "slow"}));
    place(&mut d, frame, 500.0, 350.0, 400.0);
    // (A new kind of snow starts its clock again: a step or two to see the move.)
    t = snow_for(&mut d, t, 1.0);
    assert_eq!(cap_of(&d, frame).unwrap().heights().len(), 100);
    assert!(cap_of(&d, frame).unwrap().area() >= before.area(), "carried along");
    // The left edge dragged 40 left: the snow stays where it was on screen.
    let held = cap_of(&d, frame).unwrap().heights().to_vec();
    place(&mut d, frame, 460.0, 350.0, 440.0);
    t = snow_for(&mut d, t, 0.2);
    let now = cap_of(&d, frame).unwrap().heights();
    assert_eq!(now.len(), 110);
    assert!(now[..10].iter().all(|h| *h < 1.6), "new room at the left: {:?}", &now[..12]);
    assert!(now[10..].iter().zip(&held).all(|(a, b)| a >= b), "the rest kept, plus any new snow");
    // Closed: its cap goes with it.
    d.call(Call::Cancel { id: 1 });
    d.tick(t + background::SNOW_RATE);
    assert!(cap_of(&d, frame).is_none());
}

#[test]
fn a_cap_is_drawn_as_a_layer_of_its_own_just_under_its_window() {
    let mut d = desk();
    let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    place(&mut d, fa, 100.0, 300.0, 400.0);
    place(&mut d, fb, 600.0, 200.0, 400.0);
    d.relayout();
    let bare = d.draw_list();
    assert!(bare.layers.iter().all(|l| l.key.1 != CAP_PART), "no snow, no caps");

    d.fill_snow_caps();
    let list = d.draw_list();
    let at = |key: (NodeId, u32)| list.layers.iter().position(|l| l.key == key);
    let (wa, ca) = (at((fa, 0)).unwrap(), at((fa, CAP_PART)).expect("a's cap"));
    let (wb, cb) = (at((fb, 0)).unwrap(), at((fb, CAP_PART)).expect("b's cap"));
    assert_eq!((ca, cb), (wa - 1, wb - 1), "each just under its window, over the one below");
    assert!(cb > wa, "b's cap over a");
    let cap = &list.layers[ca];
    assert!(cap.quads.iter().all(|q| q.rect.y >= 300.0 - 11.0 && q.rect.x >= 98.0 && q.rect.x <= 502.0));
    // Snow on a cap changes only the cap's layer, not its window's.
    let window_layer = list.layers[wa].clone();
    let mut shed = Vec::new();
    d.snow_caps.get_mut(&fa).unwrap().0.shed(0.5, 0.0, &mut shed);
    let after = d.draw_list();
    let layer = |l: &crate::scene::DrawList, key| l.layers.iter().find(|x| x.key == key).cloned();
    assert_eq!(layer(&after, (fa, 0)), Some(window_layer));
    assert_ne!(layer(&after, (fa, CAP_PART)), Some(cap.clone()));
    // Moved, its cap goes with it at once, without waiting for the snow.
    place(&mut d, fa, 150.0, 350.0, 400.0);
    let moved = layer(&d.draw_list(), (fa, CAP_PART)).unwrap();
    let left = moved.quads.iter().map(|q| q.rect.x).fold(f32::MAX, f32::min);
    assert!((148.0..=150.0).contains(&left), "{left}");
    // A bare cap draws no layer.
    d.snow_caps.get_mut(&fb).unwrap().0.shed(1.0, 0.0, &mut shed);
    assert!(layer(&d.draw_list(), (fb, CAP_PART)).is_none());
}

#[test]
fn a_cap_fades_and_moves_with_its_window() {
    let mut d = desk();
    let t0 = Instant::now();
    d.tick(t0);
    let ops = json!([{"op": "create", "id": 2, "type": "label", "props": {"text": "hello"}},
                     {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
    // Opened as an app does (`open` ends the animation at once).
    let out = d.call(request(1, "open_window", json!({"title": "T", "width": 400, "height": 300}), true));
    let window = out.iter().find_map(|o| match o {
        Out::Part { data, .. } => data["window"].as_u64(),
        _ => None,
    });
    let window = window.unwrap();
    d.call(request(2, "commit", json!({"window": window, "ops": ops}), false));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    // Opening, the window grows and fades in: its cap does too.
    d.tick(t0 + Duration::from_millis(16));
    d.tick(t0 + Duration::from_millis(60));
    let list = d.draw_list();
    let effect = |key| list.layers.iter().find(|l| l.key == key).map(|l| l.effect);
    let e = effect((frame, 0)).expect("the window");
    assert!(e.is_some(), "animating");
    assert_eq!(effect((frame, CAP_PART)), Some(e));
}

/// Shake window `frame` side to side, 80 px each way 6 times a second, for
/// half a second from `t0`, as a drag would move it.
fn shake(d: &mut Desktop, frame: NodeId, t0: Instant) {
    let r = d.scene.local_rect(frame).unwrap();
    for i in 0..=50 {
        let t = i as f64 * 0.01;
        let x = r.x + 80.0 * (t * 6.0 * std::f64::consts::TAU).sin() as f32;
        d.shake_window(frame, t0 + Duration::from_secs_f64(t), x, r.y);
    }
}

#[test]
fn shaking_a_window_knocks_its_snow_off_in_a_burst_that_falls_away() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    let full = cap_of(&d, frame).unwrap().area();
    let t0 = Instant::now();
    d.tick(t0);
    shake(&mut d, frame, t0);
    let left = cap_of(&d, frame).unwrap().area();
    assert!(left < full * 0.7, "{left} of {full} left");
    assert!(left > 0.0, "partly, not all at once");
    assert!(!d.burst.is_empty());
    let list = d.draw_list();
    let burst = list.layers.iter().position(|l| l.key == BURST_KEY).expect("drawn");
    let window_at = list.layers.iter().position(|l| l.key.0 == frame).unwrap();
    assert!(burst > window_at, "over the window");
    assert!(!list.layers[burst].quads.is_empty());
    // It wants frames while it flies, then is gone.
    let t = t0 + Duration::from_millis(500);
    assert!(d.tick(t));
    assert_eq!(d.next_wake(t), t + Duration::from_millis(16));
    for i in 1..=100 {
        d.tick(t + Duration::from_millis(16 * i));
    }
    assert!(d.burst.is_empty());
    assert!(d.draw_list().layers.iter().all(|l| l.key != BURST_KEY));
}

#[test]
fn moving_a_window_smoothly_keeps_its_snow() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    let full = cap_of(&d, frame).unwrap().area();
    let r = d.scene.local_rect(frame).unwrap();
    let t0 = Instant::now();
    for i in 0..=50 {
        d.shake_window(frame, t0 + Duration::from_millis(10 * i), r.x + 6.0 * i as f32, r.y);
    }
    assert_eq!(cap_of(&d, frame).unwrap().area(), full);
    assert!(d.burst.is_empty());
}

#[test]
fn with_reduce_motion_shaken_snow_just_goes() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    let full = cap_of(&d, frame).unwrap().area();
    shake(&mut d, frame, Instant::now());
    assert!(cap_of(&d, frame).unwrap().area() < full);
    assert!(d.burst.is_empty());
}

#[test]
fn dragging_a_window_by_its_title_bar_watches_it_for_shakes() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    let r = d.scene.local_rect(frame).unwrap();
    press_at(&mut d, (r.x + r.w / 2.0, r.y + 10.0));
    move_to(&mut d, (r.x + r.w / 2.0 + 30.0, r.y + 10.0));
    assert_eq!(d.shaking.as_ref().map(|(f, ..)| *f), Some(frame));
    d.input(Input::Button { pressed: false });
    move_to(&mut d, (r.x, r.y + 200.0));
    assert!(d.shaking.is_none());
}

#[test]
fn a_maximized_window_settles_no_snow() {
    let mut d = desk();
    open(&mut d, 1, json!([]));
    d.maximize_top();
    heavy_snow(&mut d);
    // Covered, the snow pauses: give it a frame of desktop to fall past.
    let frame = d.top_window().unwrap();
    assert!(d.snow_edges().iter().all(|e| e.key != frame));
}

#[test]
fn the_top_bar_closes_the_edge_of_a_window_under_it() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(&mut d, frame, 100.0, BAR_HEIGHT / 2.0, 600.0);
    assert!(d.snow_edges().iter().find(|e| e.key == frame).is_none_or(|e| e.open.is_empty()));
    place(&mut d, frame, 100.0, BAR_HEIGHT + 40.0, 600.0);
    let edges = d.snow_edges();
    let e = edges.iter().find(|e| e.key == frame).expect("its edge");
    assert_eq!(e.open, vec![[100.0, 700.0]], "open all along, under nothing");
}

#[test]
fn a_budget_slows_snow_on_a_big_screen() {
    let rate_at = |w: f32, h: f32, budget: Option<f64>| {
        let mut d = Desktop::with_fonts(w, h, crate::fonts::ui_only());
        d.scene.apply_all(demo::build(w, h, 0));
        d.set_screen(w, h);
        d.set_animation_budget(budget);
        background(&mut d, json!({"kind": "snow"}));
        d.draw_list();
        let rate = d.background_rate().unwrap();
        // And it wakes for it.
        let t0 = Instant::now();
        d.tick(t0);
        assert_eq!(d.next_wake(t0), t0 + rate);
        rate
    };
    let budget = Some(background::V3D_BUDGET);
    let wide = rate_at(3440.0, 1440.0, budget);
    assert!(
        wide > background::SNOW_RATE + Duration::from_millis(20) && wide <= background::SLOWEST,
        "{wide:?}"
    );
    assert_eq!(rate_at(1920.0, 1080.0, budget), background::SNOW_RATE, "1080p");
    assert_eq!(rate_at(3440.0, 1440.0, None), background::SNOW_RATE, "no budget");
}

#[test]
fn moving_a_window_redraws_where_its_shadow_was_and_is() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    let screen = (1280.0, 800.0);
    let mut damage = crate::damage::DamageTracker::new(1);
    let before = shadow_of(&mut d, frame).unwrap().rect;
    damage.next_frame(&d.draw_list(), screen);
    let at = d.scene.local_rect(frame).unwrap();
    d.scene.apply(SceneOp::Set { id: frame, props: props(json!({"x": at.x + 200.0, "y": at.y + 100.0})) });
    let after = shadow_of(&mut d, frame).unwrap().rect;
    let rects = damage.next_frame(&d.draw_list(), screen).expect("a partial redraw");
    // Every part of both shadows, out to the ends of their falloff, is redrawn.
    let covered = |r: Rect| {
        (0..=8).all(|i| {
            (0..=8).all(|j| {
                let (x, y) =
                    (r.x + 0.5 + (r.w - 1.0) * i as f32 / 8.0, r.y + 0.5 + (r.h - 1.0) * j as f32 / 8.0);
                rects.iter().any(|d| d.contains(x, y))
            })
        })
    };
    assert!(covered(before), "the old shadow: {before:?} in {rects:?}");
    assert!(covered(after), "the new shadow: {after:?} in {rects:?}");
}

#[test]
fn hovering_fades_a_controls_colours_and_reduce_motion_skips_it() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "button", "props": {"label": "Go", "x": 20, "y": 20, "w": 80, "h": 32}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let window = open(&mut d, 7, ops);
    let button = global(&d, window, 2);
    let at = center(&mut d, button);
    let t0 = Instant::now();
    d.tick(t0);
    let plain = quad_of(&mut d, button).color;
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    let hover = d.scene.style(button).var("control-hover");
    assert_eq!(quad_of(&mut d, button).color, plain, "the fade starts from the old colour");
    d.tick(t0 + crate::anim::STATE_FADE);
    assert_eq!(quad_of(&mut d, button).color, hover);
    // With reduce motion, it changes at once.
    d.call(Call::ReduceMotion { on: true });
    d.input(Input::MotionTo { x: 5.0, y: 790.0 });
    assert_eq!(quad_of(&mut d, button).color, plain);
    assert!(!d.scene.animating());
}

#[test]
fn windows_slide_in_when_switching_workspaces() {
    let mut d = desk();
    let window = open(&mut d, 7, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    let t0 = Instant::now();
    d.tick(t0);
    d.tick(t0 + MOVE); // the new window has risen into place
    let x = d.scene.screen_rects()[&frame].0.x;
    d.switch_workspace(2);
    d.switch_workspace(1);
    d.relayout();
    assert_eq!(d.scene.screen_rects()[&frame].0.x, x - SLIDE, "coming back to 1, from the left");
    d.tick(t0 + MOVE + MOVE);
    d.relayout();
    assert_eq!(d.scene.screen_rects()[&frame].0.x, x);
}

#[test]
fn a_dialogs_backdrop_fades_in() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "dialog", "props": {"hidden": true, "w": 200, "h": 100}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let window = open(&mut d, 7, ops);
    let t0 = Instant::now();
    d.tick(t0);
    d.call(request(
        9,
        "commit",
        json!({"window": window, "ops": [{"op": "set", "id": 2, "props": {"hidden": false}}]}),
        false,
    ));
    let dialog = global(&d, window, 2);
    let backdrop = |d: &mut Desktop| {
        let style = d.scene.style(dialog);
        let full = style.var("backdrop");
        let list = d.draw_list();
        let alpha = list
            .layers
            .iter()
            .flat_map(|l| l.quads.iter())
            .find(|q| q.color.0[..3] == full.0[..3])
            .map(|q| q.color.0[3]);
        (alpha, full.0[3])
    };
    let (start, full) = backdrop(&mut d);
    assert_eq!(start, Some(0), "invisible as it appears");
    d.tick(t0 + crate::anim::STATE_FADE);
    assert_eq!(backdrop(&mut d).0, Some(full));
}

#[test]
fn style_sheet_edits_restyle_live_and_a_mistake_leaves_out_only_what_it_is_in() {
    use crate::scene::Rgba;
    let hex = |h: &str| Rgba::parse(h).unwrap();
    let mut d = desk();
    let out =
        d.call(request(7, "open_window", json!({"title": "A", "style": "label { color: #111111 }"}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    let ops = json!([
        {"op": "create", "id": 2, "type": "label", "props": {"text": "Hi"}},
        {"op": "create", "id": 3, "type": "button", "props": {"label": "Go"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 1, "child": 3, "index": 1}
    ]);
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let (label, button) = (global(&d, window, 2), global(&d, window, 3));
    let sheets = |v: &[(&str, &str)]| Call::StyleSheets {
        sheets: v.iter().map(|(t, c)| (t.to_string(), c.to_string())).collect(),
    };
    // System edits come after the built-in sheet; the app's own rule still wins
    // for its label, and the app's edits come after that.
    d.call(sheets(&[("system", "button { background: #ff0000 } label { color: #00ff00 }")]));
    assert_eq!(d.scene.style(button).background, Some(hex("#ff0000")));
    assert_eq!(d.scene.style(label).color, hex("#111111"));
    d.call(sheets(&[
        ("system", "button { background: #ff0000 }"),
        ("app:org.example.test", "label { color: #222222 }"),
    ]));
    assert_eq!(d.scene.style(label).color, hex("#222222"));
    // A mistake leaves out only what it's in, as in a browser, for each target:
    // a bad declaration, and the rest of a rule that never closes still counts.
    d.call(sheets(&[
        ("system", "button { background: reddish; border-color: #00ff00 }"),
        ("app:org.example.test", "label { colour: #fff; color: #333333"),
    ]));
    assert_eq!(d.scene.style(button).background, Some(d.scene.style(button).var("control")));
    assert_eq!(d.scene.style(button).border, Some(hex("#00ff00")));
    assert_eq!(d.scene.style(label).color, hex("#333333"));
    // Empty edits, or none, put things back.
    d.call(sheets(&[("system", "")]));
    assert_eq!(d.scene.style(button).background, Some(d.scene.style(button).var("control")));
    assert_eq!(d.scene.style(label).color, hex("#111111"));
    // The prompt keeps the built-in look whatever the edits say.
    d.call(sheets(&[("system", ":root { --text: #ff00ff }")]));
    d.call(prompt_call(9, perm()));
    assert!(d.scene.node(crate::prompt::PROMPT).is_some(), "the prompt is up");
    assert_eq!(d.scene.style(crate::prompt::PROMPT).var("text"), hex("#1f2937"));
    assert_eq!(d.scene.style(button).var("text"), hex("#ff00ff"));
}

#[test]
fn the_compositor_checks_style_sheets_and_hands_out_its_own() {
    let mut d = desk();
    let out =
        d.call(request(1, "check_style", json!({"css": "label {\n  colour: #fff; color: reddish }"}), false));
    assert_eq!(
        out,
        [Out::Respond {
            id: 1,
            result: Ok({
                let colour = json!({"line": 2, "col": 3, "message": "no property \"colour\" (styles set colours, fonts and borders only)"});
                let red = json!({"line": 2, "col": 24, "message": "\"reddish\" isn't a colour: #rgb, #rrggbb (with alpha: #rgba, #rrggbbaa), rgb(), hsl(), a colour name, transparent, currentcolor or var(--name[, fallback])"});
                json!({"error": colour, "errors": [colour, red]})
            })
        }]
    );
    assert_eq!(
        d.call(request(2, "check_style", json!({"css": "label { color: #fff }"}), false)),
        [Out::Respond { id: 2, result: Ok(json!({})) }]
    );
    let [Out::Respond { result: Ok(v), .. }] = &d.call(request(3, "system_style", Value::Null, false))[..]
    else {
        panic!()
    };
    assert!(v["css"].as_str().unwrap().contains("--accent"));
}

#[test]
fn a_press_shows_at_once_and_letting_go_fades() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "button", "props": {"label": "Go", "x": 20, "y": 20, "w": 80, "h": 32}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "listen", "id": 2, "events": ["click"]}
    ]);
    let window = open(&mut d, 7, ops);
    let button = global(&d, window, 2);
    let at = center(&mut d, button);
    let t0 = Instant::now();
    d.tick(t0);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.tick(t0 + crate::anim::STATE_FADE);
    let hover = quad_of(&mut d, button).color;
    d.input(Input::Button { pressed: true });
    let pressed = d.scene.style(button).var("control-pressed");
    assert_eq!(quad_of(&mut d, button).color, pressed, "no fade into a press");
    d.input(Input::Button { pressed: false });
    assert_eq!(quad_of(&mut d, button).color, pressed, "letting go starts from the pressed colour");
    d.tick(t0 + crate::anim::STATE_FADE * 2);
    assert_eq!(quad_of(&mut d, button).color, hover);
    // Toggles and sliders draw their tracks in --track, not the pressed colour.
    assert!(crate::style::SYSTEM.contains("toggle, slider { background: var(--track); }"));
}

#[test]
fn app_style_edits_find_windows_by_the_brokers_word_or_a_hosts_on_a_mac() {
    use crate::scene::Rgba;
    let red = Rgba::parse("#ff0000").unwrap();
    let mut d = desk();
    let open_as = |d: &mut Desktop, id: u64, from: Option<Sender>, app: &str| {
        let params = json!({"title": "W", "app": app});
        let out = d.call(Call::Request { id, from, method: "open_window".into(), params, stream: true });
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else {
            panic!()
        };
        d.apps.content_of(window).unwrap()
    };
    // An app run by hand on a Mac connects with no identity: its host's word counts.
    let mac = open_as(&mut d, 1, Some(Sender::Conn(9)), "org.idealos.gallery");
    // An app the broker knows can't claim to be another.
    let liar = open_as(&mut d, 2, app(), "org.idealos.gallery");
    d.call(Call::StyleSheets {
        sheets: vec![("app:org.idealos.gallery".into(), ":root { --accent: #ff0000 }".into())],
    });
    assert_eq!(d.scene.style(mac).var("accent"), red);
    assert_ne!(d.scene.style(liar).var("accent"), red);
}

#[test]
fn checkboxes_toggles_sliders_and_open_lists_follow_the_pointer() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let hovered = |d: &mut Desktop, n: NodeId| {
        let at = center(d, n);
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        let s = d.scene.style(n);
        (s.background, s.clone())
    };
    let checkbox = global(&d, w, 3);
    let (bg, s) = hovered(&mut d, checkbox);
    assert_eq!(bg, Some(s.var("control-hover")), "checkbox");
    for id in [4, 5] {
        let node = global(&d, w, id);
        let (bg, s) = hovered(&mut d, node);
        assert_eq!(bg, Some(s.var("track-hover")), "toggle and slider: node {id}");
    }
    // Open the select: the item under the pointer is the highlighted one.
    let select = global(&d, w, 6);
    let at = center(&mut d, select);
    click(&mut d, at);
    let menu = d.scene.screen_rects()[&MENU].0;
    let row_y = |d: &Desktop| d.scene.node(MENU + 2).unwrap().props["y"].as_f64().unwrap() as f32;
    assert_eq!(row_y(&d), 4.0, "the chosen value, A, starts highlighted");
    d.input(Input::MotionTo { x: menu.x + 20.0, y: menu.y + 4.0 + 2.5 * ROW });
    assert_eq!(row_y(&d), 4.0 + 2.0 * ROW, "C, under the pointer");
    // Choosing goes by the highlight, so a click there chooses C.
    d.input(Input::Button { pressed: true });
    d.input(Input::Button { pressed: false });
    assert_eq!(d.scene.node(select).unwrap().props["value"], "C");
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

#[test]
fn windows_resize_from_any_edge_with_the_matching_cursor() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let frame = d.apps.frame_of(w).unwrap();
    let f = d.scene.local_rect(frame).unwrap();
    let size = d.apps.size_of(w).unwrap();
    // The left edge: the cursor says so, and dragging moves the window too.
    let at = (f.x + 2.0, f.y + f.h / 2.0);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    assert_eq!(d.cursor_shape(), Shape::ResizeEw);
    d.input(Input::Button { pressed: true });
    d.input(Input::MotionTo { x: at.0 - 50.0, y: at.1 });
    d.input(Input::Button { pressed: false });
    assert_eq!(d.apps.size_of(w).unwrap().0, size.0 + 50);
    assert_eq!(d.scene.local_rect(frame).unwrap().x, f.x - 50.0, "the right edge stays put");
    // Corners and the other edges show their cursors.
    let f = d.scene.local_rect(frame).unwrap();
    let shape_at = |d: &mut Desktop, x: f32, y: f32| {
        d.input(Input::MotionTo { x, y });
        d.cursor_shape()
    };
    assert_eq!(shape_at(&mut d, f.x + f.w - 2.0, f.y + f.h - 2.0), Shape::ResizeNwse);
    assert_eq!(shape_at(&mut d, f.x + 2.0, f.y + f.h - 2.0), Shape::ResizeNesw);
    assert_eq!(shape_at(&mut d, f.x + f.w / 2.0, f.y + f.h - 2.0), Shape::ResizeNs);
    assert_eq!(shape_at(&mut d, f.x + f.w / 2.0, f.y + f.h / 2.0), Shape::Arrow);
}

#[test]
fn holding_says_what_a_press_is_dragging_until_it_lets_go() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let f = d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap();
    assert_eq!(d.holding(), None);
    // The title bar moves the window.
    d.input(Input::MotionTo { x: f.x + 60.0, y: f.y + 18.0 });
    assert_eq!(d.holding(), None, "hovering holds nothing");
    d.input(Input::Button { pressed: true });
    assert_eq!(d.holding(), Some("move"));
    d.input(Input::MotionTo { x: f.x + 90.0, y: f.y + 40.0 });
    assert_eq!(d.holding(), Some("move"));
    d.input(Input::Button { pressed: false });
    assert_eq!(d.holding(), None);
    // A corner resizes it.
    let f = d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap();
    d.input(Input::MotionTo { x: f.x + f.w - 2.0, y: f.y + f.h - 2.0 });
    d.input(Input::Button { pressed: true });
    assert_eq!(d.holding(), Some("resize"));
    d.input(Input::Button { pressed: false });
    assert_eq!(d.holding(), None);
}

#[test]
fn a_window_being_resized_is_drawn_directly_only_when_the_setting_says() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let frame = d.apps.frame_of(w).unwrap();
    let f = d.scene.local_rect(frame).unwrap();
    let resize = |d: &mut Desktop| {
        d.input(Input::MotionTo { x: f.x + f.w - 2.0, y: f.y + f.h - 2.0 });
        d.input(Input::Button { pressed: true });
        assert_eq!(d.holding(), Some("resize"));
    };
    // Off: buffered as any other window, even while resized.
    resize(&mut d);
    assert_eq!(d.buffering(), crate::render::Buffering::default());
    d.input(Input::Button { pressed: false });
    // On: only while it's being resized.
    d.call(Call::BufferedDirectResize { on: true });
    d.call(Call::BufferedOpaque { on: true });
    assert!(d.buffering().direct.is_empty(), "nothing is being resized");
    assert!(d.buffering().opaque);
    resize(&mut d);
    assert_eq!(d.buffering().direct, vec![frame]);
    d.input(Input::Button { pressed: false });
    assert!(d.buffering().direct.is_empty(), "the resize ended");
}

#[test]
fn a_resizing_app_hears_its_size_during_the_drag_at_most_every_100_ms() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let frame = d.apps.frame_of(w).unwrap();
    let f = d.scene.local_rect(frame).unwrap();
    let (w0, h0) = d.apps.size_of(w).unwrap();
    // The sizes the app was told, among what went out.
    let sizes = |outs: Vec<Out>| -> Vec<(u64, u64)> {
        outs.into_iter()
            .filter_map(|o| match o {
                Out::Part { id: 7, data } if data["kind"] == "resized" => {
                    Some((data["width"].as_u64().unwrap(), data["height"].as_u64().unwrap()))
                }
                _ => None,
            })
            .collect()
    };
    let corner = (f.x + f.w - 2.0, f.y + f.h - 2.0);
    d.input(Input::MotionTo { x: corner.0, y: corner.1 });
    d.input(Input::Button { pressed: true });
    let to = |d: &mut Desktop, dx: f32| sizes(d.input(Input::MotionTo { x: corner.0 + dx, y: corner.1 }).1);
    // The first change is told at once; the next ones, within 100 ms, wait.
    assert_eq!(to(&mut d, 10.0), [(u64::from(w0) + 10, u64::from(h0))]);
    assert_eq!(to(&mut d, 20.0), []);
    assert_eq!(to(&mut d, 30.0), []);
    // The pointer stops: once it's due, the next tick tells the newest size.
    d.tick(Instant::now());
    assert_eq!(sizes(d.take_outs()), [], "not due yet");
    assert!(d.next_wake(Instant::now()) <= Instant::now() + LIVE_RESIZE, "it wakes the loop for it");
    d.tick(Instant::now() + LIVE_RESIZE);
    assert_eq!(sizes(d.take_outs()), [(u64::from(w0) + 30, u64::from(h0))]);
    d.tick(Instant::now() + 2 * LIVE_RESIZE);
    assert_eq!(sizes(d.take_outs()), [], "told once");
    // A last move, then letting go: the final size, once.
    assert_eq!(to(&mut d, 45.0), []);
    let (_, outs) = d.input(Input::Button { pressed: false });
    assert_eq!(sizes(outs), [(u64::from(w0) + 45, u64::from(h0))]);
    assert_eq!(d.apps.size_of(w), Some((w0 + 45, h0)));
}

#[test]
fn title_bars_show_hover_pressed_and_which_window_is_active() {
    let mut d = desk();
    let a = open(&mut d, 7, json!([]));
    let b = open(&mut d, 8, json!([]));
    d.draw_list();
    let bar = |d: &Desktop, w: u64| d.apps.title_parts(w).unwrap()[0];
    let has = |d: &Desktop, n: NodeId, k: &str| d.scene.node(n).unwrap().props.get(k) == Some(&json!(true));
    assert!(has(&d, bar(&d, b), "_active") && !has(&d, bar(&d, a), "_active"), "the frontmost is active");
    let s = d.scene.style(bar(&d, b));
    assert_eq!(s.background, Some(s.var("titlebar-active")));
    assert_eq!(d.scene.style(bar(&d, a)).background, Some(s.var("titlebar")));
    assert!(s.background_image.is_none(), "plain, without the candy-cane setting");
    // Hover the active one's title bar, then press it to drag.
    let f = d.scene.local_rect(d.apps.frame_of(b).unwrap()).unwrap();
    d.input(Input::MotionTo { x: f.x + 60.0, y: f.y + 18.0 });
    assert!(has(&d, bar(&d, b), "_hover"));
    assert_eq!(d.scene.style(bar(&d, b)).background, Some(s.var("titlebar-hover")));
    d.input(Input::Button { pressed: true });
    assert_eq!(d.scene.style(bar(&d, b)).background, Some(s.var("titlebar-pressed")));
    d.input(Input::Button { pressed: false });
    assert!(!has(&d, bar(&d, b), "pressed"));
}

#[test]
fn a_candy_cane_title_has_a_backing_that_fits_it_and_follows_the_setting() {
    let mut d = desk();
    let a = open(&mut d, 7, json!([]));
    d.draw_list();
    let back = d.apps.title_back(a).unwrap();
    let title = d.apps.title_parts(a).unwrap()[2];
    let hidden = |d: &Desktop| d.scene.node(back).unwrap().props.get("hidden") == Some(&json!(true));
    let rect = |d: &Desktop, n: NodeId| d.scene.local_rect(n).unwrap();
    assert!(hidden(&d), "no backing on a plain title bar");
    d.call(Call::CandyCaneTitleBars { on: true });
    assert!(!hidden(&d));
    // As wide as the title's text and a margin each side, starting before it.
    let text = d.scene.node(title).unwrap().props["text"].as_str().unwrap().to_owned();
    let width = d.layout.text_width(&text, &d.font_of(title));
    let (b, t) = (rect(&d, back), rect(&d, title));
    assert!(width > 0.0 && (b.w - (width + 16.0)).abs() < 0.5, "{} for a title {width} wide", b.w);
    assert!(b.x < t.x && b.y < t.y && b.y + b.h > t.y + t.h, "around the title: {b:?} {t:?}");
    assert_eq!(d.scene.style(back).background, Some(d.scene.style(back).var("candy-label")));
    // A window opened now has one too, and turning it off hides them.
    let b2 = open(&mut d, 8, json!([]));
    assert!(d.scene.node(d.apps.title_back(b2).unwrap()).unwrap().props.get("hidden") != Some(&json!(true)));
    d.call(Call::CandyCaneTitleBars { on: false });
    assert!(hidden(&d));
}

#[test]
fn the_candy_cane_setting_stripes_every_title_bar_in_each_state_and_back() {
    let mut d = desk();
    let a = open(&mut d, 7, json!([]));
    let b = open(&mut d, 8, json!([]));
    d.draw_list();
    let parts = |d: &Desktop, w: u64| d.apps.title_parts(w).unwrap();
    let s = d.scene.style(parts(&d, b)[0]);
    // The state's stripe colour (two stops), then its base, repeating; for the
    // rounded top and the filler under it alike.
    let stripes = |d: &Desktop, n: NodeId| {
        d.scene.style(n).background_image.as_deref().map(|g| {
            let colors: Vec<_> = g.colors().collect();
            (g.repeating, colors[0], colors[2])
        })
    };
    let want =
        |state: &str| Some((true, s.var(&format!("candy-stripe{state}")), s.var(&format!("candy{state}"))));
    d.call(Call::CandyCaneTitleBars { on: true });
    for n in &parts(&d, b)[..2] {
        assert_eq!(stripes(&d, *n), want("-active"));
    }
    assert_eq!(stripes(&d, parts(&d, a)[0]), want(""));
    // A window opened now has them too.
    let c = open(&mut d, 9, json!([]));
    d.draw_list();
    assert_eq!(stripes(&d, parts(&d, c)[1]), want("-active"));
    assert_eq!(stripes(&d, parts(&d, b)[0]), want(""), "no longer the active one");
    // Hovered and pressed.
    let f = d.scene.local_rect(d.apps.frame_of(c).unwrap()).unwrap();
    d.input(Input::MotionTo { x: f.x + 60.0, y: f.y + 18.0 });
    assert_eq!(stripes(&d, parts(&d, c)[0]), want("-hover"));
    d.input(Input::Button { pressed: true });
    assert_eq!(stripes(&d, parts(&d, c)[0]), want("-pressed"));
    d.input(Input::Button { pressed: false });
    // Off again: plain.
    d.call(Call::CandyCaneTitleBars { on: false });
    for w in [a, b, c] {
        assert_eq!(stripes(&d, parts(&d, w)[0]), None);
        assert_eq!(stripes(&d, parts(&d, w)[1]), None);
    }
}

#[test]
fn holding_a_select_open_and_letting_go_on_an_item_chooses_it() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let select = global(&d, w, 6);
    let at = center(&mut d, select);
    // A click opens the list and leaves it open.
    click(&mut d, at);
    assert!(d.menu.is_some());
    d.close_menu();
    // Press, drag to the third item and let go: chosen.
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    d.input(Input::Button { pressed: true });
    let m = d.menu.as_ref().unwrap().rect;
    d.input(Input::MotionTo { x: m.x + 20.0, y: m.y + 4.0 + 2.5 * ROW });
    d.input(Input::Button { pressed: false });
    assert!(d.menu.is_none());
    assert_eq!(d.scene.node(select).unwrap().props["value"], "C");
}

#[test]
fn scroll_thumbs_drag_and_show_hover_while_mouse_drags_on_content_dont_scroll() {
    let mut d = desk();
    let (_, scroll) = scrolling(&mut d);
    let (r, _) = d.scene.screen_rects()[&scroll];
    // A mouse drag on the content leaves it where it is.
    let mid = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    d.input(Input::MotionTo { x: mid.0, y: mid.1 });
    d.input(Input::Button { pressed: true });
    d.input(Input::MotionTo { x: mid.0, y: mid.1 - 100.0 });
    d.input(Input::Button { pressed: false });
    assert_eq!(prop(&d, scroll, "_scroll").as_f64().unwrap_or(0.0), 0.0);
    // Over the thumb: it shows hover; dragging it to the bottom scrolls to the end.
    let t = crate::draw::scroll_thumb(r, &d.scene.node(scroll).unwrap().props).unwrap();
    d.input(Input::MotionTo { x: t.x + 2.0, y: t.y + 5.0 });
    assert_eq!(prop(&d, scroll, "_thumb"), "hover");
    d.input(Input::Button { pressed: true });
    assert_eq!(prop(&d, scroll, "_thumb"), "active");
    d.input(Input::MotionTo { x: t.x + 2.0, y: r.y + r.h + 50.0 });
    d.input(Input::Button { pressed: false });
    let extent = d.scroll_extent(scroll);
    assert_eq!(prop(&d, scroll, "_scroll").as_f64().unwrap() as f32, extent);
}

#[test]
fn a_split_divider_shows_hover_and_a_resize_cursor() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.5}},
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 4, "type": "vstack", "props": {}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]),
    );
    let split = global(&d, w, 2);
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&split];
    let divider = r.x + prop(&d, split, "_divider").as_f64().unwrap() as f32 + DIVIDER / 2.0;
    d.input(Input::MotionTo { x: divider, y: r.y + 50.0 });
    assert_eq!(d.cursor_shape(), Shape::ResizeEw);
    let s = d.scene.style(split);
    assert_eq!(s.border, Some(s.var("divider-hover")));
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 50.0 });
    assert_eq!(d.cursor_shape(), Shape::Arrow);
    assert_eq!(d.scene.style(split).border, Some(s.var("control")));
}

// --- The media control ---------------------------------------------------------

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

#[test]
fn media_keys_go_to_audiod_wherever_the_focus_is() {
    use crate::input::MediaKey;
    let mut d = desk();
    let window = open(&mut d, 1, widgets());
    let field = global(&d, window, 7);
    let at = center(&mut d, field);
    click(&mut d, at);
    assert_eq!(d.focus, Some(field), "a text field has the focus");
    let out = d.input(Input::Media(MediaKey::PlayPause)).1;
    assert_eq!(audio_requests(&out), [("toggle".to_owned(), json!({}))]);
    assert!(events(&out).is_empty(), "the app hears nothing of it");
    // The volume keys step from the volume audiod last reported.
    assert!(audio_requests(&d.input(Input::Media(MediaKey::VolumeUp)).1).is_empty(), "no status yet");
    d.call(audio_status("playing", 0.5));
    let out = d.input(Input::Media(MediaKey::VolumeUp)).1;
    assert_eq!(audio_requests(&out), [("volume".to_owned(), json!({"volume": 0.55}))]);
}

#[test]
fn media_keys_work_while_a_prompt_asks() {
    use crate::input::MediaKey;
    let mut d = desk();
    d.prompts.push_back(Ask::Perm {
        id: 9,
        params: serde_json::from_value(json!({"app": "x", "name": "X", "asks": ["a"]})).unwrap(),
    });
    let out = d.input(Input::Media(MediaKey::Next)).1;
    assert_eq!(audio_requests(&out), [("next".to_owned(), json!({}))]);
    assert_eq!(d.prompts.len(), 1, "the prompt is still waiting for its answer");
}

#[test]
fn the_top_bar_follows_audiod_and_controls_it() {
    let mut d = desk();
    let hidden = |d: &Desktop| prop(d, 22, "hidden") == json!(true);
    assert!(hidden(&d), "nothing playing: no control");
    d.call(audio_status("playing", 1.0));
    assert!(!hidden(&d));
    assert_eq!(prop(&d, 24, "text"), "Shadowboxer — Fiona Apple");
    assert_eq!(prop(&d, 22, "icon"), "pause");
    let play = center(&mut d, 22);
    assert_eq!(audio_requests(&click(&mut d, play)), [("toggle".to_owned(), json!({}))]);
    let next = center(&mut d, 23);
    assert_eq!(audio_requests(&click(&mut d, next)), [("next".to_owned(), json!({}))]);
    d.call(audio_status("paused", 1.0));
    assert_eq!(prop(&d, 22, "icon"), "play");
    // A resize puts the bar back together, with what's playing still on it.
    d.set_screen(1024.0, 768.0);
    assert!(!hidden(&d));
    // audiod went away: the control goes with it.
    d.call(Call::Audio(None));
    assert!(hidden(&d));
    assert!(audio_requests(&click(&mut d, play)).is_empty());
}

#[test]
fn clicking_whats_playing_shows_music() {
    let mut d = desk();
    d.call(audio_status("playing", 1.0));
    let title = center(&mut d, 24);
    // Not running: session starts it.
    let out = click(&mut d, title);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
            if to == "session" && method == "launch" && params["app"] == media::MUSIC_APP)),
        "{out:?}"
    );
    // Running on another workspace: that workspace, with its window on top.
    let music = Some(Sender::App { app: media::MUSIC_APP.into(), conn: 4 });
    let out = d.call(Call::Request {
        id: 50,
        from: music,
        method: "open_window".into(),
        params: json!({"title": "Music", "width": 400, "height": 300}),
        stream: true,
    });
    assert!(matches!(&out[..], [Out::Part { .. }]), "{out:?}");
    let frame = d.apps.frame_of_app(media::MUSIC_APP).unwrap();
    d.set(frame, json!({"workspace": 3}));
    d.switch_workspace(1);
    open(&mut d, 1, widgets()); // another app's window above it
    let out = click(&mut d, title);
    assert!(!out.iter().any(|o| matches!(o, Out::Request { to, .. } if to == "session")), "not restarted");
    assert_eq!(d.workspace, 3);
    assert_eq!(d.top_window(), Some(frame));
}

// --- The layout inspector ------------------------------------------------------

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

#[test]
fn tools_see_what_each_window_takes_in_the_compositor() {
    let mut d = desk();
    let w = inspected(&mut d);
    let frame = d.apps.frame_of(w).unwrap();
    let memory = |d: &mut Desktop| {
        let r: protocol::scene::InspectWindowsResult =
            serde_json::from_value(answer(&d.call(tool(1, "inspect_windows", json!({}))))).unwrap();
        r.windows.iter().find(|x| x.window == w).unwrap().memory
    };
    let before = memory(&mut d);
    assert_eq!((before.buffer, before.images, before.surfaces), (0, 0, 0), "not drawn buffered yet");
    assert!(before.nodes >= 6, "its five nodes, its content and its frame: {before:?}");

    // The buffer is the renderer's to say, by the root child it drew a layer
    // from: the window's frame. A picture shown twice counts once.
    assert!(d.draw_list().layers.iter().any(|l| l.key.0 == frame), "a layer drawn from its frame");
    d.set_buffer_bytes(HashMap::from([(frame, 4_194_304), (frame + 1000, 1)]));
    let hash = "ab".repeat(32);
    let image = crate::image::Image { width: 4, height: 2, rgba: vec![0; 32] };
    d.images.insert(hash.clone(), Cached::frame(Some(std::sync::Arc::new(image)), None, (4, 2), 0));
    let ops = json!([
        {"op": "create", "id": 20, "type": "image", "props": {"blob": hash}},
        {"op": "create", "id": 21, "type": "image", "props": {"blob": hash}},
        {"op": "insert", "parent": 1, "child": 20, "index": 0},
        {"op": "insert", "parent": 1, "child": 21, "index": 1}
    ]);
    let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
    let after = memory(&mut d);
    assert_eq!(after.buffer, 4_194_304);
    assert_eq!(after.images, 32);
    assert_eq!(after.nodes, before.nodes + 2);

    // The window's own answers say the same.
    let tree: protocol::scene::InspectTreeResult =
        serde_json::from_value(answer(&d.call(tool(3, "inspect_tree", json!({"window": w}))))).unwrap();
    assert_eq!(tree.window.memory, after);
}

#[test]
fn tools_see_a_windows_tree_with_where_each_node_is_drawn_but_not_secrets() {
    let mut d = desk();
    let w = inspected(&mut d);
    let tree: protocol::scene::InspectTreeResult =
        serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap();
    assert_eq!(tree.window.window, w);
    assert_eq!(tree.window.owner.as_deref(), Some("org.example.test"));
    assert!(tree.window.active);
    assert_eq!(tree.omitted, 0);
    let content = &tree.root;
    assert_eq!((content.id, content.system, content.kind), (1, false, NodeKind::Group));
    let stack = &content.children[0];
    assert_eq!((stack.id, stack.kind), (2, NodeKind::Vstack));
    let [button, field, label, hidden] = &stack.children[..] else { panic!("{:?}", stack.children) };

    // Where layout put them: inside the stack's padding, a gap of 6 apart.
    let s = stack.rect.unwrap();
    let b = button.rect.unwrap();
    let f = field.rect.unwrap();
    assert_eq!((b.x, b.y), (s.x + 10.0, s.y + 10.0));
    assert_eq!(f.y, b.y + b.h + 6.0);
    assert_eq!(button.props["class"], "primary");
    assert!(button.style.font_size > 0.0);
    // The SDK's name for the app function that made a node goes through as it is.
    assert_eq!(stack.props["debug"], "saveForm");

    // A password's text never leaves; long strings are cut short.
    assert!(!field.props.contains_key("value"), "{:?}", field.props);
    let text = label.props["text"].as_str().unwrap();
    assert_eq!(text.chars().count(), 201);
    assert!(text.ends_with('…'));
    // A hidden node is there, but not drawn.
    assert_eq!((hidden.id, hidden.rect), (6, None));

    // By app, or the frontmost window.
    let by_app = answer(&d.call(tool(2, "inspect_tree", json!({"app": "org.example.test"}))));
    assert_eq!(by_app["window"]["window"], w);
    let front = answer(&d.call(tool(3, "inspect_tree", json!({}))));
    assert_eq!(front["window"]["window"], w);
    let none = d.call(tool(4, "inspect_tree", json!({"window": 99})));
    assert!(matches!(&none[..], [Out::Respond { result: Err(e), .. }] if e.code == "not_found"), "{none:?}");
}

#[test]
fn the_tree_says_what_text_needs_and_whether_the_content_takes_more_height() {
    let mut d = desk();
    let tree = |d: &mut Desktop, w: u64| -> protocol::scene::InspectTreeResult {
        serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap()
    };
    // A column of things all their own height, one a button too narrow for its label.
    let fixed = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10, "align": "start"}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "A rather long label", "w": 40}},
            {"op": "create", "id": 4, "type": "label", "props": {"text": "Fits"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]),
    );
    let t = tree(&mut d, fixed);
    let [button, label] = &t.root.children[0].children[..] else { panic!("{:?}", t.root) };
    let (b, need) = (button.rect.unwrap(), button.content.unwrap());
    assert_eq!(b.w, 40.0);
    assert!(need.w > 100.0, "the label and the button's padding: {need:?}");
    let (l, need) = (label.rect.unwrap(), label.content.unwrap());
    assert!(need.w <= l.w && need.h <= l.h, "{need:?} in {l:?}");
    assert_eq!(t.root.children[0].content, None, "a stack has no text of its own");
    assert_eq!(t.follows_height, Some(false), "nothing in it grows when the window does");

    // The same with a scroll view taking what's left: it grows with the window.
    let growing = open(
        &mut d,
        2,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {}},
            {"op": "create", "id": 3, "type": "label", "props": {"text": "Title"}},
            {"op": "create", "id": 4, "type": "scroll", "props": {"grow": 1}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]),
    );
    assert_eq!(tree(&mut d, growing).follows_height, Some(true));
    // Laying it out taller to see left the window as it was.
    let scroll = global(&d, growing, 4);
    let before = d.scene.layout_rect(scroll);
    tree(&mut d, growing);
    assert_eq!(d.scene.layout_rect(scroll), before);
}

#[test]
fn apps_may_not_inspect_or_change_the_overlay() {
    let mut d = desk();
    let w = inspected(&mut d);
    let label = global(&d, w, 3);
    for method in [
        "inspect_windows",
        "inspect_tree",
        "inspect_at",
        "inspect_overlay",
        "inspect_set",
        "inspect_reset",
        "inspect_background",
        "inspect_pick",
    ] {
        let params = json!({"x": 1, "y": 1, "hover": true, "node": 3, "props": {"label": "Mine now"}});
        let out = d.call(request(1, method, params, false));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
            "{method}: {out:?}"
        );
    }
    assert!(!d.inspector.active());
    assert_eq!(d.prop(label, "label"), Some(&json!("Save")));
}

#[test]
fn an_app_granted_inspect_may_inspect_and_change_other_windows() {
    let mut d = desk();
    let w = inspected(&mut d);
    let inspector = || Some(Sender::App { app: "org.idealos.inspector".into(), conn: 8 });
    let ask = |d: &mut Desktop, id: u64, method: &str, params: Value| {
        d.call(Call::Request { id, from: inspector(), method: method.into(), params, stream: false })
    };
    let denied = ask(&mut d, 1, "inspect_tree", json!({"window": w}));
    assert!(
        matches!(&denied[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
        "{denied:?}"
    );
    grant(
        &mut d,
        1,
        json!([{"id": 1, "app": "org.idealos.inspector", "capability": "inspect", "granted": 0, "by": "t"}]),
    );
    let tree = answer(&ask(&mut d, 2, "inspect_tree", json!({"window": w})));
    assert_eq!(tree["window"]["window"], w);
    answer(&ask(&mut d, 3, "inspect_set", json!({"window": w, "node": 3, "props": {"label": "Mine"}})));
    assert_eq!(d.prop(global(&d, w, 3), "label"), Some(&json!("Mine")));
    // Screenshots are still for tools only.
    let shot = d.call(Call::Screenshot { id: 4, from: inspector(), params: json!({}), fd: None });
    assert!(
        matches!(&shot[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
        "{shot:?}"
    );
}

fn pick(d: &mut Desktop, id: u64) -> Vec<Out> {
    d.call(Call::Request {
        id,
        from: Some(Sender::Conn(9)),
        method: "inspect_pick".into(),
        params: Value::Null,
        stream: true,
    })
}

#[test]
fn a_pick_takes_the_next_click_on_an_apps_node_instead_of_the_app() {
    let mut d = desk();
    let w = inspected(&mut d);
    let listen = json!([{"op": "listen", "id": 3, "events": ["click"]}]);
    d.call(request(2, "commit", json!({"window": w, "ops": listen}), false));
    assert!(pick(&mut d, 50).is_empty(), "nothing yet: it waits for a click");
    assert!(d.inspector.state.hover, "the hover box shows what a click would pick");

    // A click on the button: picked, and the app hears nothing.
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    let out = click(&mut d, at);
    let picked: Vec<&Value> = out
        .iter()
        .filter_map(|o| match o {
            Out::Part { id: 50, data } => Some(data),
            _ => None,
        })
        .collect();
    assert_eq!(picked, [&json!({"window": w, "node": 3})], "{out:?}");
    assert!(out.iter().any(|o| matches!(o, Out::Respond { id: 50, result: Ok(Value::Null) })), "it ends");
    assert!(events(&out).is_empty(), "the app got no click: {out:?}");
    assert!(!d.inspector.state.hover, "the hover box goes back off");
    // The next click is the app's again.
    assert_eq!(events(&click(&mut d, at)), [(3, "click".into(), Value::Null)]);

    // A click in the stack's padding picks the stack.
    pick(&mut d, 51);
    let (s, _) = d.scene.screen_rects()[&global(&d, w, 2)];
    let out = click(&mut d, (s.x + 3.0, s.y + 3.0));
    assert!(out.contains(&Out::Part { id: 51, data: json!({"window": w, "node": 2}) }), "{out:?}");
}

#[test]
fn escape_or_cancelling_ends_a_pick_and_the_hover_box_goes_back_as_it_was() {
    let mut d = desk();
    let w = inspected(&mut d);
    pick(&mut d, 60);
    let out = key(&mut d, Key::Escape);
    assert_eq!(out, [Out::Respond { id: 60, result: Ok(Value::Null) }]);
    assert!(!d.inspector.state.hover);

    // With the hover box on already, it stays on after.
    d.set_inspector(protocol::scene::InspectOverlayParams { hover: Some(true), ..Default::default() });
    pick(&mut d, 61);
    assert!(d.call(Call::Cancel { id: 61 }).is_empty(), "a cancelled pick isn't answered");
    assert!(d.inspector.state.hover);
    d.set_inspector(protocol::scene::InspectOverlayParams { hover: Some(false), ..Default::default() });
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    assert!(click(&mut d, at).iter().all(|o| !matches!(o, Out::Part { id: 61, .. })));

    // A second pick replaces the first, which ends without a node.
    pick(&mut d, 62);
    let out = pick(&mut d, 63);
    assert_eq!(out, [Out::Respond { id: 62, result: Ok(Value::Null) }]);
    let out = click(&mut d, at);
    assert!(out.contains(&Out::Part { id: 63, data: json!({"window": w, "node": 3}) }), "{out:?}");
    assert!(!d.inspector.state.hover, "back as it was before the first");

    // Not streamed: refused.
    let out = d.call(tool(64, "inspect_pick", Value::Null));
    assert!(matches!(&out[..], [Out::Respond { result: Err(_), .. }]), "{out:?}");
}

#[test]
fn tools_change_how_an_apps_node_looks_until_they_reset_it() {
    let mut d = desk();
    let w = inspected(&mut d);
    let button = global(&d, w, 3);
    let tree = |d: &mut Desktop| -> protocol::scene::InspectTreeResult {
        serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap()
    };
    let before = tree(&mut d).root.children[0].children[0].content.unwrap();

    let set = json!({"window": w, "node": 3, "props": {"label": "Save everything", "icon": "save"}});
    let node: protocol::scene::InspectNode =
        serde_json::from_value(answer(&d.call(tool(2, "inspect_set", set)))).unwrap();
    assert_eq!((node.id, node.kind), (3, NodeKind::Button));
    assert_eq!((&node.props["label"], &node.props["icon"]), (&json!("Save everything"), &json!("save")));
    // What the app had: its label, and no icon at all.
    assert_eq!(node.overridden, props(json!({"label": "Save", "icon": null})));
    assert!(node.content.unwrap().w > before.w, "laid out again: {before:?} → {:?}", node.content);
    assert!(d.scene.is_dirty(), "and drawn again");
    assert_eq!(d.prop(button, "label"), Some(&json!("Save everything")));

    // The app keeps the label current: its new value waits, and the inspector's
    // stays. Props the inspector didn't set still change.
    let ops = json!([{"op": "set", "id": 3, "props": {"label": "Saved", "class": "done"}}]);
    let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
    assert!(matches!(&out[..], [Out::Respond { result: Ok(_), .. }]), "{out:?}");
    assert_eq!(d.prop(button, "label"), Some(&json!("Save everything")));
    assert_eq!(d.prop(button, "class"), Some(&json!("done")));
    let shown = tree(&mut d).root.children[0].children[0].clone();
    assert_eq!(shown.overridden["label"], "Saved", "the app's newest value, kept aside");

    // Resetting the label brings back the app's newest value; the icon stays.
    let r = answer(&d.call(tool(3, "inspect_reset", json!({"window": w, "node": 3, "props": ["label"]}))));
    assert_eq!(r["reset"], 1);
    assert_eq!(d.prop(button, "label"), Some(&json!("Saved")));
    assert_eq!(d.prop(button, "icon"), Some(&json!("save")));
    // Resetting the window takes away the icon the app never had.
    let r = answer(&d.call(tool(4, "inspect_reset", json!({"window": w}))));
    assert_eq!(r["reset"], 1);
    assert_eq!(d.prop(button, "icon"), None);
    assert!(tree(&mut d).root.children[0].children[0].overridden.is_empty());
    let r = answer(&d.call(tool(5, "inspect_reset", json!({"window": w}))));
    assert_eq!(r["reset"], 0, "nothing left to reset");
}

#[test]
fn the_inspector_changes_how_nodes_look_not_what_they_hold() {
    let mut d = desk();
    let w = inspected(&mut d);
    let mut refused = |node: u64, props: Value| -> (String, String) {
        let params = json!({"window": w, "node": node, "props": props});
        match &d.call(tool(9, "inspect_set", params))[..] {
            [Out::Respond { result: Err(e), .. }] => (e.code.clone(), e.message.clone()),
            other => panic!("{props}: {other:?}"),
        }
    };
    let bad = code::BAD_REQUEST.to_owned();
    // A password field's text, a widget's value, a terminal's session: not its to change.
    assert_eq!(refused(4, json!({"secret": false})).0, bad);
    assert_eq!(refused(4, json!({"value": "shown"})).0, bad);
    assert_eq!(refused(3, json!({"pty": 7})).0, bad);
    // Values of the wrong kind, and icons Lucide doesn't have.
    assert_eq!(refused(3, json!({"size": "big"})).0, bad);
    assert_eq!(refused(2, json!({"padding": [1, 2, 3]})).0, bad);
    assert_eq!(refused(2, json!({"wrap": "yes"})).0, bad, "wrap is true or false");
    let (code, message) = refused(3, json!({"icon": "no-such-icon"}));
    assert_eq!(code, bad);
    assert!(message.contains("no-such-icon"), "{message}");
    assert_eq!(refused(3, json!({})).0, bad);
    // `name` is an icon node's icon; on anything else it isn't the inspector's.
    assert_eq!(refused(5, json!({"name": "play"})).0, bad);
    // Nodes that aren't there.
    assert_eq!(refused(99, json!({"label": "x"})).0, "not_found");
    // One refused prop refuses the lot.
    assert_eq!(refused(3, json!({"label": "Kept?", "secret": false})).0, bad);
    assert_eq!(d.prop(global(&d, w, 3), "label"), Some(&json!("Save")));
    assert!(d.scene.overridden(global(&d, w, 3)).is_none());
}

#[test]
fn an_icon_nodes_name_is_its_icon_and_can_change_to_another() {
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "icon", "props": {"name": "music", "size": 20}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    let set = |d: &mut Desktop, id: u64, name: &str| {
        d.call(tool(id, "inspect_set", json!({"window": w, "node": 2, "props": {"name": name}})))
    };
    answer(&set(&mut d, 1, "play"));
    assert_eq!(d.prop(global(&d, w, 2), "name"), Some(&json!("play")));
    let out = set(&mut d, 2, "no-such-icon");
    assert!(
        matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::BAD_REQUEST),
        "{out:?}"
    );
}

#[test]
fn a_node_the_app_makes_again_starts_without_the_inspectors_props() {
    let mut d = desk();
    let w = inspected(&mut d);
    let set = json!({"window": w, "node": 5, "props": {"text": "Edited", "hidden": true}});
    answer(&d.call(tool(1, "inspect_set", set)));
    let ops = json!([{"op": "create", "id": 5, "type": "label", "props": {"text": "Fresh"}},
                     {"op": "insert", "parent": 2, "child": 5, "index": 2}]);
    let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
    assert!(matches!(&out[..], [Out::Respond { result: Ok(_), .. }]), "{out:?}");
    let label = global(&d, w, 5);
    assert_eq!(d.prop(label, "text"), Some(&json!("Fresh")));
    assert_eq!(d.prop(label, "hidden"), None);
    assert!(d.scene.overridden(label).is_none());
    // The content area is the app's too, and can be changed.
    answer(&d.call(tool(3, "inspect_set", json!({"window": w, "node": 1, "props": {"padding": 4}}))));
    let r = answer(&d.call(tool(4, "inspect_reset", json!({"window": w}))));
    assert_eq!(r["reset"], 1);
}

#[test]
fn the_nodes_under_a_point_come_outermost_first() {
    let mut d = desk();
    let w = inspected(&mut d);
    let button = global(&d, w, 3);
    let (x, y) = center(&mut d, button);
    let at: protocol::scene::InspectAtResult =
        serde_json::from_value(answer(&d.call(tool(1, "inspect_at", json!({"x": x, "y": y}))))).unwrap();
    assert_eq!(at.window.map(|w| w.window), Some(w));
    let path: Vec<(NodeId, bool)> = at.path.iter().map(|n| (n.id, n.system)).collect();
    // The frame and content area the compositor made, then the app's own.
    let (apps_own, frames): (Vec<_>, Vec<_>) = path.iter().partition(|(_, system)| !system);
    assert_eq!(apps_own.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(!frames.is_empty());
    assert!(at.path.iter().all(|n| n.children.is_empty()));

    let windows: protocol::scene::InspectWindowsResult =
        serde_json::from_value(answer(&d.call(tool(2, "inspect_windows", Value::Null)))).unwrap();
    assert_eq!(windows.windows.len(), 1);
    assert_eq!(windows.windows[0].title, "Test");
}

fn overlay(list: &crate::scene::DrawList) -> Option<&crate::scene::Layer> {
    list.layers.iter().find(|l| l.key == (crate::inspect::OVERLAY, 0))
}

#[test]
fn ctrl_alt_i_boxes_the_node_under_the_pointer_and_labels_it() {
    let mut d = desk();
    let w = inspected(&mut d);
    assert!(overlay(&d.draw_list()).is_none());
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    d.input(Input::MotionTo { x: at.0, y: at.1 });

    let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
    let out = d.input(Input::Key { key: Key::Char('i'), mods: ctrl_alt }).1;
    assert!(out.is_empty(), "the key goes to no app: {out:?}");
    assert!(d.inspector.state.hover);
    assert_eq!(d.inspector.target, Some(global(&d, w, 3)));
    let list = d.draw_list();
    let layer = overlay(&list).expect("an overlay layer");
    // It's drawn last, over everything.
    assert_eq!(list.layers.last().map(|l| l.key), Some(layer.key));
    let (button, _) = d.scene.screen_rects()[&global(&d, w, 3)];
    assert!(layer.quads.iter().any(|q| q.rect == button && q.border_width == 1.0), "the button's edge");
    let texts: Vec<&str> = layer.texts.iter().map(|t| t.text.as_str()).collect();
    assert!(texts.iter().any(|t| t.starts_with("button #3 · ") && t.ends_with(".primary")), "{texts:?}");

    // Over the stack, its padding and the gaps between its children show.
    let stack = global(&d, w, 2);
    let (s, _) = d.scene.screen_rects()[&stack];
    d.input(Input::MotionTo { x: s.x + 3.0, y: s.y + 3.0 });
    assert_eq!(d.inspector.target, Some(stack));
    let list = d.draw_list();
    // Its label starts with the name of the app function that made it.
    let texts: Vec<&str> = overlay(&list).unwrap().texts.iter().map(|t| t.text.as_str()).collect();
    assert!(texts.iter().any(|t| t.starts_with("saveForm: vstack #2 · ")), "{texts:?}");
    let quads = &overlay(&list).unwrap().quads;
    let padding_top = Rect { h: 10.0, ..s };
    assert!(quads.iter().any(|q| q.rect == padding_top), "the top padding band");
    let gaps = quads.iter().filter(|q| q.rect.h == 6.0 && q.rect.w == s.w - 20.0).count();
    assert_eq!(gaps, 2, "between the three drawn children");

    // Over the bare desktop, nothing: boxing the backdrop would tint the screen.
    d.input(Input::MotionTo { x: 1200.0, y: 700.0 });
    assert_eq!(d.inspector.target, None);
    let list = d.draw_list();
    let quads = &overlay(&list).unwrap().quads;
    assert!(quads.iter().all(|q| q.color != crate::inspect::FLASH_FILL && q.rect.w < 1280.0), "{quads:?}");

    // Again turns it off.
    d.input(Input::Key { key: Key::Char('i'), mods: ctrl_alt });
    assert!(!d.inspector.active());
    assert!(overlay(&d.draw_list()).is_none());
}

#[test]
fn outlines_show_every_node_of_the_frontmost_window() {
    let mut d = desk();
    let w = inspected(&mut d);
    let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
    d.input(Input::Key { key: Key::Char('o'), mods: ctrl_alt });
    let list = d.draw_list();
    let layer = overlay(&list).unwrap();
    let rects = d.scene.screen_rects();
    for app_id in [2, 3, 4, 5] {
        let (r, _) = rects[&global(&d, w, app_id)];
        assert!(layer.quads.iter().any(|q| q.rect == r && q.border_width == 1.0), "node {app_id}");
    }
    let texts: Vec<&str> = layer.texts.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(texts, ["Inspector: outlines — Ctrl+Alt+I / O / P"]);
}

#[test]
fn flashing_tints_what_a_frame_redraws_for_a_moment() {
    let mut d = desk();
    let w = inspected(&mut d);
    let out = d.call(tool(1, "inspect_overlay", json!({"flash": true})));
    assert_eq!(answer(&out), json!({"hover": false, "outlines": false, "flash": true}));
    let flashes = |d: &mut Desktop| -> Vec<Rect> {
        let list = d.draw_list();
        let quads = &overlay(&list).expect("an overlay layer").quads;
        quads.iter().filter(|q| q.color == crate::inspect::FLASH_FILL).map(|q| q.rect).collect()
    };
    assert!(flashes(&mut d).is_empty(), "nothing redrawn yet");

    // The app changes its button's label: that's what flashes.
    let ops = json!([{"op": "set", "id": 3, "props": {"label": "Saved"}}]);
    d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
    let shown = flashes(&mut d);
    let (button, _) = d.scene.screen_rects()[&global(&d, w, 3)];
    assert!(!shown.is_empty());
    assert!(shown.iter().all(|r| r.intersect(&button.expand(4.0)).area() > 0.0), "{shown:?} {button:?}");
    // Drawing the flash itself flashes nothing more.
    assert_eq!(flashes(&mut d), shown);

    let now = Instant::now();
    assert!(d.next_wake(now) <= now + Duration::from_millis(300));
    d.tick(now + Duration::from_secs(1));
    assert!(d.scene.is_dirty());
    let left = flashes(&mut d);
    assert!(left.is_empty(), "the flash is over: {left:?}");
}
