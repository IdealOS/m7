//! Title bars: the frame's buttons at the left, the app menu at the right, and a
//! height the style sheet sets. And the frame's border, which an app can't cover,
//! and its title, which an app can change.

use super::*;

fn rect(d: &mut Desktop, node: NodeId) -> Rect {
    d.relayout();
    d.scene.screen_rects()[&node].0
}

#[test]
fn the_frame_buttons_are_at_the_left_and_the_app_menu_at_the_right() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let frame = d.apps.frame_of(w).unwrap();
    let frame = rect(&mut d, frame);
    let [close, max, min, menu] = d.apps.frame_buttons(w)[..] else { panic!() };
    let title = d.apps.title_parts(w).unwrap()[1];
    let [close, max, min, menu, title] = [close, max, min, menu, title].map(|n| rect(&mut d, n));
    assert_eq!(close.x, frame.x + 10.0, "close first, at the left edge");
    assert!(
        close.x < max.x && max.x < min.x && min.x + min.w < title.x,
        "then maximize, minimize, the title"
    );
    assert_eq!(menu.x + menu.w, frame.x + frame.w - 10.0, "the app menu at the right edge");
    assert!(title.x + title.w < menu.x);
}

#[test]
fn the_app_menu_has_about_and_the_apps_own_items() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    commit(&mut d, 7, w, json!([{"op": "set", "id": 1, "props": {"app_menu": ["New Note", "Export"]}}]));
    let menu = d.apps.frame_buttons(w)[3];
    let at = center(&mut d, menu);
    click(&mut d, at);
    assert_eq!(d.menu.as_ref().expect("open").labels, ["About", "Edit", "New Note", "Export"]);
    // An app's own item is a `menu` event on the content area.
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    let out = key(&mut d, Key::Enter);
    assert_eq!(events(&out), [(1, "menu".to_owned(), json!("Export"))]);

    // About asks db for the installed app, and shows its version.
    click(&mut d, at);
    let out = key(&mut d, Key::Enter);
    let [Out::Request { token, to, params, .. }] = &out[..] else { panic!("{out:?}") };
    assert_eq!((to.as_str(), &params["where"]), ("db", &json!({"id": "org.example.test"})));
    let docs = json!({"docs": [{"id": "a", "type": "App", "created": 1, "updated": 1,
        "data": {"id": "org.example.test", "name": "Tester", "version": "1.2.3"}}]});
    d.call(Call::Reply { token: *token, result: Ok(docs) });
    assert!(d.scene.node(prompt::PROMPT).is_some());
    let texts: Vec<String> = d
        .scene
        .ids()
        .filter(|&id| d.is_within(id, prompt::PROMPT))
        .filter_map(|id| prop(&d, id, "text").as_str().map(str::to_owned))
        .collect();
    assert!(
        texts.contains(&"About Tester".to_owned()) && texts.contains(&"Version 1.2.3".to_owned()),
        "{texts:?}"
    );
    key(&mut d, Key::Enter);
    assert!(d.scene.node(prompt::PROMPT).is_none(), "OK closes it");
}

#[test]
fn only_the_title_and_app_menu_can_be_set_on_the_content_area() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    for props in [
        json!({"x": 5}),
        json!({"title": null}),
        json!({"title": 5}),
        json!({"app_menu": "About"}),
        json!({"app_menu": [1, 2]}),
    ] {
        let out = d.call(request(
            9,
            "commit",
            json!({"window": w, "ops": [{"op": "set", "id": 1, "props": props}]}),
            false,
        ));
        assert!(matches!(&out[..], [Out::Respond { result: Err(_), .. }]), "{props}: {out:?}");
    }
}

