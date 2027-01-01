//! Dialogs, split dividers, resizing, maximizing, workspaces, and windows opening and sliding in.

use super::*;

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
    assert!(matches!(&out[..], [Out::Part { data, .. }] if data["width"] == 1278));

    // Workspaces: moving the window to 2 hides it; switching shows it.
    let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
    d.input(Input::Key { key: Key::Char('@'), mods: Mods { shift: true, ..ctrl_alt } });
    assert_eq!(prop(&d, frame, "hidden"), true);
    d.input(Input::Key { key: Key::Right, mods: ctrl_alt });
    assert_eq!(d.workspace, 2);
    assert_eq!(prop(&d, frame, "hidden"), false);
    assert_eq!(d.apps.workspace, 2, "new windows open here");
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
fn maximizing_and_putting_back_zoom_crossfading_from_how_the_window_looked() {
    let mut d = desk();
    let a = open(&mut d, 7, json!([]));
    let fa = d.apps.frame_of(a).unwrap();
    let snap = crate::scene::snapshot_id(fa);
    let t0 = Instant::now();
    d.tick(t0);
    d.tick(t0 + Duration::from_millis(300)); // opened
    let small = layer_effect(&mut d, fa);
    assert_eq!(small, Some(None), "drawn as it is");

    // The title bar's maximize button.
    let max = d.apps.frame_buttons(a)[1];
    let at = center(&mut d, max);
    let out = click(&mut d, at);
    assert!(kinds(&out).contains(&"resized".to_owned()), "the app hears its new size: {out:?}");
    assert!(d.apps.is_maximized(a));
    d.tick(t0 + Duration::from_millis(316));
    d.tick(t0 + Duration::from_millis(416));
    let w = layer_effect(&mut d, fa).expect("drawn").expect("zooming");
    let s = layer_effect(&mut d, snap).expect("its snapshot").expect("fading");
    assert!(w.to.w > s.from.w && w.to.w < w.from.w, "growing from the old size to the new: {w:?}");
    assert_eq!(w.to, s.to, "both in one place");
    assert!(s.opacity > 0.0 && s.opacity < 1.0 && w.opacity == 1.0);
    d.tick(t0 + Duration::from_millis(600));
    assert_eq!(layer_effect(&mut d, snap), None, "gone");
    assert_eq!(layer_effect(&mut d, fa), Some(None));

    // Ctrl-Alt-Up puts it back, shrinking.
    d.input(Input::Key { key: Key::Up, mods: Mods { ctrl: true, alt: true, ..Mods::default() } });
    assert!(!d.apps.is_maximized(a));
    d.tick(t0 + Duration::from_millis(616));
    d.tick(t0 + Duration::from_millis(716));
    let w = layer_effect(&mut d, fa).unwrap().expect("zooming");
    assert!(w.to.w > w.from.w, "from the big size down: {w:?}");

    // With reduce motion the snapshot fades out in place over the window, which
    // doesn't move.
    d.tick(t0 + Duration::from_millis(1000));
    d.call(Call::ReduceMotion { on: true });
    d.maximize_top();
    d.tick(t0 + Duration::from_millis(1016));
    d.tick(t0 + Duration::from_millis(1080));
    assert_eq!(layer_effect(&mut d, fa), Some(None));
    let s = layer_effect(&mut d, snap).unwrap().expect("fading");
    assert!(s.to == s.from && s.opacity < 1.0, "{s:?}");
}

