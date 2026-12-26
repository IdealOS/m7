//! Full screen: who may ask, what fills the screen, and all the ways out of it.

use super::super::fullscreen::REST;
use super::*;

/// The full screen and pointer events in `out`, and the sizes told.
fn told(out: &[Out]) -> Vec<WindowEvent> {
    let parts = out.iter().filter_map(|o| match o {
        Out::Part { data, .. } => serde_json::from_value(data.clone()).ok(),
        _ => None,
    });
    parts
        .filter(|e| {
            matches!(
                e,
                WindowEvent::FullScreen { .. } | WindowEvent::Pointer { .. } | WindowEvent::Resized { .. }
            )
        })
        .collect()
}

fn ask(d: &mut Desktop, window: u64, on: bool) -> (Value, Vec<Out>) {
    let out = d.call(request(500, "full_screen", json!({"window": window, "on": on}), false));
    let answer = out.iter().find_map(|o| match o {
        Out::Respond { id: 500, result: Ok(v) } => Some(v["full_screen"].clone()),
        _ => None,
    });
    (answer.expect("an answer"), out)
}

fn window(d: &mut Desktop, id: u64) -> u64 {
    open(
        d,
        id,
        json!([{"op": "create", "id": 2, "type": "label", "props": {"text": "Film"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}]),
    )
}

/// A window that fills the screen, having just been asked to by a key.
fn full(d: &mut Desktop) -> (u64, Rect) {
    let w = window(d, 7);
    let before = d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap();
    key(d, Key::Char('f'));
    assert_eq!(ask(d, w, true).0, json!(true));
    (w, before)
}

fn content(d: &mut Desktop, w: u64) -> Rect {
    d.relayout();
    d.scene.screen_rects()[&d.apps.content_of(w).unwrap()].0
}

#[test]
fn a_window_fills_the_screen_and_escape_puts_it_back() {
    let mut d = desk();
    let w = window(&mut d, 7);
    let frame = d.apps.frame_of(w).unwrap();
    let before = d.scene.local_rect(frame).unwrap();
    key(&mut d, Key::Char('f'));
    let (on, out) = ask(&mut d, w, true);
    assert_eq!(on, json!(true));
    let full = [WindowEvent::FullScreen { on: true }, WindowEvent::Resized { width: 1280, height: 800 }];
    assert_eq!(told(&out), full);
    assert_eq!(content(&mut d, w), Rect { x: 0.0, y: 0.0, w: 1280.0, h: 800.0 });
    assert_eq!(prop(&d, TOP_BAR, "hidden"), json!(true));
    assert!(d.scene.node(SWITCHER).is_some(), "it says how to leave");
    assert_eq!(ask(&mut d, w, true).0, json!(true), "it is already");

    let out = key(&mut d, Key::Escape);
    let back = [WindowEvent::FullScreen { on: false }, WindowEvent::Resized { width: 400, height: 300 }];
    assert_eq!(told(&out), back);
    assert!(events(&out).is_empty(), "the app doesn't hear the Escape");
    assert_eq!(d.scene.local_rect(frame).unwrap(), before);
    assert_eq!(prop(&d, TOP_BAR, "hidden"), json!(false));
}

#[test]
fn only_the_window_in_use_may_ask() {
    let mut d = desk();
    let a = window(&mut d, 7);
    assert_eq!(ask(&mut d, a, true).0, json!(false), "the user did nothing");
    let b = window(&mut d, 8);
    key(&mut d, Key::Char('f'));
    assert_eq!(ask(&mut d, a, true).0, json!(false), "the key was for the other");
    // A press on the top bar is for no window.
    click(&mut d, (600.0, 10.0));
    assert_eq!(ask(&mut d, b, true).0, json!(false));
    let out = d.call(request(501, "full_screen", json!({"window": 99, "on": true}), false));
    assert!(
        matches!(&out[..], [Out::Respond { id: 501, result: Err(e) }] if e.message.contains("no window 99"))
    );
}

#[test]
fn an_app_cannot_go_straight_back_after_escape() {
    let mut d = desk();
    let (w, _) = full(&mut d);
    key(&mut d, Key::Escape);
    assert_eq!(ask(&mut d, w, true).0, json!(false));
    key(&mut d, Key::Char('f'));
    assert_eq!(ask(&mut d, w, true).0, json!(true), "the user asked again");
}

#[test]
fn anything_else_in_front_ends_it() {
    // Another window.
    let mut d = desk();
    let (w, before) = full(&mut d);
    let out = d.call(request(8, "open_window", json!({"title": "Other", "width": 300, "height": 200}), true));
    assert!(told(&out).contains(&WindowEvent::FullScreen { on: false }));
    assert!(!d.is_full_screen());
    assert_eq!(d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap(), before);

    // A permission prompt: only the system draws one, so it isn't mistaken for the app's.
    let mut d = desk();
    full(&mut d);
    d.call(prompt_call(30, perm()));
    assert!(!d.is_full_screen());

    // The app goes, with its request.
    let mut d = desk();
    full(&mut d);
    d.call(Call::Cancel { id: 7 });
    assert!(!d.is_full_screen());
    assert_eq!(prop(&d, TOP_BAR, "hidden"), json!(false));

    // Another workspace, and minimizing it.
    let mut d = desk();
    full(&mut d);
    d.switch_workspace(2);
    d.take_outs();
    assert!(!d.is_full_screen());
    let mut d = desk();
    let (w, before) = full(&mut d);
    d.minimize_top();
    d.take_outs();
    assert!(!d.is_full_screen());
    assert_eq!(d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap(), before);
}

#[test]
fn a_maximized_window_goes_back_to_maximized() {
    let mut d = desk();
    let w = window(&mut d, 7);
    d.maximize_top();
    let before = content(&mut d, w);
    key(&mut d, Key::Char('f'));
    assert_eq!(ask(&mut d, w, true).0, json!(true));
    // After a restart it's to open where it was before either.
    assert!(d.apps.is_maximized(w));
    assert_eq!(d.apps.unmaximized(&d.scene, w).map(|p| (p.2, p.3)), Some((400, 300)));
    ask(&mut d, w, false);
    assert_eq!(content(&mut d, w), before);
    assert!(d.apps.is_maximized(w));
}

#[test]
fn it_follows_the_screen_and_the_title_bar() {
    let mut d = desk();
    let (w, _) = full(&mut d);
    d.set_screen(1920.0, 1080.0);
    let all = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
    assert_eq!(content(&mut d, w), all);
    d.apps.set_title_bar(&mut d.scene, 50.0, 24.0);
    assert_eq!(content(&mut d, w), all);
}

#[test]
fn a_pointer_left_alone_hides_and_moving_brings_it_back() {
    let mut d = desk();
    full(&mut d);
    d.input(Input::MotionTo { x: 600.0, y: 400.0 });
    let now = Instant::now();
    d.tick(now + REST / 2);
    assert!(d.take_outs().is_empty());
    assert_ne!(d.cursor_shape(), Shape::Away);
    let later = now + REST;
    assert!(d.next_wake(now) <= later);
    d.tick(later);
    assert_eq!(told(&d.take_outs()), [WindowEvent::Pointer { shown: false }]);
    assert_eq!(d.cursor_shape(), Shape::Away);
    assert_eq!(d.next_wake(later), later, "the backend is to look at its shape");
    // Keys don't bring it back; moving does.
    assert!(told(&key(&mut d, Key::Char('k'))).is_empty());
    let out = d.input(Input::MotionTo { x: 610.0, y: 400.0 }).1;
    assert_eq!(told(&out), [WindowEvent::Pointer { shown: true }]);
    assert_ne!(d.cursor_shape(), Shape::Away);
    // Nor is it hidden once the window doesn't fill the screen.
    d.tick(later + REST * 4);
    key(&mut d, Key::Escape);
    assert_ne!(d.cursor_shape(), Shape::Away);
}

/// A window kept over the others, the magnifier's, isn't in front in that sense: it
/// shows over the full screen one, however either came first.
#[test]
fn a_window_kept_on_top_shows_over_it() {
    let on_top = json!({"title": "Magnifier", "width": 240, "height": 160, "on_top": true});
    let mut d = desk();
    let (w, _) = full(&mut d);
    let out = d.call(request(8, "open_window", on_top, true));
    assert!(!told(&out).contains(&WindowEvent::FullScreen { on: false }));
    assert!(d.is_full_screen());
    let list = d.draw_list();
    let film = d.apps.frame_of(w).unwrap();
    let above = list.layers.iter().rposition(|l| l.key.0 == film).unwrap() + 1;
    let kept = d
        .scene
        .top_level()
        .iter()
        .copied()
        .find(|&f| f != film && list.layers[above..].iter().any(|l| l.key.0 == f && !l.quads.is_empty()));
    assert!(kept.is_some(), "drawn over it");
}
