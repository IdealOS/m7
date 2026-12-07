//! What redraws and fades as things move and change.

use super::*;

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
