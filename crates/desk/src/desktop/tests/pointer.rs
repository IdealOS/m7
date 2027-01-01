//! Pressing, holding and hovering: what shows, and what the pointer drags.

use super::*;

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
    let mac = open_as(&mut d, 1, Some(Sender::Conn(9)), "org.moxon-os.gallery");
    // An app the broker knows can't claim to be another.
    let liar = open_as(&mut d, 2, app(), "org.moxon-os.gallery");
    d.call(Call::StyleSheets {
        sheets: vec![("app:org.moxon-os.gallery".into(), ":root { --accent: #ff0000 }".into())],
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
    d.input(Input::MotionTo { x: f.x + 150.0, y: f.y + 18.0 });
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
    d.input(Input::MotionTo { x: f.x + 150.0, y: f.y + 18.0 });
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
    let title = d.apps.title_parts(a).unwrap()[1];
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
    // The state's stripe colour (two stops), then its base, repeating.
    let stripes = |d: &Desktop, n: NodeId| {
        d.scene.style(n).background_image.as_deref().map(|g| {
            let colors: Vec<_> = g.colors().collect();
            (g.repeating, colors[0], colors[2])
        })
    };
    let want =
        |state: &str| Some((true, s.var(&format!("candy-stripe{state}")), s.var(&format!("candy{state}"))));
    d.call(Call::CandyCaneTitleBars { on: true });
    assert_eq!(stripes(&d, parts(&d, b)[0]), want("-active"));
    assert_eq!(stripes(&d, parts(&d, a)[0]), want(""));
    // A window opened now has them too.
    let c = open(&mut d, 9, json!([]));
    d.draw_list();
    assert_eq!(stripes(&d, parts(&d, c)[0]), want("-active"));
    assert_eq!(stripes(&d, parts(&d, b)[0]), want(""), "no longer the active one");
    // Hovered and pressed.
    let f = d.scene.local_rect(d.apps.frame_of(c).unwrap()).unwrap();
    d.input(Input::MotionTo { x: f.x + 150.0, y: f.y + 18.0 });
    assert_eq!(stripes(&d, parts(&d, c)[0]), want("-hover"));
    d.input(Input::Button { pressed: true });
    assert_eq!(stripes(&d, parts(&d, c)[0]), want("-pressed"));
    d.input(Input::Button { pressed: false });
    // Shaded over the stripes in every state: dark along the bottom, a shine
    // along the top.
    let shade = |d: &Desktop, n: NodeId| {
        d.scene.style(n).background_top.as_deref().map(|g| {
            let colors: Vec<_> = g.colors().collect();
            (colors[0], colors[colors.len() - 1])
        })
    };
    let shaded = Some((s.var("candy-shade"), s.var("candy-shine")));
    for n in [a, b, c].map(|w| parts(&d, w)[0]) {
        assert_eq!(shade(&d, n), shaded);
    }
    // Off again: plain.
    d.call(Call::CandyCaneTitleBars { on: false });
    for w in [a, b, c] {
        assert_eq!(stripes(&d, parts(&d, w)[0]), None);
        assert_eq!(shade(&d, parts(&d, w)[0]), None);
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
    let t = crate::draw::scroll_thumb(r, &d.scene.node(scroll).unwrap().props, Default::default()).unwrap();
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

#[test]
fn an_app_hears_the_pointer_come_onto_a_node_and_leave_it() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "group", "props": {"w": 200, "h": 100}},
        {"op": "create", "id": 3, "type": "rect", "props": {"x": 0, "y": 0, "w": 60, "h": 60}},
        {"op": "create", "id": 4, "type": "rect", "props": {"x": 30, "y": 0, "w": 60, "h": 60}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1},
        {"op": "listen", "id": 3, "events": ["hover"]},
        {"op": "listen", "id": 4, "events": ["hover"]}
    ]);
    let window = open(&mut d, 7, ops);
    let group = global(&d, window, 2);
    d.relayout();
    let at = d.scene.screen_rects()[&group].0;
    let mut to = |x: f32| events(&d.input(Input::MotionTo { x: at.x + x, y: at.y + 10.0 }).1);
    let over = |id: u64, on: bool| (id, "hover".to_owned(), json!(on));
    assert_eq!(to(10.0), vec![over(3, true)]);
    assert_eq!(to(12.0), vec![], "said once");
    assert_eq!(to(40.0), vec![over(3, false), over(4, true)], "the one on top");
    assert_eq!(to(150.0), vec![over(4, false)]);
}

#[test]
fn a_field_over_a_node_that_is_dragged_keeps_its_presses() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "group", "props": {"w": 300, "h": 200}},
            {"op": "create", "id": 3, "type": "rect", "props": {"w": 300, "h": 200}},
            {"op": "create", "id": 4, "type": "text_field", "props": {"x": 50, "y": 50, "w": 100, "h": 30}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "listen", "id": 3, "events": ["track"]}
        ]),
    );
    d.relayout();
    let (area, field) = (global(&d, w, 3), global(&d, w, 4));
    let r = d.scene.screen_rects()[&area].0;
    let mut press = |x, y| {
        d.input(Input::MotionTo { x: r.x + x, y: r.y + y });
        let out = d.input(Input::Button { pressed: true }).1;
        d.input(Input::Button { pressed: false });
        (events(&out).iter().any(|(_, e, _)| e == "track"), d.focus)
    };
    assert_eq!(press(10.0, 10.0), (true, Some(area)));
    assert_eq!(press(70.0, 65.0), (false, Some(field)));
}
