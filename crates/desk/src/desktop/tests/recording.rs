//! Recording the screen: turning it on and off, and what the desktop shows meanwhile.

use super::*;
use crate::film::{Area, Film, Finishing, Shown};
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

const RECORD: Mods = Mods { logo: true, ctrl: true, alt: false, shift: false };

fn press(d: &mut Desktop, mods: Mods) {
    d.input(Input::Key { key: Key::Char('r'), mods });
}

fn drag(d: &mut Desktop, from: (f32, f32), to: (f32, f32)) {
    d.input(Input::MotionTo { x: from.0, y: from.1 });
    d.input(Input::Button { pressed: true });
    d.input(Input::MotionTo { x: to.0, y: to.1 });
    d.input(Input::Button { pressed: false });
}

/// One that records the window of app 1, and its frame.
fn recording_window() -> (Desktop, NodeId) {
    let mut d = able();
    let window = open(&mut d, 1, widgets());
    let frame = d.apps.frame_of(window).unwrap();
    d.scene.apply(SceneOp::Set { id: frame, props: props(json!({"x": 100.0, "y": 80.0})) });
    d.relayout();
    d.choose_recording();
    click(&mut d, (130.0, 90.0));
    assert!(d.recording() && d.choosing.is_none());
    (d, frame)
}

fn part(d: &mut Desktop) -> Area {
    let Shown::Part(area) = d.recorded_part() else { panic!("a part") };
    area
}

#[test]
fn an_area_is_dragged_out_and_recorded_with_a_line_around_it_outside() {
    let mut d = able();
    d.choose_recording();
    assert!(d.choosing.is_some() && !d.recording());
    drag(&mut d, (500.0, 300.0), (200.0, 100.0));
    assert!(d.choosing.is_none() && d.recording());
    let scale = d.pixel_scale;
    let px = |v: f32| (v * scale) as u32;
    let area = Area { x: px(200.0), y: px(100.0), w: px(300.0), h: px(200.0) };
    assert_eq!(d.recording_to_start(), Some(Some(area)));
    let line = d.recorded_edge_layer().unwrap().quads[0].clone();
    let inside = line.rect.x + line.border_width;
    assert!(inside < 200.0 && line.rect.y + line.border_width < 100.0, "{:?}", line.rect);
    d.choose_recording();
    assert!(!d.recording() && d.choosing.is_none(), "the same again stops it");
    assert!(d.recorded_edge_layer().is_none());
    assert_eq!(d.recording_to_start(), None);
}

#[test]
fn a_window_is_followed_held_while_its_away_and_ends_it_by_closing() {
    let (mut d, frame) = recording_window();
    assert!(d.recorded_edge_layer().is_none());
    let (scale, first) = (d.pixel_scale, part(&mut d));
    assert_eq!((first.x, first.y), ((100.0 * scale) as u32, (80.0 * scale) as u32));
    d.scene.apply(SceneOp::Set { id: frame, props: props(json!({"x": 160.0, "y": 90.0})) });
    let moved = part(&mut d);
    assert_eq!((moved.x, moved.w, moved.h), ((160.0 * scale) as u32, first.w, first.h));
    d.scene.apply(SceneOp::Set { id: frame, props: props(json!({"x": -40.0})) });
    let partly = part(&mut d);
    assert_eq!((partly.x, partly.w), (0, first.w - (40.0 * scale) as u32), "what's on the screen");

    d.scene.apply(SceneOp::Set { id: frame, props: props(json!({"hidden": true})) });
    assert_eq!(d.recorded_part(), Shown::Nothing);
    assert!(d.recording(), "it may come back");
    assert_eq!(d.recording_to_start(), None, "one that hasn't started waits for it");
    d.scene.apply(SceneOp::Set { id: frame, props: props(json!({"hidden": false})) });
    assert_eq!(part(&mut d), partly);

    d.scene.apply(SceneOp::Destroy { id: frame });
    assert_eq!(d.recorded_part(), Shown::Nothing);
    assert!(!d.recording());
    d.recorded(film(), false);
    assert_eq!(kept(&mut d).len(), 1);
}

#[test]
fn the_whole_screen_is_recorded_by_enter_a_click_on_the_desktop_or_its_own_keys() {
    let starts: [&dyn Fn(&mut Desktop); 3] = [
        &|d| {
            d.choose_recording();
            key(d, Key::Enter);
        },
        &|d| {
            d.choose_recording();
            click(d, (640.0, 500.0));
        },
        &|d| press(d, Mods { shift: true, ..RECORD }),
    ];
    for start in starts {
        let mut d = able();
        start(&mut d);
        assert_eq!(d.recording_to_start(), Some(None));
        assert_eq!(d.recorded_part(), Shown::Screen);
    }
}

#[test]
fn the_keys_choose_what_to_record_and_escape_records_nothing() {
    let mut d = able();
    press(&mut d, RECORD);
    assert!(d.choosing.is_some());
    press(&mut d, RECORD);
    assert!(d.choosing.is_none() && !d.recording(), "the same keys again");
    press(&mut d, RECORD);
    key(&mut d, Key::Escape);
    assert!(d.choosing.is_none() && !d.recording());
    d.draw_list();
    assert!(d.take_shots().is_empty());
}
