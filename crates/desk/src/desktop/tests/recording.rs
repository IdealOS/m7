//! Recording the screen: turning it on and off, and what the desktop shows meanwhile.

use super::*;
use crate::film::{Film, Finishing};
use crate::shell::SHARING;

const NONE: Mods = Mods { logo: false, ctrl: false, alt: false, shift: false };

fn able() -> Desktop {
    let mut d = desk();
    d.record_available();
    d
}

/// What the top bar says, if it does.
fn mark(d: &Desktop) -> Option<String> {
    let p = &d.scene.node(SHARING).unwrap().props;
    (p["hidden"] == json!(false)).then(|| p["label"].as_str().unwrap().to_owned())
}

fn film() -> Finishing {
    Film::start(&std::env::temp_dir(), (640, 480), 30, None).unwrap().finish()
}

/// What it asks importd to keep: the request's token and the file's name.
fn kept(d: &mut Desktop) -> Vec<(u64, String)> {
    let outs = d.take_outs().into_iter();
    outs.filter_map(|o| match o {
        Out::KeepFilm { token, job } => Some((token, job.name)),
        _ => None,
    })
    .collect()
}

fn pointer(d: &mut Desktop) -> Option<Rect> {
    let list = d.draw_list();
    let layer = list.layers.last().unwrap();
    (layer.key.0 == NodeId::MAX - 2).then(|| {
        let edge = |f: fn(&Rect) -> f32| layer.quads.iter().map(|q| f(&q.rect)).fold(f32::MAX, f32::min);
        let far = |f: fn(&Rect) -> f32| layer.quads.iter().map(|q| f(&q.rect)).fold(0.0, f32::max);
        let (x, y) = (edge(|r| r.x), edge(|r| r.y));
        Rect { x, y, w: far(|r| r.x + r.w) - x, h: far(|r| r.y + r.h) - y }
    })
}

#[test]
fn a_computer_that_cant_record_says_so() {
    let mut d = desk();
    d.toggle_recording();
    assert!(!d.recording());
    assert_eq!(d.record_item(), None, "not in the menu");
    assert!(d.switcher_until.is_some(), "a note");
}

#[test]
fn a_recording_is_marked_in_the_top_bar_and_stops_with_a_click_there() {
    let mut d = able();
    assert_eq!((d.record_item(), mark(&d)), (Some("Record Screen"), None));
    d.toggle_recording();
    assert!(d.recording());
    assert_eq!((d.record_item(), mark(&d).as_deref()), (Some("Stop Recording"), Some("● Recording")));
    assert_eq!(d.idle_sleep_at(), None, "the screen stays on");

    let r = d.scene.screen_rects()[&SHARING].0;
    d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 5.0 });
    d.input(Input::Button { pressed: true });
    d.input(Input::Button { pressed: false });
    assert!(!d.recording());
    assert_eq!(mark(&d), None);

    d.recorded(film(), false);
    let [(token, name)] = &kept(&mut d)[..] else { panic!("one to keep") };
    assert!(name.starts_with("Screen Recording ") && name.ends_with(".mp4"), "{name}");
    d.call(Call::Reply { token: *token, result: Ok(json!({"doc": "v1", "blob": "ab"})) });
    assert!(kept(&mut d).is_empty());
}

#[test]
fn audiod_is_asked_for_what_plays_until_the_recording_ends() {
    use std::io::Write;
    let mut d = able();
    d.toggle_recording();
    let pipe = d.take_outs().into_iter().find_map(|o| match o {
        Out::TapSound { pipe } => Some(pipe.0),
        _ => None,
    });
    let mut pipe = pipe.expect("it's asked");
    let sound = d.recorded_sound();
    assert!(sound.is_some() && d.recorded_sound().is_none(), "the backend's");
    pipe.write_all(&[0]).unwrap();
    drop(sound);
    pipe.write_all(&[0]).unwrap_err();
    // Stopped before the backend took it: nothing's left listening.
    d.toggle_recording();
    d.toggle_recording();
    d.toggle_recording();
    assert!(d.recorded_sound().is_none());
}

#[test]
fn sharing_goes_on_when_a_recording_stops() {
    let mut d = able();
    d.share_available(5901);
    let mut out = Vec::new();
    d.sharing.start(1, &mut out);
    d.share_started(Ok(()));
    d.toggle_recording();
    assert_eq!(mark(&d).as_deref(), Some("● Recording, shared"));
    d.toggle_recording();
    assert_eq!(mark(&d).as_deref(), Some("● Sharing"));
    assert!(d.share_wanted());
}

#[test]
fn one_that_stops_by_itself_or_with_the_screen_is_kept_and_one_that_never_started_isnt() {
    let mut d = able();
    d.toggle_recording();
    d.recorded(film(), true);
    assert!(!d.recording());
    assert_eq!(kept(&mut d).len(), 1);

    d.toggle_recording();
    d.sleep();
    assert!(!d.recording());
    d.recorded(film(), false);
    assert_eq!(kept(&mut d).len(), 1);
    d.wake();

    d.toggle_recording();
    d.recording_failed("no hardware");
    assert!(!d.recording());
    assert!(kept(&mut d).is_empty());
    assert_eq!(mark(&d), None);
}

#[test]
fn the_pointer_is_drawn_in_what_is_recorded_and_follows_the_mouse() {
    let mut d = able();
    d.input(Input::MotionTo { x: 300.0, y: 200.0 });
    assert_eq!(pointer(&mut d), None);
    d.toggle_recording();
    let at = pointer(&mut d).unwrap();
    assert_eq!((at.x, at.y, at.h), (300.0, 200.0, 17.0), "its tip where it points");

    d.scene.clear_dirty();
    d.follow_pointer();
    assert!(!d.scene.is_dirty(), "drawn already");
    d.input(Input::MotionTo { x: 310.5, y: 220.0 });
    d.follow_pointer();
    assert!(d.scene.is_dirty());
    assert_eq!(pointer(&mut d).unwrap().x, 310.0, "on whole pixels");
    d.input(Input::Key { key: Key::Escape, mods: NONE });
    d.toggle_recording();
    assert_eq!(pointer(&mut d), None);
}
