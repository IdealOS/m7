//! Windows going back where they were after a restart.

use super::*;
use protocol::session::{WindowLayout, WindowPlace};

const READER: &str = "org.example.reader";
const MUSIC: &str = "org.example.music";

/// App `app` opens a window for request `id`: its frame, and what went out.
fn opens(d: &mut Desktop, id: u64, app: &str) -> (NodeId, Vec<Out>) {
    let from = Some(Sender::App { app: app.into(), conn: id });
    let params = json!({"title": app, "width": 400, "height": 300});
    let out = d.call(Call::Request { id, from, method: "open_window".into(), params, stream: true });
    let window = d.apps.windows().max().unwrap();
    (d.apps.frame_of(window).unwrap(), out)
}

fn place(app: &str, nth: u32, x: f32, y: f32) -> WindowPlace {
    WindowPlace {
        app: app.into(),
        nth,
        x,
        y,
        width: 500,
        height: 250,
        workspace: 1,
        maximized: false,
        minimized: false,
        state: None,
    }
}

/// App `app` keeps `state` with window `window`.
fn keep(d: &mut Desktop, app: &str, window: u64, state: Value) -> Result<Value, String> {
    let from = Some(Sender::App { app: app.into(), conn: 1 });
    let params = json!({"window": window, "state": state});
    let out = d.call(Call::Request { id: 90, from, method: "keep_window".into(), params, stream: false });
    match &out[..] {
        [Out::Respond { result, .. }] => result.clone().map_err(|e| e.message),
        out => panic!("{out:?}"),
    }
}

fn restarted(windows: Vec<WindowPlace>) -> Desktop {
    let mut d = desk();
    d.call(Call::SavedWindows { layout: WindowLayout { workspace: 1, windows } });
    d
}

/// The layout reported at `now`, if one is.
fn report(d: &mut Desktop, now: Instant) -> Option<WindowLayout> {
    d.tick(now);
    d.take_outs().into_iter().find_map(|o| match o {
        Out::Request { to, method, params, .. } if to == "session" && method == "windows" => {
            Some(serde_json::from_value(params).unwrap())
        }
        _ => None,
    })
}

#[test]
fn windows_open_where_they_were_in_the_order_they_were() {
    let mut d = restarted(vec![place(READER, 0, 100.0, 200.0), place(MUSIC, 0, 300.0, 90.0)]);
    // The one that was on top opens first, then one that's new.
    let (music, _) = opens(&mut d, 1, MUSIC);
    let (other, _) = opens(&mut d, 2, "org.example.other");
    let (reader, out) = opens(&mut d, 3, READER);
    let r = d.scene.local_rect(reader).unwrap();
    assert_eq!((r.x, r.y), (100.0, 200.0));
    let opened = out.iter().find_map(|o| match o {
        Out::Part { data, .. } => Some((data["width"].clone(), data["height"].clone())),
        _ => None,
    });
    assert_eq!(opened, Some((json!(500), json!(250))), "the app is told the size it had");
    let order: Vec<NodeId> =
        d.scene.top_level().iter().copied().filter(|&f| d.apps.window_of(f).is_some()).collect();
    assert_eq!(order, [reader, music, other]);
    // A second window, that it didn't have, goes where new ones do.
    let (second, _) = opens(&mut d, 4, READER);
    assert_eq!(d.scene.top_level().iter().rev().find(|&&f| d.apps.window_of(f).is_some()), Some(&second));
}

#[test]
fn maximized_minimized_and_on_another_workspace() {
    let maximized = WindowPlace { maximized: true, ..place(READER, 0, 100.0, 200.0) };
    let minimized = WindowPlace { minimized: true, ..place(READER, 1, 150.0, 210.0) };
    let away = WindowPlace { workspace: 2, ..place(MUSIC, 0, 300.0, 90.0) };
    let saved = vec![maximized.clone(), minimized.clone(), away.clone()];
    let mut d = restarted(saved.clone());
    let (big, _) = opens(&mut d, 1, READER);
    let (small, _) = opens(&mut d, 2, READER);
    let (far, _) = opens(&mut d, 3, MUSIC);
    assert_eq!(d.scene.local_rect(big).unwrap().w, 1280.0);
    assert!(d.wm.is_minimized(small) && !wm::is_window(&d.scene, small));
    assert!(!wm::is_window(&d.scene, far), "not on this workspace");
    assert_eq!(report(&mut d, Instant::now()).unwrap().windows, saved, "reported as they were");
    d.switch_workspace(2);
    assert!(wm::is_window(&d.scene, far));
    d.restore(small);
    assert_eq!(d.workspace, 1, "it's there");
    let r = d.scene.local_rect(small).unwrap();
    assert_eq!((r.x, r.y), (150.0, 210.0));
}

