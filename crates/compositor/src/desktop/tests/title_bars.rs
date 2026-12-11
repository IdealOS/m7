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
    let title = d.apps.title_parts(w).unwrap()[2];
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