#[test]
fn with_the_genie_setting_a_window_pours_into_its_entry_and_back_out() {
    let mut d = desk();
    d.call(Call::MinimizeEffect { how: crate::winanim::MinimizeEffect::Genie });
    let a = open(&mut d, 7, json!([]));
    let fa = d.apps.frame_of(a).unwrap();
    let t0 = Instant::now();
    d.tick(t0);
    d.tick(t0 + Duration::from_millis(300)); // opened
    d.minimize(fa);
    let entry = shell::minimized_rect(&d.scene, fa).expect("its entry");
    d.tick(t0 + Duration::from_millis(316));
    d.tick(t0 + Duration::from_millis(516));
    let e = layer_effect(&mut d, fa).expect("its ghost").expect("pouring");
    let g = e.warp.expect("bent, not scaled");
    assert_eq!((e.to, g.into), (e.from, entry));
    assert!(g.t > 0.0 && g.t < 1.0 && e.opacity == 1.0, "halfway, still whole: {e:?}");
    d.tick(t0 + Duration::from_millis(760));
    assert_eq!(layer_effect(&mut d, fa), None, "in after 400 ms");
    // Restoring plays it backwards, from the entry.
    d.restore(fa);
    d.tick(t0 + Duration::from_millis(776));
    d.tick(t0 + Duration::from_millis(800));
    let early = layer_effect(&mut d, fa).unwrap().expect("pouring out").warp.expect("bent");
    d.tick(t0 + Duration::from_millis(1000));
    let later = layer_effect(&mut d, fa).unwrap().expect("pouring out").warp.expect("bent");
    assert!(later.t < early.t, "back toward the window: {early:?} then {later:?}");
    d.tick(t0 + Duration::from_millis(1200));
    assert_eq!(layer_effect(&mut d, fa), Some(None), "drawn as it is");
    // With reduce motion, still a fade in place.
    d.call(Call::ReduceMotion { on: true });
    d.minimize(fa);
    d.tick(t0 + Duration::from_millis(1216));
    d.tick(t0 + Duration::from_millis(1280));
    let e = layer_effect(&mut d, fa).expect("its ghost").expect("fading");
    assert!(e.warp.is_none() && e.to == e.from && e.opacity < 1.0, "{e:?}");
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
fn a_split_with_a_hidden_pane_has_no_divider() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.5}},
        {"op": "create", "id": 3, "type": "vstack", "props": {}},
        {"op": "create", "id": 4, "type": "vstack", "props": {}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1}
    ]);
    let w = open(&mut d, 7, ops);
    let (split, first, second) = (global(&d, w, 2), global(&d, w, 3), global(&d, w, 4));
    d.relayout();
    assert!(prop(&d, split, "_divider").is_number());
    d.scene.apply(SceneOp::Set { id: first, props: json!({"hidden": true}).as_object().unwrap().clone() });
    d.relayout();
    assert_eq!(prop(&d, split, "_divider"), Value::Null);
    let (all, pane) = (d.scene.screen_rects()[&split].0, d.scene.screen_rects()[&second].0);
    assert_eq!((pane.x, pane.w), (all.x, all.w), "the other pane takes it all");
    d.scene.apply(SceneOp::Set { id: first, props: json!({"hidden": false}).as_object().unwrap().clone() });
    d.relayout();
    assert!(prop(&d, split, "_divider").is_number());
}

fn press(d: &mut Desktop, key: Key, mods: Mods) -> Vec<Out> {
    d.input(Input::Key { key, mods }).1
}

/// Alt-Tab goes to the next window and Alt-Shift-Tab back, whichever keys Mod
/// and Sys are, and the shown one after a minimized window comes back.
#[test]
fn alt_shift_tab_goes_back_a_window() {
    let mut d = desk();
    let frames: Vec<NodeId> = [7, 20, 30]
        .into_iter()
        .map(|id| {
            let w = open(&mut d, id, json!([]));
            d.apps.frame_of(w).unwrap()
        })
        .collect();
    let alt = Mods { alt: true, ..Mods::default() };
    let back = Mods { shift: true, ..alt };
    press(&mut d, Key::Tab, alt);
    assert_eq!(d.top_window(), Some(frames[0]));
    press(&mut d, Key::Tab, back);
    assert_eq!(d.top_window(), Some(frames[2]), "as it was");
    press(&mut d, Key::Tab, back);
    assert_eq!(d.top_window(), Some(frames[1]));
    d.minimize(frames[2]);
    press(&mut d, Key::Tab, Mods { logo: true, shift: true, ..Mods::default() });
    assert_eq!(d.top_window(), Some(frames[0]));
    press(&mut d, Key::Tab, back);
    assert_eq!(d.top_window(), Some(frames[2]), "back from the top bar");
}