#[test]
fn a_smaller_screen_keeps_title_bars_in_reach() {
    let mut d = restarted(vec![place(READER, 0, 3000.0, 1900.0), place(MUSIC, 0, -900.0, -50.0)]);
    let (reader, _) = opens(&mut d, 1, READER);
    let (music, _) = opens(&mut d, 2, MUSIC);
    let r = d.scene.local_rect(reader).unwrap();
    assert!(r.x < 1280.0 && r.y < 800.0, "{r:?}");
    let r = d.scene.local_rect(music).unwrap();
    assert!(r.x + r.w > 0.0 && r.y >= BAR_HEIGHT, "{r:?}");
}

#[test]
fn reports_changes_once_a_second_and_only_after_hearing_what_was_open() {
    let t = Instant::now();
    let mut d = desk();
    opens(&mut d, 1, READER);
    assert_eq!(report(&mut d, t), None, "it would overwrite what session has");
    d.call(Call::SavedWindows { layout: WindowLayout::default() });
    let first = report(&mut d, t).unwrap();
    assert_eq!(first.windows.len(), 1);
    assert_eq!(report(&mut d, t + Duration::from_secs(2)), None, "nothing changed");
    let t = t + Duration::from_secs(2);
    let window = d.apps.windows().next().unwrap();
    d.place_window(window, 40.0, 60.0, 420, 320);
    assert_eq!(report(&mut d, t + Duration::from_millis(100)), None, "too soon");
    assert!(d.next_wake(t + Duration::from_millis(100)) <= t + Duration::from_secs(1), "but it wakes for it");
    let now = report(&mut d, t + Duration::from_secs(1)).unwrap();
    assert_eq!((now.windows[0].x, now.windows[0].width), (40.0, 420));
    // A tool's window isn't an app's to start again.
    let from = Some(Sender::Conn(9));
    d.call(Call::Request {
        id: 5,
        from,
        method: "open_window".into(),
        params: json!({"title": "T"}),
        stream: true,
    });
    assert_eq!(report(&mut d, t + Duration::from_secs(3)), None);
}

#[test]
fn what_a_window_shows_is_kept_with_its_place() {
    let t = Instant::now();
    let mut d = restarted(vec![WindowPlace { state: Some("old".into()), ..place(READER, 0, 100.0, 200.0) }]);
    let (frame, _) = opens(&mut d, 1, READER);
    let window = d.apps.window_of(frame).unwrap();
    let state = |l: Option<WindowLayout>| l.unwrap().windows[0].state.clone();
    assert_eq!(state(report(&mut d, t)).as_deref(), Some("old"), "until the app says");
    keep(&mut d, READER, window, json!("new")).unwrap();
    assert_eq!(state(report(&mut d, t + Duration::from_secs(1))).as_deref(), Some("new"));
    assert!(keep(&mut d, MUSIC, window, json!("mine")).is_err(), "another app's window");
    // Too much: what it kept is out of date, so that goes too.
    let long = "x".repeat(protocol::scene::MAX_KEPT + 1);
    assert!(keep(&mut d, READER, window, json!(long)).is_err());
    assert_eq!(state(report(&mut d, t + Duration::from_secs(2))), None);
}

#[test]
fn places_left_over_are_kept_until_the_app_quits() {
    let t = Instant::now();
    let mut d = restarted(vec![place(READER, 0, 1.0, 50.0), place(READER, 1, 2.0, 60.0)]);
    assert_eq!(report(&mut d, t).unwrap().windows.len(), 2, "still on their way");
    opens(&mut d, 1, READER);
    d.call(Call::Cancel { id: 1 });
    assert!(report(&mut d, t + Duration::from_secs(1)).unwrap().windows.is_empty(), "quit: gone for good");
}
