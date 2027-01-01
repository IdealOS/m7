//! Desktop widgets: widget windows on the desktop, and placing them from the
//! Apps menu's Widgets submenu.

use super::*;

/// Open a widget window 200 by 100 at `at` (or where new ones go), with a
/// label in it. Returns its id, its frame and every message sent opening it.
fn open_widget(d: &mut Desktop, request_id: u64, at: Option<(i32, i32)>) -> (u64, NodeId, Vec<Out>) {
    let mut params = json!({"title": "Clock", "width": 200, "height": 100, "widget": true});
    if let Some((x, y)) = at {
        params["x"] = json!(x);
        params["y"] = json!(y);
    }
    let out = d.call(request(request_id, "open_window", params, true));
    let Some(Out::Part { data, .. }) = out.first() else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    let ops = json!([
        {"op": "create", "id": 2, "type": "label", "props": {"text": "9:41"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    d.call(request(request_id + 1000, "commit", json!({"window": window, "ops": ops}), false));
    let frame = d.apps.frame_of(window).unwrap();
    d.scene.end_window_animation(frame);
    (window, frame, out)
}

/// The `moved` events in `out`, as (x, y).
fn moves(out: &[Out]) -> Vec<(i32, i32)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Part { data, .. } => match serde_json::from_value(data.clone()).ok()? {
                WindowEvent::Moved { x, y } => Some((x, y)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn a_widget_opens_where_asked_kept_on_the_screen_and_says_where() {
    let mut d = desk();
    let (_, frame, out) = open_widget(&mut d, 10, Some((5000, 300)));
    assert_eq!(moves(&out), [(1078, 300)], "kept on a 1280-wide screen, and told so");
    assert_eq!(prop(&d, frame, "title_height"), json!(0), "no title bar");
    assert_eq!(prop(&d, frame, "desktop_widget"), json!(true));
    // One with no place goes near the top right, and the next steps away from it.
    let (_, a, out) = open_widget(&mut d, 20, None);
    let (_, b, _) = open_widget(&mut d, 30, None);
    let [(ax, ay)] = moves(&out)[..] else { panic!("{out:?}") };
    assert!(ax > 900 && ay >= shell::BAR_HEIGHT as i32, "top right, below the top bar: {ax}, {ay}");
    assert_ne!(d.scene.local_rect(a).map(|r| (r.x, r.y)), d.scene.local_rect(b).map(|r| (r.x, r.y)));
}

#[test]
fn widgets_stay_under_app_windows_which_keep_the_keyboard() {
    let mut d = desk();
    let window = open(&mut d, 1, widgets());
    let app_frame = d.apps.frame_of(window).unwrap();
    let (_, widget, _) = open_widget(&mut d, 10, Some((900, 500)));
    let below = |d: &Desktop| {
        let order = d.scene.top_level();
        order.iter().position(|&f| f == widget) < order.iter().position(|&f| f == app_frame)
    };
    assert!(below(&d), "opened under the window that was there");
    let order = d.scene.top_level();
    let at = |id| order.iter().position(|&f| f == id);
    assert!(at(DESKTOP).is_some() && at(DESKTOP) < at(widget), "but over the desktop: {order:?}");
    click(&mut d, (950.0, 550.0));
    assert!(below(&d), "a click on it doesn't bring it up");
    assert_eq!(d.top_window(), Some(app_frame), "the keyboard stays with the app");
    // Even with no app window, keys that close or minimize the top window leave it be.
    d.minimize(app_frame);
    assert_eq!(d.top_window(), None);
    assert!(wm::is_window(&d.scene, widget));
}

#[test]
fn a_widget_is_dragged_by_its_body_and_its_app_hears_where_to() {
    let mut d = desk();
    let (_, frame, _) = open_widget(&mut d, 10, Some((400, 300)));
    let out = drag(&mut d, (450.0, 350.0), (550.0, 390.0));
    assert_eq!(moves(&out), [(500, 340)]);
    let r = d.scene.local_rect(frame).unwrap();
    assert_eq!((r.x, r.y), (500.0, 340.0));
    // An edge doesn't resize it: the press drags it too.
    let out = drag(&mut d, (501.0, 345.0), (511.0, 345.0));
    assert_eq!(d.apps.size_of(d.apps.window_of(frame).unwrap()), Some((200, 100)));
    assert_eq!(moves(&out).len(), 1);
}

#[test]
fn widgets_show_on_every_workspace_and_the_switcher_passes_them_by() {
    let mut d = desk();
    let window = open(&mut d, 1, widgets());
    let app_frame = d.apps.frame_of(window).unwrap();
    let (_, widget, _) = open_widget(&mut d, 10, Some((900, 500)));
    d.switch_workspace(2);
    assert!(!wm::is_window(&d.scene, app_frame), "the app's window stays on 1");
    assert!(wm::is_window(&d.scene, widget), "the widget is on 2 as well");
    d.switch_workspace(1);
    assert_eq!(d.wm.raise_next(&mut d.scene), Some(app_frame));
    assert_eq!(d.wm.raise_next(&mut d.scene), Some(app_frame));
}

/// Open the Apps menu at (`x`, `y`) on the desktop, with an app that offers two widgets.
fn apps_menu_with_widgets(d: &mut Desktop, at: (f32, f32)) {
    let out = right_click(d, at);
    let [Out::Request { token, .. }] = &out[..] else { panic!("{out:?}") };
    let docs = json!({"docs": [
        {"id": "a", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.moxon-os.notes", "name": "Notes"}},
        {"id": "b", "type": "App", "created": 1, "updated": 1, "data": {
            "id": protocol::scene::WIDGETS_APP, "name": "Widgets",
            "widgets": [{"id": "digital-clock", "name": "Digital Clock"}, {"id": "analog-clock", "name": "Analog Clock"}]
        }}
    ]});
    d.call(Call::Reply { token: *token, result: Ok(docs) });
}

#[test]
fn the_apps_menu_has_a_widgets_submenu_whose_choice_places_one_at_the_pointer() {
    let mut d = desk();
    apps_menu_with_widgets(&mut d, (600.0, 500.0));
    let m = d.menu.as_ref().expect("open");
    assert_eq!(
        m.labels,
        ["Widgets", "Notes", "Screenshot", "Sleep", "Shut Down"],
        "the widgets' app isn't listed itself"
    );
    key(&mut d, Key::Right);
    let s = d.menu.as_ref().unwrap().sub.as_ref().expect("the Widgets submenu");
    assert_eq!(s.labels, ["Analog Clock", "Digital Clock"]);
    key(&mut d, Key::Down);
    let out = key(&mut d, Key::Enter);
    let created: Vec<&Value> = out
        .iter()
        .filter_map(|o| match o {
            Out::Request { to, method, params, .. } if to == "db" && method == "create" => Some(params),
            _ => None,
        })
        .collect();
    assert_eq!(
        created,
        [
            &json!({"type": "Widget", "data": {"app": protocol::scene::WIDGETS_APP, "kind": "digital-clock", "x": 600, "y": 500}})
        ]
    );
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
            if to == "session" && method == "launch" && params["app"] == protocol::scene::WIDGETS_APP)),
        "the app has no window, so it's started: {out:?}"
    );
}
