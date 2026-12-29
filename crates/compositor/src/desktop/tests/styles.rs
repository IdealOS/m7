//! Styles, themes, transitions, the drawing settings and shadows.

use super::*;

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
    assert_eq!(d.scene.style(frame).var("accent"), hex("#ffa733"));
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
    let light = (hex("#dee2e6"), hex("#ced4da"));
    let dark = (hex("#343a40"), hex("#212529"));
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

#[test]
fn the_curve_text_size_setting_moves_the_threshold_from_the_next_frame() {
    let mut d = desk();
    assert_eq!(d.curve_threshold(), crate::curves::THRESHOLD, "the default unless set");
    d.scene.clear_dirty();
    d.call(Call::CurveTextFrom { px: Some(0.0) });
    assert!(d.curve_threshold() == 0.0 && d.scene.is_dirty(), "all text from curves, from the next frame");
    d.scene.clear_dirty();
    d.call(Call::CurveTextFrom { px: Some(0.0) });
    assert!(!d.scene.is_dirty(), "the same again draws nothing");
    d.call(Call::CurveTextFrom { px: None });
    assert_eq!(d.curve_threshold(), crate::curves::THRESHOLD, "back to the default");
}

/// What the system sheet casts under windows and menus, as drawn: the colour
/// light and dark, and each one's offset and quad blur (half its CSS blur).
mod shadow {
    use crate::scene::Rgba;
    pub const LIGHT: Rgba = Rgba([0, 0, 0, 56]);
    pub const DARK: Rgba = Rgba([0, 0, 0, 128]);
    pub const BLUR: f32 = 24.0;
    pub const OFFSET_Y: f32 = 8.0;
    pub const MENU_BLUR: f32 = 10.0;
    pub const MENU_OFFSET_Y: f32 = 3.0;
}

#[test]
fn a_window_casts_a_shadow_under_its_frame_but_not_maximized() {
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
    use crate::theme::radius;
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

#[test]
fn the_late_input_setting_is_off_until_turned_on_and_redraws_nothing() {
    let mut d = desk();
    assert!(!d.late_input(), "off unless turned on");
    d.relayout();
    d.scene.clear_dirty();
    d.call(Call::LateInput { on: true });
    assert!(d.late_input());
    assert!(!d.scene.is_dirty(), "the same picture, so no frame for it");
}

#[test]
fn the_gpu_overlap_setting_is_on_until_turned_off_and_redraws_nothing() {
    let mut d = desk();
    assert!(d.gpu_overlap(), "on unless turned off");
    d.relayout();
    d.scene.clear_dirty();
    d.call(Call::GpuOverlap { on: false });
    assert!(!d.gpu_overlap());
    assert!(!d.scene.is_dirty(), "the same picture, so no frame for it");
    d.call(Call::GpuOverlap { on: true });
    assert!(d.gpu_overlap());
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
                let colour = json!({"line": 2, "col": 3, "message": "no property \"colour\" (styles set colours, fonts, borders, outlines, shadows, padding, height, gap and transitions only)"});
                let red = json!({"line": 2, "col": 24, "message": "\"reddish\" isn't a colour: #rgb, #rrggbb (with alpha: #rgba, #rrggbbaa), rgb(), hsl(), hwb(), lab(), lch(), oklab(), oklch(), color(), a colour name, transparent, currentcolor or var(--name[, fallback])"});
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
    let fonts: Vec<&str> = v["fonts"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert!(fonts.contains(&"Inter Variable") && fonts.contains(&"Space Mono"), "{fonts:?}");
    assert!(!fonts.contains(&"lucide"), "the icons aren't for text");
    assert!(fonts.is_sorted());
    let icons: Vec<&str> = v["icons"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert!(icons.contains(&"chevron-right") && icons.is_sorted());
}

#[test]
fn set_style_restyles_a_window_with_a_new_sheet_at_once() {
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 2, "type": "button", "props": {"label": "Go"}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]),
    );
    let button = global(&d, w, 2);
    let height = |d: &mut Desktop| {
        d.relayout();
        d.scene.screen_rects()[&button].0.h
    };
    let normal = height(&mut d);
    assert_ne!(normal, 20.0);
    // A tight setting: the system's length variable, set by the app's new sheet.
    let set = |d: &mut Desktop, id: u64, css: Value| {
        d.call(request(id, "set_style", json!({"window": w, "style": css}), false))
    };
    let out = set(&mut d, 2, json!(":root { --control-pad-y: 1.5px } label { colour: red }"));
    let [Out::Respond { result: Ok(v), .. }] = &out[..] else { panic!("{out:?}") };
    assert_eq!(v["errors"].as_array().map(Vec::len), Some(1), "its mistakes come back");
    assert_eq!(height(&mut d), 20.0);
    // None: the system's sheet alone again.
    set(&mut d, 3, Value::Null);
    assert_eq!(height(&mut d), normal);
    // Only the window's own app may restyle it.
    let out = d.call(Call::Request {
        id: 4,
        from: Some(Sender::Conn(99)),
        method: "set_style".into(),
        params: json!({"window": w, "style": "button { height: 50px }"}),
        stream: false,
    });
    assert!(matches!(&out[..], [Out::Respond { result: Err(_), .. }]), "{out:?}");
    let missing = set(&mut d, 5, json!(""));
    assert!(matches!(&missing[..], [Out::Respond { result: Ok(_), .. }]));
    let out = d.call(request(6, "set_style", json!({"window": 12345}), false));
    assert!(matches!(&out[..], [Out::Respond { result: Err(_), .. }]), "no such window");
}

