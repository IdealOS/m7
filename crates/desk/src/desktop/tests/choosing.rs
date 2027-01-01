//! Screenshots the user takes: choosing what of the screen, and keeping it.

use super::*;
use crate::headless::Image;

const NONE: Mods = Mods { logo: false, ctrl: false, alt: false, shift: false };

/// A desktop of a backend that reads the screen back, choosing.
fn choosing() -> Desktop {
    let mut d = desk();
    d.set_captures(true);
    d.input(Input::Key { key: Key::PrintScreen, mods: NONE });
    assert!(d.choosing.is_some());
    assert_eq!(d.cursor_shape(), crate::cursor::Shape::Cross);
    d
}

fn drag(d: &mut Desktop, from: (f32, f32), to: (f32, f32)) -> Vec<Out> {
    let mut out = d.input(Input::MotionTo { x: from.0, y: from.1 }).1;
    out.extend(d.input(Input::Button { pressed: true }).1);
    out.extend(d.input(Input::MotionTo { x: to.0, y: to.1 }).1);
    out.extend(d.input(Input::Button { pressed: false }).1);
    out
}

/// The shot asked for, once the frame that no longer shows the choosing is drawn.
fn taken(d: &mut Desktop) -> Shot {
    assert!(d.choosing.is_none(), "chosen");
    assert!(d.take_shots().is_empty(), "the screen still shows the choosing");
    d.draw_list();
    let mut shots = d.take_shots();
    assert_eq!(shots.len(), 1);
    let shot = shots.remove(0);
    assert!(shot.is_kept());
    shot
}

fn note(d: &Desktop) -> Option<String> {
    let mut texts = d.scene.ids().filter_map(|id| d.scene.node(id)?.props.get("text")?.as_str());
    texts.find(|t| t.to_lowercase().contains("screenshot")).map(str::to_owned)
}

#[test]
fn a_drag_takes_that_area_and_importd_keeps_it() {
    let mut d = choosing();
    drag(&mut d, (300.0, 200.0), (100.0, 100.0));
    let shot = taken(&mut d);
    assert_eq!(shot.crop, Some(Rect { x: 100.0, y: 100.0, w: 200.0, h: 100.0 }));
    // The display's frames have twice the pixels.
    let shown = Image { width: 2560, height: 1600, pixels: vec![90; 2560 * 1600 * 4] };
    d.finish_shot(shot, Some(shown));
    let Ok([Out::KeepShot { token, job }]) = <[Out; 1]>::try_from(d.take_outs()) else { panic!("kept") };
    assert_eq!(note(&d).as_deref(), Some("Saving the screenshot\u{2026}"));
    let made = job.run().unwrap();
    assert!(made.name.starts_with("Screenshot 20") && made.name.ends_with(".png"), "{}", made.name);
    assert!(made.png.starts_with(b"\x89PNG"));
    assert_eq!((made.width, made.height), (400, 200));

    let result = Ok(json!({"doc": "d1", "blob": "b3:aa", "width": 400, "height": 200}));
    let out = d.call(Call::Reply { token, result });
    assert_eq!(note(&d).as_deref(), Some("Screenshot saved in Photos and copied"));
    let image = d.clipboard.image.as_ref().expect("copied");
    assert_eq!((&*image.blob, &*image.mime, image.width, image.height), ("b3:aa", "image/png", 400, 200));
    assert_eq!(d.clipboard.doc.as_deref(), Some("d1"));
    assert_eq!(asked_session(out), [("open".to_owned(), json!({"doc": "d1", "app": "org.moxon-os.markup"}))]);
}

/// What session has been asked for, and how.
fn asked_session(out: Vec<Out>) -> Vec<(String, Value)> {
    let asked = out.into_iter().filter_map(|o| match o {
        Out::Request { to, method, params, .. } if to == "session" => Some((method, params)),
        _ => None,
    });
    asked.collect()
}

/// Open a window of app `id`.
fn open_as(d: &mut Desktop, request: u64, id: &str) -> u64 {
    let from = Some(Sender::App { app: id.into(), conn: request });
    let params = json!({"title": id, "width": 400, "height": 300});
    let out = d.call(Call::Request { id: request, from, method: "open_window".into(), params, stream: true });
    let window = out.iter().find_map(|o| match o {
        Out::Part { data, .. } => data["window"].as_u64(),
        _ => None,
    });
    window.expect("opened")
}

#[test]
fn markup_comes_forward_with_a_screenshot_if_its_open() {
    let mut d = choosing();
    key(&mut d, Key::Escape);
    let markup = open_as(&mut d, 1, "org.moxon-os.markup");
    let other = open_as(&mut d, 2, "org.moxon-os.notes");
    let frame = |d: &Desktop, w| d.apps.frame_of(w);
    assert_eq!(d.top_window(), frame(&d, other));
    let token = d.keeping_shot();
    // However long ago the keys were pressed.
    d.last_asked = None;
    let result = Ok(json!({"doc": "d1", "blob": "b3:aa", "width": 4, "height": 2}));
    d.call(Call::Reply { token, result });
    assert_eq!(d.top_window(), frame(&d, markup));
}

