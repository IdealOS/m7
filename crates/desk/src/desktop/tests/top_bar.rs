//! The top bar, the apps menu and media keys.

use super::*;

#[test]
fn the_apps_menu_ends_with_sleep_and_shut_down() {
    let mut d = desk();
    let out = click(&mut d, (20.0, 15.0));
    answer_apps(&mut d, &out);
    assert_eq!(d.menu.as_ref().unwrap().labels, ["Notes", "Screenshot", "Sleep", "Shut Down"]);
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    let out = key(&mut d, Key::Enter);
    assert!(out.iter().all(locks_the_vault), "launches nothing, and locks the passwords: {out:?}");
    assert!(d.asleep());
    assert!(d.scene.node(MENU).is_none());
}

#[test]
fn a_right_click_on_the_desktop_opens_the_apps_menu_there() {
    let mut d = desk();
    let out = right_click(&mut d, (600.0, 500.0));
    answer_apps(&mut d, &out);
    let m = d.menu.as_ref().expect("the menu is open");
    assert_eq!(m.labels, ["Notes", "Screenshot", "Sleep", "Shut Down"]);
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
fn the_top_bar_says_when_backups_need_looking_at() {
    let mut d = desk();
    let hidden = |d: &Desktop| prop(d, 32, "hidden") == json!(true);
    assert!(hidden(&d));
    d.call(Call::BackupProblem(true));
    assert!(!hidden(&d));
    // A resize puts the bar back together, with the notice still on it.
    d.set_screen(1600.0, 900.0);
    assert!(!hidden(&d));
    let notice = center(&mut d, 32);
    let out = click(&mut d, notice);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
            if to == "session" && method == "open_url" && params["url"] == "settings:backup")),
        "{out:?}"
    );
    d.call(Call::BackupProblem(false));
    assert!(hidden(&d));
}

#[test]
fn the_top_bar_says_when_the_disk_is_nearly_full() {
    let mut d = desk();
    let hidden = |d: &Desktop| prop(d, 34, "hidden") == json!(true);
    assert!(hidden(&d));
    d.call(Call::DiskLow(true));
    assert!(!hidden(&d));
    // Beside the backup notice, not on it.
    d.call(Call::BackupProblem(true));
    let (disk, backup) = (center(&mut d, 34), center(&mut d, 32));
    assert!(disk.0 + 65.0 <= backup.0 - 65.0, "{disk:?} {backup:?}");
    // A resize puts the bar back together, with the notice still on it.
    d.set_screen(1600.0, 900.0);
    assert!(!hidden(&d));
    let notice = center(&mut d, 34);
    let out = click(&mut d, notice);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
            if to == "session" && method == "open_url" && params["url"] == "settings:storage")),
        "{out:?}"
    );
    d.call(Call::DiskLow(false));
    assert!(hidden(&d));
}

#[test]
fn the_battery_shows_only_on_a_device_with_one() {
    let mut d = desk();
    let battery = |percent, state, plugged_in| {
        Call::Battery(Some(crate::battery::shown(&protocol::sysmon::Battery {
            percent,
            state,
            plugged_in,
            secs_left: None,
            watts: None,
            health: None,
            cycles: None,
        })))
    };
    use protocol::sysmon::BatteryState::{Charging, Discharging};
    let hidden = |d: &Desktop| prop(d, 35, "hidden") == json!(true);
    d.call(Call::DiskLow(true));
    d.call(Call::BackupProblem(true));
    assert!(hidden(&d));
    let places = |d: &Desktop| [25, 32, 34].map(|id| prop(d, id, "x").as_f64().unwrap());
    let without = places(&d);
    d.call(battery(78, Discharging, false));
    assert!(!hidden(&d));
    assert_eq!((prop(&d, 35, "label"), prop(&d, 35, "icon")), (json!("78%"), json!("battery-medium")));
    // What's left of it moves over, once.
    let with = places(&d);
    assert!(with.iter().zip(without).all(|(a, b)| b - a == 76.0), "{with:?} {without:?}");
    d.call(battery(9, Charging, true));
    assert_eq!((prop(&d, 35, "icon"), prop(&d, 35, "class")), (json!("battery-charging"), json!("battery")));
    assert_eq!(places(&d), with);
    // A resize puts the bar back together, with the battery still on it.
    let w = d.seat.bounds().0;
    d.set_screen(w + 100.0, 900.0);
    assert!(!hidden(&d));
    assert_eq!(places(&d), with.map(|x| x + 100.0));
    let at = center(&mut d, 35);
    let out = click(&mut d, at);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, params, .. }
            if to == "session" && params.to_string().contains("org.moxon-os.monitor"))),
        "{out:?}"
    );
    d.set_screen(w, 900.0);
    d.call(Call::Battery(None));
    assert!(hidden(&d));
    assert_eq!(places(&d), without, "just as it was");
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