#[test]
fn a_forced_state_changes_a_nodes_style_and_nothing_else() {
    use crate::scene::Rgba;
    let hex = |h: &str| Some(Rgba::parse(h).unwrap());
    let mut d = desk();
    d.call(Call::ReduceMotion { on: true });
    let css = "button { background: #111111 } button:hover { background: #222222 } button:active { background: #333333 }
        button:focus { background: #444444 } button:disabled { background: #555555 }
        .slider-thumb:hover { background: #666666 } .row:selected { background: #777777 }";
    let out = d.call(request(7, "open_window", json!({"title": "Forced", "style": css}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    let ops = json!([
        {"op": "create", "id": 2, "type": "button", "props": {"label": "Hi"}},
        {"op": "listen", "id": 2, "events": ["click"]},
        {"op": "create", "id": 3, "type": "slider", "props": {"force_state": "hover"}},
        {"op": "create", "id": 4, "type": "hstack", "props": {"class": "row", "force_state": "selected"}},
        {"op": "create", "id": 5, "type": "vstack", "props": {}},
        {"op": "insert", "parent": 5, "child": 2, "index": 0},
        {"op": "insert", "parent": 5, "child": 3, "index": 1},
        {"op": "insert", "parent": 5, "child": 4, "index": 2},
        {"op": "insert", "parent": 1, "child": 5, "index": 0}
    ]);
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    d.relayout();
    let button = global(&d, window, 2);
    let rect = d.scene.screen_rects()[&button].0;
    let force = |d: &mut Desktop, state: Value| {
        let ops = json!([{"op": "set", "id": 2, "props": {"force_state": state}}]);
        let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
        assert!(matches!(&out[..], [Out::Respond { result: Ok(_), .. }]), "{out:?}");
        d.scene.style(button).background
    };
    let (focus, quads) = (d.focus, d.draw_list().layers.iter().map(|l| l.quads.len()).sum::<usize>());
    for (state, color) in [
        ("hover", "#222222"),
        ("active", "#333333"),
        ("pressed", "#333333"),
        ("focus", "#444444"),
        ("disabled", "#555555"),
        ("no such state", "#111111"),
    ] {
        assert_eq!(force(&mut d, json!(state)), hex(color), "{state}");
        // It isn't in the state: no focus or ring, the same place, and no prop of it.
        assert_eq!(d.focus, focus, "{state}");
        assert_eq!(d.draw_list().layers.iter().map(|l| l.quads.len()).sum::<usize>(), quads, "{state}");
        assert_eq!(d.scene.screen_rects()[&button].0, rect, "{state}");
        for p in ["_hover", "pressed", "_focus", "disabled"] {
            assert_eq!(prop(&d, button, p), Value::Null, "{state}: {p}");
        }
    }
    assert_eq!(force(&mut d, Value::Null), hex("#111111"), "and back");
    // Parts the compositor draws follow their widget's, and any state can be asked for.
    assert_eq!(d.scene.style(global(&d, window, 4)).background, hex("#777777"));
    let thumb = |d: &mut Desktop| {
        let list = d.draw_list();
        list.layers.iter().flat_map(|l| &l.quads).any(|q| Some(q.color) == hex("#666666"))
    };
    assert!(thumb(&mut d), "a slider's thumb");
    // It still works: hovered for real, pressed and clicked.
    force(&mut d, json!("focus"));
    let at = center(&mut d, button);
    assert_eq!(events(&click(&mut d, at)), [(2, "click".into(), Value::Null)]);
}

#[test]
fn the_background_plane_is_on_until_turned_off_and_redraws_nothing() {
    let mut d = desk();
    assert!(d.background_plane(), "on unless turned off");
    d.relayout();
    d.scene.clear_dirty();
    d.call(Call::BackgroundPlane { on: false });
    assert!(!d.background_plane());
    assert!(!d.scene.is_dirty(), "the same picture, so no frame for it");
    d.call(Call::BackgroundPlane { on: true });
    assert!(d.background_plane());
    assert!(
        crate::backend::Options::default().background_plane,
        "a device starts with it on, before the setting is read"
    );
}

#[test]
fn window_shadows_come_from_the_system_sheet_alone_and_fade_with_the_active_window() {
    use crate::scene::Rgba;
    let mut d = desk();
    d.call(Call::ReduceMotion { on: true });
    // An app's sheet styles only its content: its `.window` rules change nothing.
    let css = ".window { box-shadow: 0 0 2px #ff0000; border-radius: 0 } .menu-surface { box-shadow: none }";
    let out = d.call(request(
        7,
        "open_window",
        json!({"title": "A", "width": 300, "height": 200, "style": css}),
        true,
    ));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window: a, .. } = serde_json::from_value(data.clone()).unwrap() else {
        panic!()
    };
    d.call(request(8, "commit", json!({"window": a, "ops": []}), false));
    let frame = d.apps.frame_of(a).unwrap();
    let q = shadow_of(&mut d, frame).expect("the system's shadow");
    assert_eq!(
        (q.color, q.blur, q.radius),
        (shadow::LIGHT, shadow::BLUR, 3.0),
        "corners from .window's radius"
    );
    // Edits to the system sheet do: a list, the first on top, so drawn last,
    // with the window's corners grown by each spread. (The active window's is
    // `.window:focus`'s.)
    let sheets = |css: &str| Call::StyleSheets { sheets: vec![("system".into(), css.into())] };
    d.call(sheets(
        ".window { border-radius: 12px } .window, .window:focus { box-shadow: 0 1px 2px #ff000080, 0 20px 40px 4px #0000ff40 }",
    ));
    let at = d.scene.local_rect(frame).unwrap();
    let cast = shadows_of(&mut d, frame);
    let [low, top] = &cast[..] else { panic!("{cast:?}") };
    assert_eq!((low.color, low.blur, low.radius), (Rgba([0, 0, 255, 64]), 20.0, 16.0));
    assert_eq!(low.rect, Rect { y: at.y + 20.0, ..at }.expand(4.0 + 20.0));
    assert_eq!((top.color, top.blur, top.radius), (Rgba([255, 0, 0, 128]), 1.0, 12.0));
    // The surface itself, next, draws none of its own: the frame clips it.
    let list = d.draw_list();
    let layer = list.layers.iter().find(|l| l.key == (frame, 0)).unwrap();
    assert_eq!((layer.quads[2].rect, layer.quads[2].radius), (at, 12.0));
    // `none` casts none.
    d.call(sheets(".window, .window:focus { box-shadow: none }"));
    assert!(shadows_of(&mut d, frame).is_empty());
    // The active window's may differ (`.window:focus`), and fades as another
    // window becomes the active one.
    d.call(sheets(".window:focus { box-shadow: 0 8px 48px #ff000080 }"));
    assert_eq!(shadow_of(&mut d, frame).unwrap().color, Rgba([255, 0, 0, 128]), "A is active");
    d.call(Call::ReduceMotion { on: false });
    let b = open(&mut d, 20, json!([]));
    let other = d.apps.frame_of(b).unwrap();
    let t0 = Instant::now();
    d.tick(t0);
    assert_eq!(shadow_of(&mut d, other).unwrap().color.0[0], 255, "B is active now");
    let start = shadow_of(&mut d, frame).unwrap().color;
    d.tick(t0 + Duration::from_millis(60));
    let mid = shadow_of(&mut d, frame).unwrap().color;
    assert!(mid.0[0] < start.0[0] && mid.0[0] > 0, "part way from red: {start:?} {mid:?}");
    d.tick(t0 + Duration::from_millis(400));
    assert_eq!(shadow_of(&mut d, frame).unwrap().color, shadow::LIGHT);
}

#[test]
fn a_nodes_own_sheet_styles_only_whats_in_it() {
    use crate::scene::Rgba;
    let hex = |h: &str| Rgba::parse(h).unwrap();
    let mut d = desk();
    d.call(Call::ReduceMotion { on: true });
    // Window: two stacks, each with a label and a button; the first has a sheet,
    // and so does a stack in it.
    let css = ":root { --accent: #ff0000 } .tag { color: #111111 } button { background: #222222 }";
    let out = d.call(request(7, "open_window", json!({"title": "Scoped", "style": css}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    let scoped = ":root { --accent: #00ff00; color: #333333 } .tag { color: var(--accent) }";
    let inner = "label { font-size: 30px } .tag { background: var(--accent) }";
    let label =
        |id: u64| json!({"op": "create", "id": id, "type": "label", "props": {"text": "Hi", "class": "tag"}});
    let put = |parent: u64, child: u64, index: u64| json!({"op": "insert", "parent": parent, "child": child, "index": index});
    let ops = json!([
        {"op": "create", "id": 2, "type": "vstack", "props": {"style": scoped}},
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 4, "type": "vstack", "props": {"style": inner}},
        label(10), label(11), label(12),
        {"op": "create", "id": 13, "type": "button", "props": {"label": "Go"}},
        {"op": "create", "id": 14, "type": "label", "props": {"text": "Plain"}},
        put(4, 12, 0), put(2, 10, 0), put(2, 4, 1), put(2, 13, 2), put(2, 14, 3), put(3, 11, 0),
        put(1, 2, 0), put(1, 3, 1)
    ]);
    let mut n = 8;
    let mut commit = |d: &mut Desktop, ops: Value| {
        n += 1;
        let out = d.call(request(n, "commit", json!({"window": window, "ops": ops}), false));
        out.into_iter()
            .find_map(|o| match o {
                Out::Respond { id, result } if id == n => Some(result),
                _ => None,
            })
            .expect("an answer")
    };
    assert_eq!(commit(&mut d, ops).unwrap(), Value::Null, "no mistakes");
    let color = |d: &Desktop, id: u64| d.scene.style(global(d, window, id)).color;
    let size = |d: &Desktop, id: u64| d.scene.style(global(d, window, id)).font.size;
    let normal = size(&d, 11);
    // In it: its rules, its variables, and the window's rules where it has none.
    assert_eq!(color(&d, 10), hex("#00ff00"));
    assert_eq!(color(&d, 14), hex("#333333"), "its :root's colour");
    assert_eq!(d.scene.style(global(&d, window, 13)).background, Some(hex("#222222")), "the window's rule");
    // In the sheet inside it: both.
    assert_eq!((color(&d, 12), size(&d, 12)), (hex("#00ff00"), 30.0));
    assert_eq!(d.scene.style(global(&d, window, 12)).background, Some(hex("#00ff00")));
    // Beside it: neither.
    assert_eq!((color(&d, 11), size(&d, 11)), (hex("#111111"), normal));
    assert_eq!(d.scene.style(global(&d, window, 3)).var("accent"), hex("#ff0000"));

    // The sheet changes, and what's in it follows, the sheet inside included. A
    // mistake leaves out only what it's in, and comes back with its node.
    let changed = ".tag { color: var(--accent);\n colour: red }";
    let r = commit(&mut d, json!([{"op": "set", "id": 2, "props": {"style": changed}}])).unwrap();
    assert_eq!(
        (&r["style_errors"][0]["node"], &r["style_errors"][0]["errors"][0]["line"]),
        (&json!(2), &json!(2))
    );
    assert_eq!((color(&d, 10), color(&d, 12)), (hex("#ff0000"), hex("#ff0000")), "the window's accent");

    // The window's sheet changes under them.
    let css = ":root { --accent: #0000ff }";
    d.call(request(5, "set_style", json!({"window": window, "style": css}), false));
    assert_eq!((color(&d, 10), color(&d, 12), size(&d, 12)), (hex("#0000ff"), hex("#0000ff"), 30.0));

    // The inner one moves out to the plain stack, and keeps only its own.
    commit(&mut d, json!([put(3, 4, 1)])).unwrap();
    assert_eq!(size(&d, 12), 30.0);
    assert_eq!(color(&d, 12), color(&d, 11), "no longer in the first");
    d.call(Call::Theme { dark: true });
    assert_eq!(size(&d, 12), 30.0, "it's kept when the theme changes");
    assert_eq!(color(&d, 12), color(&d, 11));

    // Taken away.
    commit(&mut d, json!([{"op": "set", "id": 4, "props": {"style": null}}])).unwrap();
    assert_eq!(size(&d, 12), normal);
    // A sheet is text, and a window holds only so many.
    assert!(commit(&mut d, json!([{"op": "set", "id": 4, "props": {"style": 3}}])).is_err());
    let many: Vec<Value> = (0..=protocol::scene::MAX_NODE_STYLES as u64)
        .map(|i| json!({"op": "create", "id": 100 + i, "type": "label", "props": {"style": ""}}))
        .collect();
    assert!(commit(&mut d, json!(many)).is_err());
}