#[test]
fn windows_tile_to_halves_and_center_at_their_own_size() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let frame = d.apps.frame_of(w).unwrap();
    let rect = |d: &Desktop| d.scene.local_rect(frame).unwrap();
    let before = rect(&d);
    let mod_sys = Mods { ctrl: true, logo: true, ..Mods::default() };
    let out = press(&mut d, Key::Left, mod_sys);
    assert!(matches!(&out[..], [Out::Part { data, .. }] if data["width"] == 638), "{out:?}");
    let left = rect(&d);
    assert_eq!((left.x, left.w), (0.0, 640.0));
    // The other half, by the chord macOS leaves alone.
    press(&mut d, Key::Right, Mods { ctrl: true, alt: true, shift: true, ..Mods::default() });
    let right = rect(&d);
    assert_eq!((right.x, right.y, right.w, right.h), (640.0, left.y, 640.0, left.h));
    assert!(!d.apps.is_maximized(w));
    press(&mut d, Key::Char('c'), mod_sys);
    let center = rect(&d);
    assert_eq!((center.w, center.h), (before.w, before.h));
    assert_eq!(center.x, (1280.0 - before.w) / 2.0);
    // From maximized too.
    press(&mut d, Key::Char('f'), mod_sys);
    assert!(d.apps.is_maximized(w));
    press(&mut d, Key::Char('c'), mod_sys);
    assert!(!d.apps.is_maximized(w));
    assert_eq!(rect(&d).w, before.w);
}

/// Which window would go on a display plane now, as the KMS backend asks (#380).
fn on_plane(d: &mut Desktop) -> Option<NodeId> {
    let mut list = d.draw_list();
    let may = |id| d.scene.animates_on_plane(id);
    crate::overlay::take_window(&mut list, d.wm.dragged(), may, 1.0).map(|l| l.window)
}

#[test]
fn windows_open_and_close_on_a_display_plane_and_minimize_restore_and_zoom_off_it() {
    use crate::winanim::MinimizeEffect;
    for (how, reduce) in
        [(MinimizeEffect::Scale, false), (MinimizeEffect::Genie, false), (MinimizeEffect::Scale, true)]
    {
        let mut d = desk();
        d.call(Call::MinimizeEffect { how });
        d.call(Call::ReduceMotion { on: reduce });
        let a = open(&mut d, 7, json!([]));
        let fa = d.apps.frame_of(a).unwrap();
        let t0 = Instant::now();
        // The helper ends the animation: open it again.
        d.scene.animate_window(fa, crate::winanim::open(reduce));
        // Ticks the start, then the middle of the animation just begun.
        let mut at = t0;
        let mut midway = |d: &mut Desktop| {
            at += Duration::from_secs(2);
            d.tick(at);
            at += Duration::from_millis(40);
            d.tick(at);
            assert!(d.scene.windows_animating());
        };
        midway(&mut d);
        assert_eq!(on_plane(&mut d), Some(fa), "opening, {how:?} {reduce}");
        d.scene.end_window_animation(fa);
        assert_eq!(on_plane(&mut d), None, "open");

        d.minimize(fa);
        midway(&mut d);
        assert_eq!(on_plane(&mut d), None, "minimizing, {how:?} {reduce}");
        d.restore(fa);
        midway(&mut d);
        assert_eq!(on_plane(&mut d), None, "restoring, {how:?} {reduce}");
        d.scene.end_window_animation(fa);
        d.maximize_top();
        midway(&mut d);
        assert_eq!(on_plane(&mut d), None, "zooming, {how:?} {reduce}");
        d.maximize_top();
        d.scene.end_window_animation(fa);
        d.scene.end_window_animation(crate::scene::snapshot_id(fa));

        d.call(Call::Cancel { id: 7 });
        midway(&mut d);
        assert_eq!(on_plane(&mut d), Some(fa), "closing, {how:?} {reduce}");
    }
}