#[test]
fn the_title_bar_is_as_tall_as_the_sheet_says() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let frame = d.apps.frame_of(w).unwrap();
    d.draw_list();
    assert_eq!(prop(&d, frame, "title_height"), json!(28.0), "the system sheet's .titlebar height");
    // Never shorter than its title (a 13px line, 17px, and a pixel each side).
    let edits = crate::style::Sheet::parse(".titlebar { height: 10px }").strict().unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    d.drain();
    d.draw_list();
    assert_eq!(prop(&d, frame, "title_height"), json!(19.0));
    let edits = crate::style::Sheet::parse(".titlebar { height: 55px }").strict().unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    d.drain();
    d.draw_list();
    let out = d.drain();
    assert_eq!(prop(&d, frame, "title_height"), json!(55.0));
    let content = d.apps.content_of(w).unwrap();
    assert_eq!(prop(&d, content, "y"), json!(55.0), "the content area starts under it");
    assert_eq!(prop(&d, frame, "h"), json!(300.0 + 55.0 + 1.0), "keeping its size, over the bottom border");
    assert!(out.is_empty(), "so the app isn't told of a resize: {out:?}");
    let close = d.apps.frame_buttons(w)[0];
    assert_eq!(prop(&d, close, "w"), json!(37.0), "the buttons grow with it");
    // Dragging goes by the new height.
    let f = rect(&mut d, frame);
    d.input(Input::MotionTo { x: f.x + 200.0, y: f.y + 45.0 });
    d.input(Input::Button { pressed: true });
    assert!(d.wm.is_dragging());
}

#[test]
fn a_title_bars_buttons_have_classes_a_sheet_can_style() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    d.draw_list();
    let [close, max, min, menu] = d.apps.frame_buttons(w)[..] else { panic!("four buttons") };
    for b in [close, max, min, menu] {
        assert_eq!(d.scene.style(b).background, Some(crate::scene::Rgba::TRANSPARENT), "ghost buttons");
    }
    let edits = crate::style::Sheet::parse(".close-button { background: #ff0000 }").strict().unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    d.draw_list();
    let red = crate::css_color::parse("#ff0000");
    assert_eq!(d.scene.style(close).background, red, "each has its own class too");
    assert_ne!(d.scene.style(max).background, red);
}

/// A system sheet edit, applied.
fn edit(d: &mut Desktop, css: &str) {
    let edits = crate::style::Sheet::parse(css).strict().unwrap();
    d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
    d.draw_list();
}

#[test]
fn every_part_of_a_title_bar_follows_its_height() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    d.call(Call::CandyCaneTitleBars { on: true });
    for h in [19.0, 28.0, 44.0, 80.0] {
        edit(&mut d, &format!(":root {{ --titlebar-height: {h}px }}"));
        let frame = d.apps.frame_of(w).unwrap();
        let top = rect(&mut d, frame).y;
        // The bar from the frame's border to the line under it, with nothing else
        // to fill it.
        let [bar, title] = d.apps.title_parts(w).unwrap();
        let bar = rect(&mut d, bar);
        assert_eq!((bar.y, bar.h), (top + 1.0, h - 1.0), "{h}");
        let content = d.apps.content_of(w).unwrap();
        assert_eq!(rect(&mut d, content).y, top + h, "{h}");
        // Title, backing and buttons centred in it (to the nearest pixel), and
        // the buttons inside it.
        let back = d.apps.title_back(w).unwrap();
        let mut parts = d.apps.frame_buttons(w);
        parts.extend([title, back]);
        for part in parts {
            let r = rect(&mut d, part);
            assert!((r.y + r.h / 2.0 - (top + h / 2.0)).abs() <= 0.5, "{h}: {r:?} in {bar:?}");
        }
        let close = d.apps.frame_buttons(w)[0];
        let close = rect(&mut d, close);
        assert!(close.y > bar.y && close.y + close.h < bar.y + bar.h, "{h}: {close:?} in {bar:?}");
        // What's pressed to drag it, too.
        assert_eq!(crate::wm::title_height(&d.scene, frame), h);
    }
}

