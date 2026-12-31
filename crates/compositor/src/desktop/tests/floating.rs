//! Floating windows: the assistant shown and hidden by the launch key.

use super::*;
use protocol::scene::ASSISTANT_APP;

fn assistant() -> Option<Sender> {
    Some(Sender::App { app: ASSISTANT_APP.into(), conn: 9 })
}

fn launch_key(d: &mut Desktop) -> Vec<Out> {
    d.input(Input::Key { key: Key::Char(' '), mods: Mods { logo: true, ..Default::default() } }).1
}

/// Open the assistant's floating window with a text field (node 3) in it.
/// Returns its window id, frame and every message sent while opening it.
fn open_assistant(d: &mut Desktop) -> (u64, NodeId, Vec<Out>) {
    let params = json!({"title": "Assistant", "width": 560, "height": 300, "floating": true});
    let mut out = d.call(Call::Request {
        id: 70,
        from: assistant(),
        method: "open_window".into(),
        params,
        stream: true,
    });
    let Some(Out::Part { data, .. }) = out.first() else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    let ops = json!([
        {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12}},
        {"op": "create", "id": 3, "type": "text_field", "props": {"placeholder": "Search"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0}
    ]);
    out.extend(d.call(Call::Request {
        id: 71,
        from: assistant(),
        method: "commit".into(),
        params: json!({"window": window, "ops": ops}),
        stream: false,
    }));
    let frame = d.apps.frame_of(window).unwrap();
    (window, frame, out)
}

fn visibility(out: &[Out]) -> Vec<WindowEvent> {
    out.iter()
        .filter_map(|o| match o {
            Out::Part { data, .. } => serde_json::from_value::<WindowEvent>(data.clone()).ok(),
            _ => None,
        })
        .filter(|e| matches!(e, WindowEvent::Shown | WindowEvent::Hidden))
        .collect()
}

#[test]
fn the_first_launch_key_launches_the_assistant_and_shows_it_as_it_opens() {
    let mut d = desk();
    let out = launch_key(&mut d);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
            if to == "session" && method == "launch" && params["app"] == ASSISTANT_APP)),
        "{out:?}"
    );
    let (_, frame, out) = open_assistant(&mut d);
    assert!(visibility(&out).is_empty(), "shown, not hidden: {out:?}");
    assert!(wm::is_window(&d.scene, frame) || d.scene.is_held(frame));
    // Centred, a fifth of the way down, with no title bar.
    assert_eq!(prop(&d, frame, "x"), json!(359.0), "its border outside the 560 it asked for");
    assert_eq!(prop(&d, frame, "y"), json!(160.0));
    assert_eq!(prop(&d, frame, "title_height"), json!(0));
    // Once its first frame is in, the field has the focus.
    d.reveal(frame);
    let field = d.focus.expect("a field is focused");
    assert_eq!(d.kind(field), Some(NodeKind::TextField));
    assert!(d.scene.is_within(field, frame));
}

#[test]
fn a_floating_window_starts_hidden_and_the_launch_key_shows_and_hides_it() {
    let mut d = desk();
    let other = open(&mut d, 1, widgets());
    let (_, frame, out) = open_assistant(&mut d);
    assert_eq!(visibility(&out), [WindowEvent::Hidden], "an assistant that started on its own waits");
    assert!(!wm::is_window(&d.scene, frame));
    assert!(d.wm.minimized().contains(&frame));
    assert!(!d.wm.restorable(&d.scene, frame), "no top bar entry, no switcher");

    assert_eq!(visibility(&launch_key(&mut d)), [WindowEvent::Shown]);
    assert!(wm::is_window(&d.scene, frame));
    assert_eq!(d.top_window(), Some(frame), "above the others");
    assert!(d.focus.is_some_and(|f| d.scene.is_within(f, frame)), "typing goes to it");

    // The launch key again hides it, as does Escape.
    assert_eq!(visibility(&launch_key(&mut d)), [WindowEvent::Hidden]);
    assert!(!wm::is_window(&d.scene, frame));
    assert!(d.focus.is_none_or(|f| !d.scene.is_within(f, frame)));
    launch_key(&mut d);
    assert_eq!(visibility(&key(&mut d, Key::Escape)), [WindowEvent::Hidden]);

    // So does a press anywhere else, which goes on to what it was on.
    launch_key(&mut d);
    let other_frame = d.apps.frame_of(other).unwrap();
    let r = d.scene.local_rect(other_frame).unwrap();
    let out = click(&mut d, (r.x + 20.0, r.y + r.h - 20.0));
    assert_eq!(visibility(&out), [WindowEvent::Hidden]);
    assert_eq!(d.top_window(), Some(other_frame));
    // A press on it doesn't.
    launch_key(&mut d);
    let field = d.focus.unwrap();
    let at = center(&mut d, field);
    assert!(visibility(&click(&mut d, at)).is_empty());
    assert!(wm::is_window(&d.scene, frame));
}

#[test]
fn escape_clears_its_search_before_it_hides_it() {
    let mut d = desk();
    let (window, _, _) = open_assistant(&mut d);
    launch_key(&mut d);
    let field = d.focus.unwrap();
    d.call(Call::Request {
        id: 72,
        from: assistant(),
        method: "commit".into(),
        params: json!({"window": window, "ops": [{"op": "set", "id": 3, "props": {"search": true}}]}),
        stream: false,
    });
    key(&mut d, Key::Char('m'));
    assert_eq!(d.text_value(field), "m");
    let out = key(&mut d, Key::Escape);
    assert_eq!(d.text_value(field), "");
    assert!(visibility(&out).is_empty(), "still shown");
    assert_eq!(visibility(&key(&mut d, Key::Escape)), [WindowEvent::Hidden]);
}

#[test]
fn the_launch_key_shows_it_on_the_workspace_shown() {
    let mut d = desk();
    let (_, frame, _) = open_assistant(&mut d);
    d.switch_workspace(3);
    launch_key(&mut d);
    assert_eq!(d.workspace, 3, "no switch to where it opened");
    assert_eq!(prop(&d, frame, "workspace"), json!(3));
    assert!(wm::is_window(&d.scene, frame));
}

#[test]
fn only_the_assistant_activates_apps_which_raises_their_window_or_launches_them() {
    let mut d = desk();
    let first = open(&mut d, 1, widgets());
    let _second = open(&mut d, 2, widgets());
    let (_, frame, _) = open_assistant(&mut d);
    launch_key(&mut d);

    let activate = |d: &mut Desktop, from: Option<Sender>, app: &str| {
        d.call(Call::Request {
            id: 80,
            from,
            method: "activate".into(),
            params: json!({"app": app}),
            stream: false,
        })
    };
    let out = activate(&mut d, app(), "org.example.test");
    assert!(
        matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"),
        "{out:?}"
    );

    // A running app's window comes forward (the test app's newest), and the
    // assistant hides.
    d.scene.raise(d.apps.frame_of(first).unwrap());
    let out = activate(&mut d, assistant(), "org.example.test");
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
    assert_eq!(visibility(&out), [WindowEvent::Hidden]);
    assert!(!wm::is_window(&d.scene, frame));
    let top = d.top_window().unwrap();
    assert_eq!(d.apps.app_of_window(d.apps.window_of(top).unwrap()).as_deref(), Some("org.example.test"));

    // One that isn't running is launched.
    launch_key(&mut d);
    let out = activate(&mut d, assistant(), "org.moxon-os.mail");
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
            if to == "session" && method == "launch" && params["app"] == "org.moxon-os.mail")),
        "{out:?}"
    );
    assert!(!wm::is_window(&d.scene, frame));
}