/// One 60 Hz refresh.
const FRAME: Duration = Duration::from_micros(16_667);

/// Which window the KMS backend would draw ahead now, with nothing on the plane (#380).
fn ahead(d: &mut Desktop) -> Option<NodeId> {
    let mut list = d.draw_list();
    crate::overlay::take_ahead(&mut list, |id| d.scene.about_to_open(id), 1.0).map(|l| l.window)
}

/// How opaque a window is `t` into opening, if that started `late`.
fn opening(t: Duration, late: Duration) -> f32 {
    let d = crate::anim::WINDOW_OPEN - late;
    crate::anim::Ease::Out.at((t - late).as_secs_f32() / d.as_secs_f32())
}

#[test]
fn a_window_drawn_ahead_opens_from_there_and_one_that_isnt_opens_as_ever() {
    // (Whether the plane took it, how long that frame took, how late it starts.)
    let none = Duration::ZERO;
    let cases = [
        (true, FRAME, none),
        (true, FRAME + FRAME / 2, FRAME / 2),
        (true, FRAME * 4, FRAME), // a frame at most
        (false, FRAME, none),     // refused, or no plane
        (false, FRAME * 4, none),
    ];
    for (taken, took, late) in cases {
        let mut d = desk();
        let a = open(&mut d, 7, json!([]));
        let fa = d.apps.frame_of(a).unwrap();
        d.scene.animate_window(fa, crate::winanim::open(false));
        assert_eq!(ahead(&mut d), None, "its first frame isn't yet");
        let t0 = Instant::now() + Duration::from_secs(5);
        d.tick(t0);
        assert_eq!(ahead(&mut d), Some(fa));
        assert_eq!(on_plane(&mut d), None, "nothing to show yet");
        if taken {
            d.scene.drawn_ahead(fa, FRAME, FRAME);
        }
        d.tick(t0 + took);
        let e = layer_effect(&mut d, fa).expect("drawn").expect("opening");
        assert!((e.opacity - opening(took, late)).abs() < 1e-3, "{taken} {took:?}: {e:?}");
        assert_eq!((ahead(&mut d), on_plane(&mut d)), (None, Some(fa)));
        // Only the first frame can be put off, and it ends when it would have.
        d.scene.drawn_ahead(fa, FRAME, FRAME);
        d.tick(t0 + took + FRAME);
        let e = layer_effect(&mut d, fa).expect("drawn").expect("opening");
        assert!((e.opacity - opening(took + FRAME, late)).abs() < 1e-3, "{taken} {took:?}: {e:?}");
        d.tick(t0 + crate::anim::WINDOW_OPEN - FRAME / 4);
        assert!(layer_effect(&mut d, fa).expect("drawn").is_some(), "still opening");
        d.tick(t0 + crate::anim::WINDOW_OPEN);
        assert_eq!(layer_effect(&mut d, fa), Some(None), "open, and shown");
    }
}

#[test]
fn of_several_windows_opening_at_once_the_top_one_is_drawn_ahead() {
    let mut d = desk();
    let apps = [open(&mut d, 7, json!([])), open(&mut d, 20, json!([]))];
    let [fa, fb] = apps.map(|a| d.apps.frame_of(a).unwrap());
    for f in [fa, fb] {
        d.scene.animate_window(f, crate::winanim::open(false));
    }
    let t0 = Instant::now() + Duration::from_secs(5);
    d.tick(t0);
    assert_eq!(ahead(&mut d), Some(fb), "the top one");
    d.scene.drawn_ahead(fb, FRAME, FRAME);
    d.tick(t0 + FRAME * 3);
    let e = |d: &mut Desktop, f| layer_effect(d, f).expect("drawn").expect("opening").opacity;
    assert!((e(&mut d, fb) - opening(FRAME * 3, FRAME)).abs() < 1e-3);
    assert!((e(&mut d, fa) - opening(FRAME * 3, Duration::ZERO)).abs() < 1e-3, "the other as ever");
    assert_eq!((on_plane(&mut d), ahead(&mut d)), (Some(fb), None));
}