#[test]
fn one_that_isnt_kept_says_so_and_leaves_the_clipboard() {
    let mut d = choosing();
    d.clipboard = protocol::Clipboard::text("mine".into());
    key(&mut d, Key::Enter);
    let shot = taken(&mut d);
    assert_eq!(shot.crop, None, "Enter takes the whole screen");
    d.finish_shot(shot, Some(Image { width: 1, height: 1, pixels: vec![255; 4] }));
    let Ok([Out::KeepShot { token, .. }]) = <[Out; 1]>::try_from(d.take_outs()) else { panic!("kept") };
    let e = BusError { code: "no_such_service".into(), message: "import isn't there".into() };
    let out = d.call(Call::Reply { token, result: Err(e) });
    assert_eq!(note(&d).as_deref(), Some("The screenshot couldn\u{2019}t be saved"));
    assert_eq!(d.clipboard.text, "mine");
    assert!(asked_session(out).is_empty(), "there's nothing to open");
}

#[test]
fn a_click_takes_the_window_there_brought_forward_and_no_app_hears_it() {
    let mut d = desk();
    d.set_captures(true);
    let under = open(&mut d, 1, widgets());
    let over = open(&mut d, 2, widgets());
    let (under, over) = (d.apps.frame_of(under).unwrap(), d.apps.frame_of(over).unwrap());
    // One partly over the other: they open side by side.
    for (id, x, y) in [(under, 100.0, 100.0), (over, 200.0, 160.0)] {
        d.scene.apply(SceneOp::Set { id, props: props(json!({"x": x, "y": y})) });
    }
    d.relayout();
    let rects = d.scene.screen_rects();
    let (r, o) = (rects[&under].0, rects[&over].0);
    // A place on the lower one that the upper one leaves showing.
    let at = (r.x + 30.0, r.y + r.h / 2.0);
    assert_eq!(d.wm.window_at(&d.scene, o.x + 3.0, o.y + 3.0), Some(over));
    assert!(at.0 < o.x || at.1 < o.y, "{r:?} {o:?}");
    d.input(Input::Key { key: Key::PrintScreen, mods: NONE });
    let out = click(&mut d, at);
    assert!(events(&out).is_empty(), "{out:?}");
    let crop = taken(&mut d).crop.unwrap();
    assert!((crop.x - r.x).abs() <= 1.0 && (crop.w - r.w).abs() <= 1.0, "{crop:?} of {r:?}");
    assert_eq!(d.wm.window_at(&d.scene, o.x + 3.0, o.y + 3.0), Some(under), "it's over the other now");
}

#[test]
fn escape_the_same_keys_and_a_secondary_click_take_nothing() {
    let stops: [&dyn Fn(&mut Desktop); 3] =
        [&|d| drop(key(d, Key::Escape)), &|d| drop(key(d, Key::PrintScreen)), &|d| {
            drop(d.input(Input::Secondary { pressed: true }))
        }];
    for stop in stops {
        let mut d = choosing();
        stop(&mut d);
        assert!(d.choosing.is_none());
        d.draw_list();
        assert!(d.take_shots().is_empty());
    }
}

#[test]
fn choosing_draws_over_everything_until_its_chosen() {
    let mut d = desk();
    d.set_captures(true);
    let before = d.draw_list().layers.len();
    key(&mut d, Key::PrintScreen);
    assert_eq!(d.draw_list().layers.len(), before + 1);
    key(&mut d, Key::Escape);
    assert_eq!(d.draw_list().layers.len(), before);
}

#[test]
fn the_whole_screen_is_taken_at_once_without_the_last_ones_note() {
    let mut d = desk();
    d.set_captures(true);
    d.show_note("Screenshot saved in Photos and copied");
    d.input(Input::Key { key: Key::PrintScreen, mods: Mods { shift: true, ..NONE } });
    assert_eq!(note(&d), None);
    assert_eq!(taken(&mut d).crop, None);
}

#[test]
fn the_apps_menu_starts_choosing() {
    let mut d = desk();
    let out = click(&mut d, (20.0, 15.0));
    answer_apps(&mut d, &out);
    let at = super::pie::label(&mut d, MENU, "Screenshot");
    assert!(events(&click(&mut d, at)).is_empty());
    assert!(d.menu.is_none() && d.choosing.is_some());
    // The click that chose the item isn't one that chooses what to take.
    assert!(d.take_shots().is_empty() && d.next_shots.is_empty());
}
