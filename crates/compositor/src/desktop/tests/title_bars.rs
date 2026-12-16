//! Title bars: the frame's buttons at the left, the app menu at the right, and a
//! height the style sheet sets.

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
fn only_the_app_menu_can_be_set_on_the_content_area() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    for props in [json!({"x": 5}), json!({"app_menu": "About"}), json!({"app_menu": [1, 2]})] {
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
    assert_eq!(prop(&d, frame, "h"), json!(300.0 + 55.0), "keeping its size");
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