#[test]
fn a_candy_cane_shine_reaches_the_top_at_any_height_and_its_own_height_counts() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    d.call(Call::CandyCaneTitleBars { on: true });
    let height = |d: &Desktop| prop(d, d.apps.frame_of(w).unwrap(), "title_height");
    for h in [28.0, 44.0] {
        edit(&mut d, &format!(".titlebar {{ height: {h}px; border-radius: 6px }}"));
        let bar = d.apps.title_parts(w).unwrap()[0];
        let rect = rect(&mut d, bar);
        let list = d.draw_list();
        // Its stripes, and the shading over them, each over the whole bar with
        // only its top corners round.
        let quads: Vec<_> = list
            .layers
            .iter()
            .flat_map(|l| &l.quads)
            .filter(|q| q.rect == rect && q.gradient.is_some())
            .collect();
        assert_eq!(quads.len(), 2, "{h}");
        for q in &quads {
            assert_eq!((q.radius, q.square), (6.0, crate::scene::QuadItem::SQUARE_BOTTOM));
        }
        let top = quads[1].gradient.as_ref().unwrap();
        let shine = d.scene.style(bar).var("candy-shine");
        assert_eq!(top.colors().last(), Some(shine));
        assert_eq!(top.stops(rect.h).last().unwrap().at, 1.0, "full at the top, {h}");
    }
    // `.candy-titlebar` may have a height of its own, only while it's on.
    edit(&mut d, ".candy-titlebar { height: 50px }");
    assert_eq!(height(&d), json!(50.0));
    d.call(Call::CandyCaneTitleBars { on: false });
    d.draw_list();
    assert_eq!(height(&d), json!(28.0));
}

#[test]
fn a_title_bar_is_rounded_as_its_window_is_at_any_radius() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    d.call(Call::CandyCaneTitleBars { on: true });
    let bar = d.apps.title_parts(w).unwrap()[0];
    let frame = d.apps.frame_of(w).unwrap();
    // `--radius`, and the window's corners: no rounder than the 28px bar is tall.
    for (radius, corners) in [(0.0, 0.0), (3.0, 3.0), (12.0, 12.0), (20.0, 20.0), (28.0, 28.0), (60.0, 28.0)]
    {
        edit(&mut d, &format!(":root {{ --radius: {radius}px }}"));
        let (window, bar) = (rect(&mut d, frame), rect(&mut d, bar));
        let list = d.draw_list();
        let quads = || list.layers.iter().flat_map(|l| &l.quads);
        let own = quads().find(|q| q.rect == window && !q.is_shadow()).expect("the window's");
        assert_eq!(own.radius, corners, "{radius}");
        // The stripes and the shading: 1px inside the window's border, so 1px less
        // round, in quads tall enough for the shader to draw that, shown only
        // where the bar is.
        let bars: Vec<_> =
            quads().filter(|q| q.gradient.is_some() && (q.rect.x, q.rect.y) == (bar.x, bar.y)).collect();
        assert_eq!(bars.len(), 2, "{radius}");
        for q in bars {
            assert_eq!(q.radius, (corners - 1.0).max(0.0), "{radius}");
            assert!(q.radius <= q.rect.h / 2.0, "{radius}: {:?}", q.rect);
            assert_eq!(q.rect.intersect(&q.clip), bar, "{radius}");
        }
    }
}

