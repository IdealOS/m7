//! Laying out, styling and drawing incrementally match doing it from scratch; phases.

use super::*;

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
fn a_labels_runs_draw_as_one_text_with_their_colours_resolved() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "label", "props": {"runs": [
            {"text": "Plain, "},
            {"text": "accented", "color": "$accent", "weight": "bold"}
        ]}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let w = open(&mut d, 7, ops);
    let label = global(&d, w, 2);
    d.relayout();
    let list = d.draw_list();
    let t = list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node == label).expect("drawn");
    assert_eq!(t.text, "Plain, accented");
    let runs = t.runs.as_ref().expect("styled in runs");
    assert_eq!((runs[1].len, runs[1].weight), (8, Some(700)));
    let accent = d.scene.style(label).resolve("$accent").unwrap();
    assert_eq!(runs[1].color, Some(accent));
    assert_eq!(runs[0].color, None, "the label's own colour");
}

#[test]
fn a_progress_bar_is_as_thick_as_its_sheet_says_and_fills_its_value() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10}},
        {"op": "create", "id": 2, "type": "progress", "props": {"value": 0.5}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0},
    ]);
    let w = open(&mut d, 7, ops);
    let bar = global(&d, w, 2);
    let r = list_rect(&mut d, bar);
    assert_eq!(r.h, crate::layout::PROGRESS_HEIGHT, "the built-in sheet's height");
    let accent = d.scene.style(bar).var("accent");
    let filled = |d: &mut Desktop, ink: crate::scene::Rgba, r: Rect| {
        d.draw_list()
            .layers
            .iter()
            .flat_map(|l| l.quads.clone())
            .any(|q| q.color == ink && q.rect.w == r.w / 2.0)
    };
    assert!(filled(&mut d, accent, r), "half of it in the accent");
    let edits =
        crate::style::Sheet::parse("progress { height: 12px } .progress-fill { background: #ff0000 }")
            .strict()
            .unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    let r = list_rect(&mut d, bar);
    assert_eq!(r.h, 12.0);
    assert!(filled(&mut d, crate::css_color::parse("#ff0000").unwrap(), r), "the sheet's fill");
}

#[test]
fn a_toggle_and_a_slider_are_laid_out_as_big_as_their_thumbs() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"align": "start"}},
        {"op": "create", "id": 2, "type": "toggle", "props": {"label": "Wi-Fi"}},
        {"op": "create", "id": 4, "type": "slider", "props": {"value": 50}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0},
        {"op": "insert", "parent": 3, "child": 4, "index": 1},
    ]);
    let w = open(&mut d, 7, ops);
    let (toggle, slider) = (global(&d, w, 2), global(&d, w, 4));
    let before = list_rect(&mut d, toggle);
    let edits = crate::style::Sheet::parse(".toggle-thumb { height: 30px } .slider-thumb { height: 40px }")
        .strict()
        .unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    let after = list_rect(&mut d, toggle);
    // The track: 30px and 2px round it, and twice as wide, before the label.
    assert_eq!(after.h, 34.0);
    assert_eq!(after.w - before.w, 2.0 * (30.0 - 16.0), "{before:?} → {after:?}");
    assert_eq!(list_rect(&mut d, slider).h, 40.0);
}

#[test]
fn a_length_set_in_dark_resizes_controls_as_the_theme_switches() {
    let mut d = desk();
    let a = open(&mut d, 7, json!([]));
    commit(
        &mut d,
        7,
        a,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"align": "start"}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "Go"}},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    let css = "@media (prefers-color-scheme: dark) { :root { --control-pad-y: 11.5px } }";
    let edits = crate::style::Sheet::parse(css).strict().unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    let button = global(&d, a, 3);
    for (dark, h) in [(false, 26.0), (true, 40.0), (false, 26.0)] {
        d.scene.set_dark(dark);
        d.relayout();
        assert_eq!(d.scene.screen_rects()[&button].0.h, h, "dark: {dark}");
    }
}
