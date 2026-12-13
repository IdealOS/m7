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
fn a_sheets_transition_times_a_state_change_by_the_style_it_changes_to() {
    use crate::scene::Rgba;
    let hex = |h: &str| Rgba::parse(h).unwrap();
    let ms = std::time::Duration::from_millis;
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "button", "props": {"label": "Go", "x": 20, "y": 20, "w": 80, "h": 32}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "listen", "id": 2, "events": ["click"]}
    ]);
    let window = open(&mut d, 7, ops);
    let css = "button { background: #000000; transition: background-color 400ms linear } \
               button:hover { background: #ffffff; transition: background 200ms ease-in-out } \
               button:pressed { background: #ff0000 }";
    d.call(request(8, "set_style", json!({"window": window, "style": css}), false));
    let button = global(&d, window, 2);
    let at = center(&mut d, button);
    let t0 = Instant::now();
    d.tick(t0);
    assert_eq!(quad_of(&mut d, button).color, hex("#000000"));
    // Hovering in takes the :hover rule's 200 ms, from when it's drawn.
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    assert_eq!(quad_of(&mut d, button).color, hex("#000000"), "the fade starts from the old colour");
    d.tick(t0 + ms(100));
    let mid = quad_of(&mut d, button).color;
    assert!(mid != hex("#000000") && mid != hex("#ffffff"), "halfway in: {mid:?}");
    d.tick(t0 + ms(200));
    assert_eq!(quad_of(&mut d, button).color, hex("#ffffff"));
    // A press shows at once: no :pressed rule asks for a transition.
    d.input(Input::Button { pressed: true });
    assert_eq!(quad_of(&mut d, button).color, hex("#ff0000"));
    d.input(Input::Button { pressed: false });
    assert_eq!(quad_of(&mut d, button).color, hex("#ff0000"), "letting go starts from the press");
    d.tick(t0 + ms(400));
    assert_eq!(quad_of(&mut d, button).color, hex("#ffffff"));
    // Hovering out takes the plain rule's 400 ms.
    let t1 = t0 + ms(1000);
    d.tick(t1);
    d.input(Input::MotionTo { x: 5.0, y: 790.0 });
    quad_of(&mut d, button);
    d.tick(t1 + ms(300));
    let out = quad_of(&mut d, button).color;
    assert!(out != hex("#000000") && out != hex("#ffffff"), "still fading out at 300 ms: {out:?}");
    d.tick(t1 + ms(400));
    assert_eq!(quad_of(&mut d, button).color, hex("#000000"));

    // A :pressed rule's transition makes the press fade; `none` snaps.
    let css = "button { background: #000000; transition: none } \
               button:hover { background: #ffffff } \
               button:pressed { background: #ff0000; transition: background-color 300ms }";
    d.call(request(9, "set_style", json!({"window": window, "style": css}), false));
    let t2 = t1 + ms(1000);
    d.tick(t2);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    assert_eq!(quad_of(&mut d, button).color, hex("#ffffff"), "`transition: none` snaps");
    d.input(Input::Button { pressed: true });
    assert_eq!(quad_of(&mut d, button).color, hex("#ffffff"), "the press starts from the hover");
    d.tick(t2 + ms(150));
    let pressing = quad_of(&mut d, button).color;
    assert!(pressing != hex("#ffffff") && pressing != hex("#ff0000"), "the press fades: {pressing:?}");
    d.tick(t2 + ms(300));
    assert_eq!(quad_of(&mut d, button).color, hex("#ff0000"));
    // With reduce motion nothing fades, whatever the sheet says.
    d.input(Input::Button { pressed: false });
    d.call(Call::ReduceMotion { on: true });
    d.input(Input::Button { pressed: true });
    assert_eq!(quad_of(&mut d, button).color, hex("#ff0000"));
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
    assert_eq!(d.scene.style(crate::prompt::PROMPT).var("text"), hex("#1a1a1a"));
    assert_eq!(d.scene.style(button).var("text"), hex("#ff00ff"));
}