#[test]
fn an_apps_backgrounds_keep_to_its_windows_corners() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let [r, g, b] = ["#ff0000", "#00ff00", "#0000ff"];
    let content = d.apps.content_of(w).unwrap();
    let area = rect(&mut d, content);
    let (cw, ch) = (area.w, area.h);
    // A sidebar down the left, a 10px status bar across the bottom of the rest,
    // and a panel clear of the corners.
    commit(
        &mut d,
        7,
        w,
        json!([
            {"op": "create", "id": 2, "type": "rect", "props": {"w": 80, "h": ch, "color": r}},
            {"op": "create", "id": 3, "type": "rect", "props": {"x": 80, "y": ch - 10.0, "w": cw - 80.0, "h": 10, "color": g}},
            {"op": "create", "id": 4, "type": "rect", "props": {"x": 90, "y": 10, "w": 40, "h": 20, "color": b}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "insert", "parent": 1, "child": 4, "index": 2},
        ]),
    );
    let quads = |d: &mut Desktop| {
        d.relayout();
        let list = d.draw_list();
        [r, g, b].map(|c| {
            let c = crate::css_color::parse(c).unwrap();
            list.layers.iter().flat_map(|l| &l.quads).find(|q| q.color == c).cloned().expect("drawn")
        })
    };
    let shown = |q: &crate::scene::QuadItem| q.rect.intersect(&q.clip);
    // At the default radius, nothing is changed.
    let plain = quads(&mut d);
    assert!(plain.iter().all(|q| q.radius == 0.0));
    for radius in [12.0, 28.0] {
        edit(&mut d, &format!(":root {{ --radius: {radius}px }}"));
        let [side, status, panel] = quads(&mut d);
        assert_eq!(panel, plain[2], "clear of the corners");
        for (q, was, square) in [(&side, &plain[0], 0b0111), (&status, &plain[1], 0b1011)] {
            assert_eq!(shown(q), shown(was), "{radius}: it shows where it did");
            assert_eq!((q.radius, q.square), (radius - 1.0, square), "{radius}: one corner round");
            assert!(q.radius <= q.rect.w.min(q.rect.h) / 2.0, "{radius}: {:?}", q.rect);
            assert_eq!(q.rect.y + q.rect.h, area.y + ch, "{radius}: to the window's bottom");
        }
        assert_eq!(side.rect.x, area.x);
        assert_eq!(status.rect.x + status.rect.w, area.x + cw);
    }
}

#[test]
fn an_apps_gradients_and_pictures_keep_to_its_windows_corners() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    let content = d.apps.content_of(w).unwrap();
    let area = rect(&mut d, content);
    let (cw, ch) = (area.w, area.h);
    // A felt over all of it, and over that a page and a video, both to the bottom
    // right corner.
    let frame = |id: u64, service: &str| {
        json!({"op": "create", "id": id, "type": "surface", "props": {"x": 100, "y": 20, "w": cw - 100.0,
            "h": ch - 20.0, "service": service}})
    };
    commit(
        &mut d,
        7,
        w,
        json!([
            {"op": "create", "id": 2, "type": "rect", "props": {"w": cw, "h": ch, "color": "#2f7a4f", "gradient": ["#2f7a4f", "#1d5536"]}},
            frame(3, "web"),
            frame(4, "video"),
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "insert", "parent": 1, "child": 4, "index": 2},
        ]),
    );
    for (id, frame) in [(3, "web"), (4, "video")] {
        let node = global(&d, w, id);
        d.set(node, json!({"_frame": frame, "_iw": 64, "_ih": 64}));
    }
    let drawn = |d: &mut Desktop| {
        d.relayout();
        let list = d.scene.draw_list();
        let felt = list.layers.iter().flat_map(|l| &l.quads).find(|q| {
            q.gradient.is_some() && (q.rect.w - cw).abs() < 0.1 && q.rect.y + q.rect.h > area.y + ch - 1.0
        });
        let image = |blob: &str| {
            list.layers.iter().flat_map(|l| &l.images).find(|i| i.blob == blob).cloned().expect("drawn")
        };
        (felt.cloned().expect("drawn"), image("web"), image("video"))
    };
    let (felt, page, video) = drawn(&mut d);
    assert_eq!((felt.radius, page.radius, video.radius), (0.0, 0.0, 0.0), "as they were by default");
    edit(&mut d, ":root { --radius: 28px }");
    let (round, cut, square) = drawn(&mut d);
    assert_eq!((round.radius, round.square), (27.0, 0b0011), "both bottom corners");
    assert_eq!((round.rect, &round.gradient), (felt.rect, &felt.gradient), "filling the window, the same");
    assert_eq!(square, video, "a video stays one a display plane can show");
    // The page shows where it did, the same part of it at each place, with only
    // its bottom right corner in sight.
    assert_eq!(cut.radius, 27.0);
    assert_eq!(cut.rect.intersect(&cut.clip), page.rect.intersect(&page.clip));
    assert_eq!((cut.rect.x + cut.rect.w, cut.rect.y + cut.rect.h), (area.x + cw, area.y + ch));
    assert!(cut.rect.x <= page.rect.x - 27.0 && cut.rect.y <= page.rect.y - 27.0, "{:?}", cut.rect);
    let at = |i: &crate::scene::ImageItem, x: f32, y: f32| {
        [i.uv.x + (x - i.rect.x) / i.rect.w * i.uv.w, i.uv.y + (y - i.rect.y) / i.rect.h * i.uv.h]
    };
    for (x, y) in [(area.x + 100.0, area.y + 20.0), (area.x + cw, area.y + ch)] {
        let (a, b) = (at(&cut, x, y), at(&page, x, y));
        assert!((a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4, "{a:?} {b:?}");
    }
}