#[test]
fn only_a_window_growing_in_is_drawn_ahead() {
    for reduce in [false, true] {
        let mut d = desk();
        d.call(Call::ReduceMotion { on: reduce });
        let a = open(&mut d, 7, json!([]));
        let fa = d.apps.frame_of(a).unwrap();
        d.scene.end_window_animation(fa);
        let mut at = Instant::now() + Duration::from_secs(5);
        let mut first = |d: &mut Desktop| {
            at += Duration::from_secs(2);
            d.tick(at);
            ahead(d)
        };
        d.scene.animate_window(fa, crate::winanim::open(reduce));
        assert_eq!(first(&mut d), (!reduce).then_some(fa), "opening, reduce motion {reduce}");
        d.scene.end_window_animation(fa);
        d.minimize(fa);
        assert_eq!(first(&mut d), None, "minimizing");
        d.restore(fa);
        assert_eq!(first(&mut d), None, "restoring");
        d.scene.end_window_animation(fa);
        d.call(Call::Cancel { id: 7 });
        assert_eq!(first(&mut d), None, "closing");
    }
}

/// Window `w`'s frame on screen.
fn frame_rect(d: &Desktop, w: u64) -> Rect {
    d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap()
}

#[test]
fn a_window_stops_at_the_top_menu_when_dragged_or_resized_up() {
    let mut d = desk();
    let w = open(&mut d, 1, widgets());
    let r = frame_rect(&d, w);
    let title = (r.x + r.w / 2.0, r.y + 10.0);
    drag(&mut d, title, (title.0 + 50.0, 0.0));
    let up = frame_rect(&d, w);
    assert_eq!((up.x, up.y), (r.x + 50.0, BAR_HEIGHT), "it still moves sideways");
    // Down again, then its top edge pulled up past the menu: its bottom stays.
    let title = (up.x + up.w / 2.0, up.y + 10.0);
    drag(&mut d, title, (title.0, title.1 + 100.0));
    let before = frame_rect(&d, w);
    assert_eq!(before.y, BAR_HEIGHT + 100.0);
    drag(&mut d, (before.x + before.w / 2.0, before.y), (before.x + before.w / 2.0, 0.0));
    let after = frame_rect(&d, w);
    assert_eq!((after.y, after.y + after.h), (BAR_HEIGHT, before.y + before.h));
}

#[test]
fn a_window_is_no_taller_than_the_screen_under_the_top_menu() {
    let mut d = desk();
    let w = open(&mut d, 1, widgets());
    let room = 800.0 - BAR_HEIGHT;
    let (width, _) = d.apps.size_of(w).unwrap();
    d.place_window(w, 100.0, BAR_HEIGHT, width, 3000);
    assert_eq!(frame_rect(&d, w).h, room);
    // The screen gets smaller, and its app hears the new size.
    d.set_screen(1280.0, 600.0);
    assert_eq!(frame_rect(&d, w).h, 600.0 - BAR_HEIGHT);
    let told = d.take_outs();
    let (_, h) = d.apps.size_of(w).unwrap();
    assert!(format!("{told:?}").contains(&format!("\"height\": Number({h})")), "{told:?}");
    // Full screen, its content still covers all of it.
    d.apps.fill_screen(&mut d.scene, w, (1280.0, 600.0));
    assert_eq!(d.apps.size_of(w), Some((1280, 600)));
    d.apps.unfill_screen(&mut d.scene, w);
    assert_eq!(frame_rect(&d, w).h, 600.0 - BAR_HEIGHT);
}