/// Three stand-in scanout buffers drawn in turn as the KMS backend does (partial
/// frames by [`crate::damage::DamageTracker::region_for`]), through a window
/// closing: each frame drawn must be what a whole frame would draw.
fn three_buffers_through_a_close(buffered: bool) -> Vec<String> {
    use crate::damage::DamageTracker;
    use crate::headless::Offscreen;
    let (w, h) = (1280u32, 800u32);
    let screen = (w as f32, h as f32);
    let mut target = match Offscreen::new(w, h, wgpu::TextureFormat::Bgra8UnormSrgb) {
        Ok(t) => t,
        Err(e) if e.starts_with("no GPU adapter") => {
            eprintln!("skipping: {e}");
            return vec![];
        }
        Err(e) => panic!("{e}"),
    };
    let bg = crate::scene::Rgba::parse(demo::BACKGROUND).unwrap();
    let mut d = desk();
    d.set_buffered_windows(buffered);
    // A still radial gradient, like the Pi's desktop.
    background(
        &mut d,
        json!({"kind": "gradient", "colors": ["#e0601a", "#c0186a", "#300818"], "shape": "circle"}),
    );
    let buffers: Vec<_> = (0..3).map(|_| target.stand_in()).collect();
    let whole = target.stand_in();
    let mut damage = DamageTracker::new(3);
    let mut back = 0usize;
    let mut n = 0usize;
    let mut bad = vec![];
    let mut frame = |d: &mut Desktop, target: &mut Offscreen, at: Instant, bad: &mut Vec<String>| {
        d.tick(at);
        d.relayout();
        if target.buffered() != d.buffered_windows() {
            target.set_buffered(d.buffered_windows());
            damage.invalidate();
        }
        target.set_buffering(d.buffering());
        let list = d.draw_list();
        let changed = damage.next_frame(&list, screen);
        if changed.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        let region = damage.region_for(back, screen);
        target.render_to(&buffers[back].1, (w, h), &list, 1.0, bg, region.as_deref()).unwrap();
        damage.drew(back);
        // What a whole frame draws, in the buffer beside them.
        target.render_to(&whole.1, (w, h), &list, 1.0, bg, None).unwrap();
        let got = target.read_stand_in(&buffers[back].0, &buffers[back].2, buffers[back].3);
        let want = target.read_stand_in(&whole.0, &whole.2, whole.3);
        let (mut count, mut bx) = (0, (u32::MAX, u32::MAX, 0, 0));
        for p in 0..(w * h) as usize {
            let (x, y) = ((p as u32) % w, (p as u32) / w);
            if got[p * 4..p * 4 + 3].iter().zip(&want[p * 4..p * 4 + 3]).any(|(a, b)| a.abs_diff(*b) > 2) {
                count += 1;
                bx = (bx.0.min(x), bx.1.min(y), bx.2.max(x), bx.3.max(y));
            }
        }
        if count > 0 {
            bad.push(format!("frame {n} in buffer {back} (region {region:?}): {count} px differ in {bx:?}"));
        }
        n += 1;
        back = (back + 1) % 3;
    };
    let t0 = Instant::now();
    let a = open(&mut d, 7, json!([]));
    let _b = open(&mut d, 20, json!([]));
    let fa = d.apps.frame_of(a).unwrap();
    // Apart, as Cards and Music were.
    d.scene.apply(SceneOp::Set { id: fa, props: props(json!({"x": 700.0, "y": 300.0})) });
    let mut t = t0;
    for _ in 0..6 {
        t += Duration::from_millis(16);
        frame(&mut d, &mut target, t, &mut bad);
    }
    d.call(Call::Cancel { id: 20 });
    for _ in 0..30 {
        t += Duration::from_millis(16);
        frame(&mut d, &mut target, t, &mut bad);
    }
    // Small changes after: every buffer drawn in turn again.
    for i in 0..6 {
        d.scene.apply(demo::hud(&format!("frame {i}")));
        t += Duration::from_millis(16);
        frame(&mut d, &mut target, t, &mut bad);
    }
    bad
}

#[test]
fn every_scanout_buffer_matches_a_whole_frame_after_a_close() {
    for buffered in [false, true] {
        let bad = three_buffers_through_a_close(buffered);
        assert!(bad.is_empty(), "buffered {buffered}: {bad:#?}");
    }
}