/// An app that paints all of its window: one opaque rect, far bigger than it.
fn painted() -> Value {
    json!([
        {"op": "create", "id": 2, "type": "rect",
         "props": {"x": -500, "y": -500, "w": 9000, "h": 9000, "color": "#2f7a4f"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ])
}

/// Whether window `w`'s 1px border is drawn at its frame's edges, and what its app
/// paints (node 2) reaches just to it at the sides and bottom.
#[track_caller]
fn has_its_border(d: &mut Desktop, w: u64, when: &str) {
    let frame = d.apps.frame_of(w).unwrap();
    let f = rect(d, frame);
    let surface = d.apps.surface(w).unwrap();
    let body = quad_of(d, surface);
    assert_eq!((body.rect, body.border_width), (f, 1.0), "{when}: the border is round the frame");
    assert_eq!(body.border_color.0[3], 255, "{when}");
    let app = global(d, w, 2);
    let app = quad_of(d, app);
    let shown = app.rect.intersect(&app.clip);
    assert_eq!(shown.x, f.x + 1.0, "{when}: left");
    assert_eq!(shown.x + shown.w, f.x + f.w - 1.0, "{when}: right");
    assert_eq!(shown.y + shown.h, f.y + f.h - 1.0, "{when}: bottom");
}

#[test]
fn a_window_shows_its_border_whatever_its_app_paints() {
    let mut d = desk();
    d.call(Call::ReduceMotion { on: true });
    let w = open(&mut d, 7, painted());
    has_its_border(&mut d, w, "as it opened");
    assert_eq!(d.apps.size_of(w), Some((400, 300)), "the size it asked for is its content's");
    d.apps.resize(&mut d.scene, w, 520, 380);
    has_its_border(&mut d, w, "resized");
    d.call(Call::CandyCaneTitleBars { on: true });
    has_its_border(&mut d, w, "with a candy-cane title bar");
    d.call(Call::Theme { dark: true });
    has_its_border(&mut d, w, "in the dark theme");
    edit(&mut d, ":root { --titlebar-height: 44px }");
    has_its_border(&mut d, w, "with a taller title bar");
    // Maximized and tiled, its frame fills its part of the work area.
    let frame = d.apps.frame_of(w).unwrap();
    d.toggle_maximize(w);
    has_its_border(&mut d, w, "maximized");
    let max = rect(&mut d, frame);
    assert_eq!((max.x, max.w), (0.0, 1280.0));
    edit(&mut d, ":root { --titlebar-height: 28px }");
    assert_eq!(rect(&mut d, frame), max, "still filling it with another title bar");
    d.place_top(crate::apps::Place::Left);
    has_its_border(&mut d, w, "tiled");
    assert_eq!(rect(&mut d, frame), Rect { w: 640.0, ..max });
}

#[test]
fn a_window_without_a_title_bar_has_its_border_all_round() {
    let mut d = desk();
    let params = json!({"title": "Clock", "width": 200, "height": 100, "widget": true, "x": 400, "y": 300});
    let out = d.call(request(10, "open_window", params, true));
    let Some(Out::Part { data, .. }) = out.first() else { panic!("{out:?}") };
    let w = data["window"].as_u64().unwrap();
    commit(&mut d, 10, w, painted());
    let frame = d.apps.frame_of(w).unwrap();
    d.scene.end_window_animation(frame);
    has_its_border(&mut d, w, "a widget");
    assert_eq!(rect(&mut d, frame), Rect { x: 400.0, y: 300.0, w: 202.0, h: 102.0 });
    let content = d.apps.content_of(w).unwrap();
    assert_eq!(rect(&mut d, content), Rect { x: 401.0, y: 301.0, w: 200.0, h: 100.0 }, "the top too");
}

#[test]
fn an_app_can_retitle_its_window() {
    let mut d = desk();
    d.call(Call::CandyCaneTitleBars { on: true });
    let w = open(&mut d, 7, json!([]));
    d.draw_list();
    let frame = d.apps.frame_of(w).unwrap();
    let text = d.apps.title_parts(w).unwrap()[1];
    let back = d.apps.title_back(w).unwrap();
    let before = rect(&mut d, back).w;
    let retitle = |d: &mut Desktop, title: &str| {
        commit(d, 7, w, json!([{"op": "set", "id": 1, "props": {"title": title}}]));
        d.draw_list();
    };
    retitle(&mut d, "Cards - Forty Thieves");
    assert_eq!(prop(&d, text, "text"), json!("Cards - Forty Thieves"));
    assert_eq!(prop(&d, frame, "title"), json!("Cards - Forty Thieves"), "what window lists read");
    assert!(rect(&mut d, back).w > before + 50.0, "the backing fits the longer title");
    let content = d.apps.content_of(w).unwrap();
    assert_eq!(prop(&d, content, "title"), Value::Null, "it's the frame's");
    // While it's minimized too: its entry in the top bar follows.
    d.minimize(frame);
    let said = |d: &Desktop, s: &str| d.scene.ids().any(|id| prop(d, id, "label") == json!(s));
    assert!(said(&d, "Cards - Forty Thieves"));
    retitle(&mut d, "Cards - Golf");
    assert!(said(&d, "Cards - Golf") && !said(&d, "Cards - Forty Thieves"));
}

#[test]
fn the_cards_table_is_green_to_the_bottom_of_its_window_at_any_size() {
    let mut d = desk();
    let params = json!({"title": "Cards", "width": 1080, "height": 620,
                        "style": include_str!("../../../../../apps/cards/src/style.css")});
    let out = d.call(request(7, "open_window", params, true));
    let Some(Out::Part { data, .. }) = out.first() else { panic!("{out:?}") };
    assert!(data.get("style_errors").is_none(), "{data}");
    let w = data["window"].as_u64().unwrap();
    // As apps/cards lays its window out: a toolbar, and the table in the rest.
    let ops = json!([
        {"op": "create", "id": 2, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 3, "type": "toolbar", "props": {"h": 38, "gap": 8, "padding": [6, 10]}},
        {"op": "create", "id": 4, "type": "group", "props": {"grow": 1, "clip": true, "class": "felt"}},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    commit(&mut d, 7, w, ops);
    let frame = d.apps.frame_of(w).unwrap();
    d.scene.end_window_animation(frame);
    let felt = global(&d, w, 4);
    for (cw, ch) in [(1080, 620), (1081, 621), (640, 333), (300, 200), (1200, 701)] {
        // Nothing back from the app: what's drawn is right the moment it's resized.
        d.apps.resize(&mut d.scene, w, cw, ch);
        let green = quad_of(&mut d, felt);
        assert!(green.gradient.is_some());
        let f = rect(&mut d, frame);
        let bottom = f.y + f.h - 1.0;
        assert_eq!((green.rect.x, green.rect.w), (f.x + 1.0, cw as f32), "{cw}x{ch}");
        assert_eq!(green.rect.y + green.rect.h, bottom, "{cw}x{ch}: down to the border");
        assert_eq!(green.rect.h, ch as f32 - 38.0, "{cw}x{ch}");
    }
}