/// Open the Apps menu with Notes, Web, Cards (Games), and Settings and Activity
/// Monitor (System).
fn open_grouped_apps(d: &mut Desktop) {
    let out = click(d, (20.0, 15.0));
    let [Out::Request { token, .. }] = &out[..] else { panic!("{out:?}") };
    let app = |id: &str, name: &str, category: Option<&str>| {
        let mut data = json!({"id": id, "name": name});
        if let Some(c) = category {
            data["category"] = json!(c);
        }
        json!({"id": id, "type": "App", "created": 1, "updated": 1, "data": data})
    };
    let docs = json!({"docs": [
        app("org.moxon-os.web", "Web", None),
        app("org.moxon-os.settings", "Settings", Some("System")),
        app("org.moxon-os.cards", "Cards", Some("Games")),
        app("org.moxon-os.notes", "Notes", None),
        app("org.moxon-os.monitor", "Activity Monitor", Some("System")),
    ]});
    d.call(Call::Reply { token: *token, result: Ok(docs) });
}

fn launched(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { to, method, params, .. } if to == "session" && method == "launch" => {
                params["app"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn apps_with_a_category_are_in_its_submenu() {
    let mut d = desk();
    open_grouped_apps(&mut d);
    let m = d.menu.as_ref().expect("open");
    assert_eq!(
        m.labels,
        ["Games", "System", "Notes", "Web", "Screenshot", "Sleep", "Shut Down"],
        "submenus first, by name"
    );
    assert!(m.sub.is_none());
    // Right opens the highlighted item's submenu, and the keys move in it.
    key(&mut d, Key::Down);
    key(&mut d, Key::Right);
    let s = d.menu.as_ref().unwrap().sub.as_ref().expect("the System submenu");
    assert_eq!(s.labels, ["Activity Monitor", "Settings"]);
    assert!(d.scene.node(SUBMENU).is_some());
    key(&mut d, Key::Down);
    assert_eq!(launched(&key(&mut d, Key::Enter)), ["org.moxon-os.settings"]);
    assert!(d.scene.node(MENU).is_none() && d.scene.node(SUBMENU).is_none(), "both close");
}

#[test]
fn left_closes_a_submenu_and_the_keys_go_back_to_its_menu() {
    let mut d = desk();
    open_grouped_apps(&mut d);
    key(&mut d, Key::Enter);
    assert!(d.menu.as_ref().unwrap().sub.is_some(), "Enter opens a submenu too");
    assert!(d.menu.as_ref().is_some(), "and chooses nothing");
    key(&mut d, Key::Left);
    assert!(d.menu.as_ref().unwrap().sub.is_none());
    assert!(d.scene.node(SUBMENU).is_none());
    key(&mut d, Key::Down);
    key(&mut d, Key::Down);
    assert_eq!(launched(&key(&mut d, Key::Enter)), ["org.moxon-os.notes"]);
}

#[test]
fn hovering_an_item_opens_its_submenu_and_a_click_there_launches() {
    let mut d = desk();
    open_grouped_apps(&mut d);
    let m = d.menu.as_ref().unwrap().rect;
    let item = |r: Rect, i: usize| (r.x + 20.0, r.y + 4.0 + i as f32 * ROW + ROW / 2.0);
    move_to(&mut d, item(m, 0));
    let s = d.menu.as_ref().unwrap().sub.as_ref().expect("Games opens on hover");
    assert_eq!(s.labels, ["Cards"]);
    assert!(s.rect.x >= m.x + m.w - 8.0, "beside the menu");
    assert_eq!(s.rect.y, m.y, "level with its item");
    // Over a plain item, it closes; over another submenu's item, that one opens.
    move_to(&mut d, item(m, 3));
    assert!(d.menu.as_ref().unwrap().sub.is_none());
    move_to(&mut d, item(m, 1));
    let s = d.menu.as_ref().unwrap().sub.as_ref().expect("System").rect;
    assert!(
        click(&mut d, item(s, 1))
            .iter()
            .any(|o| launched(std::slice::from_ref(o)) == ["org.moxon-os.settings"])
    );
    assert!(d.menu.is_none());
}

#[test]
fn a_click_on_a_submenu_item_opens_it_without_choosing() {
    let mut d = desk();
    open_grouped_apps(&mut d);
    let m = d.menu.as_ref().unwrap().rect;
    let out = click(&mut d, (m.x + 20.0, m.y + 4.0 + ROW / 2.0));
    assert!(launched(&out).is_empty());
    assert_eq!(
        d.menu.as_ref().unwrap().sub.as_ref().map(|s| s.labels.clone()),
        Some(vec!["Cards".to_owned()])
    );
    // A click elsewhere closes both.
    click(&mut d, (900.0, 600.0));
    assert!(d.menu.is_none() && d.scene.node(SUBMENU).is_none());
}
