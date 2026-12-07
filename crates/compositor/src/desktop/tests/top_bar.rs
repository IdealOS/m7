//! The top bar, the apps menu and media keys.

use super::*;

#[test]
fn the_apps_menu_ends_with_sleep_and_shut_down() {
    let mut d = desk();
    let out = click(&mut d, (20.0, 15.0));
    answer_apps(&mut d, &out);
    assert_eq!(d.menu.as_ref().unwrap().labels, ["Notes", "Sleep", "Shut Down"]);
    key(&mut d, Key::Down);
    let out = key(&mut d, Key::Enter);
    assert!(out.is_empty(), "launches nothing: {out:?}");
    assert!(d.asleep());
    assert!(d.scene.node(MENU).is_none());
}

#[test]
fn a_right_click_on_the_desktop_opens_the_apps_menu_there() {
    let mut d = desk();
    let out = right_click(&mut d, (600.0, 500.0));
    answer_apps(&mut d, &out);
    let m = d.menu.as_ref().expect("the menu is open");
    assert_eq!(m.labels, ["Notes", "Sleep", "Shut Down"]);
    assert_eq!((m.rect.x, m.rect.y), (600.0, 500.0), "at the pointer");
    let out = key(&mut d, Key::Enter);
    assert!(
        out.iter()
            .any(|o| matches!(o, Out::Request { to, method, .. } if to == "session" && method == "launch")),
        "{out:?}"
    );
    // Not on the top bar.
    assert!(right_click(&mut d, (600.0, 10.0)).is_empty());
}

#[test]
fn media_keys_go_to_audiod_wherever_the_focus_is() {
    use crate::input::MediaKey;
    let mut d = desk();
    let window = open(&mut d, 1, widgets());
    let field = global(&d, window, 7);
    let at = center(&mut d, field);
    click(&mut d, at);
    assert_eq!(d.focus, Some(field), "a text field has the focus");
    let out = d.input(Input::Media(MediaKey::PlayPause)).1;
    assert_eq!(audio_requests(&out), [("toggle".to_owned(), json!({}))]);
    assert!(events(&out).is_empty(), "the app hears nothing of it");
    // The volume keys step from the volume audiod last reported.
    assert!(audio_requests(&d.input(Input::Media(MediaKey::VolumeUp)).1).is_empty(), "no status yet");
    d.call(audio_status("playing", 0.5));
    let out = d.input(Input::Media(MediaKey::VolumeUp)).1;
    assert_eq!(audio_requests(&out), [("volume".to_owned(), json!({"volume": 0.55}))]);
}

#[test]
fn media_keys_work_while_a_prompt_asks() {
    use crate::input::MediaKey;
    let mut d = desk();
    d.prompts.push_back(Ask::Perm {
        id: 9,
        params: serde_json::from_value(json!({"app": "x", "name": "X", "asks": ["a"]})).unwrap(),
    });
    let out = d.input(Input::Media(MediaKey::Next)).1;
    assert_eq!(audio_requests(&out), [("next".to_owned(), json!({}))]);
    assert_eq!(d.prompts.len(), 1, "the prompt is still waiting for its answer");
}

#[test]
fn the_top_bar_follows_audiod_and_controls_it() {
    let mut d = desk();
    let hidden = |d: &Desktop| prop(d, 22, "hidden") == json!(true);
    assert!(hidden(&d), "nothing playing: no control");
    d.call(audio_status("playing", 1.0));
    assert!(!hidden(&d));
    assert_eq!(prop(&d, 24, "text"), "Shadowboxer — Fiona Apple");
    assert_eq!(prop(&d, 22, "icon"), "pause");
    let play = center(&mut d, 22);
    assert_eq!(audio_requests(&click(&mut d, play)), [("toggle".to_owned(), json!({}))]);
    let next = center(&mut d, 23);
    assert_eq!(audio_requests(&click(&mut d, next)), [("next".to_owned(), json!({}))]);
    d.call(audio_status("paused", 1.0));
    assert_eq!(prop(&d, 22, "icon"), "play");
    // A resize puts the bar back together, with what's playing still on it.
    d.set_screen(1024.0, 768.0);
    assert!(!hidden(&d));
    // audiod went away: the control goes with it.
    d.call(Call::Audio(None));
    assert!(hidden(&d));
    assert!(audio_requests(&click(&mut d, play)).is_empty());
}

#[test]
fn clicking_whats_playing_shows_music() {
    let mut d = desk();
    d.call(audio_status("playing", 1.0));
    let title = center(&mut d, 24);
    // Not running: session starts it.
    let out = click(&mut d, title);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
            if to == "session" && method == "launch" && params["app"] == media::MUSIC_APP)),
        "{out:?}"
    );
    // Running on another workspace: that workspace, with its window on top.
    let music = Some(Sender::App { app: media::MUSIC_APP.into(), conn: 4 });
    let out = d.call(Call::Request {
        id: 50,
        from: music,
        method: "open_window".into(),
        params: json!({"title": "Music", "width": 400, "height": 300}),
        stream: true,
    });
    assert!(matches!(&out[..], [Out::Part { .. }]), "{out:?}");
    let frame = d.apps.frame_of_app(media::MUSIC_APP).unwrap();
    d.set(frame, json!({"workspace": 3}));
    d.switch_workspace(1);
    open(&mut d, 1, widgets()); // another app's window above it
    let out = click(&mut d, title);
    assert!(!out.iter().any(|o| matches!(o, Out::Request { to, .. } if to == "session")), "not restarted");
    assert_eq!(d.workspace, 3);
    assert_eq!(d.top_window(), Some(frame));
}

// --- The layout inspector ------------------------------------------------------
