//! Another computer's mouse and keyboard.

use super::*;

fn computers() -> Option<Sender> {
    Some(Sender::Service("computers".into()))
}

fn start(d: &mut Desktop, id: u64) -> Vec<Out> {
    d.call(share_call(id, computers(), "control_start", true))
}

fn send(d: &mut Desktop, control: u64, events: Value) -> Vec<Out> {
    d.call(Call::Request {
        id: 99,
        from: computers(),
        method: "control_input".into(),
        params: json!({"control": control, "events": events}),
        stream: false,
    })
}

/// The answer to [`send`], and what went out before it.
fn state(out: &[Out]) -> (Value, &[Out]) {
    match out.split_last() {
        Some((Out::Respond { id: 99, result: Ok(v) }, sent)) => (v.clone(), sent),
        _ => panic!("{out:?}"),
    }
}

fn indicator(d: &Desktop) -> Option<Value> {
    let n = d.scene.node(shell::SHARING)?;
    (n.props.get("hidden") != Some(&json!(true))).then(|| n.props["label"].clone())
}

#[test]
fn a_paired_computers_input_reaches_apps_as_a_mouse_plugged_in_does() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    assert_eq!(indicator(&d), None);
    let out = start(&mut d, 5);
    assert!(
        matches!(&out[..], [Out::Part { id: 5, data }] if data["control"] == 5 && data["prompt"] == false)
    );
    assert_eq!(indicator(&d), Some(json!("● Controlled")));

    let button = global(&d, w, 3);
    let (x, y) = center(&mut d, button);
    let out = send(
        &mut d,
        5,
        json!([
            {"kind": "move", "x": x - 10.0, "y": y},
            {"kind": "motion", "dx": 10, "dy": 0},
            {"kind": "button", "button": "primary", "pressed": true},
            {"kind": "button", "button": "primary", "pressed": false},
        ]),
    );
    let (now, sent) = state(&out);
    assert_eq!((now["x"].as_f64(), now["y"].as_f64()), (Some(f64::from(x)), Some(f64::from(y))));
    let mut real = desk();
    let rw = open(&mut real, 7, widgets());
    let rb = global(&real, rw, 3);
    let at = center(&mut real, rb);
    assert_eq!(sent, &click(&mut real, at)[..]);
    assert!(!sent.is_empty());

    // It ends when the connection does.
    d.call(Call::Cancel { id: 5 });
    assert_eq!(indicator(&d), None);
    assert!(refused(&send(&mut d, 5, json!([])), 99).contains("isn't in control"));
}

#[test]
fn only_the_computers_service_may_control() {
    let mut d = desk();
    for (id, from) in [(1, app()), (2, Some(Sender::Conn(9))), (3, Some(Sender::Service("web".into())))] {
        let out = d.call(share_call(id, from, "control_start", true));
        assert!(refused(&out, id).contains("only the computers service"));
    }
    assert_eq!(indicator(&d), None);
    // One at a time: the newer takes over, and the older is told.
    start(&mut d, 5);
    let out = start(&mut d, 6);
    assert_eq!(out[0], Out::Respond { id: 5, result: Ok(Value::Null) });
    refused(&send(&mut d, 5, json!([])), 99);
    state(&send(&mut d, 6, json!([])));
}

#[test]
fn what_it_held_is_let_go_when_it_ends() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let button = global(&d, w, 3);
    let (x, y) = center(&mut d, button);
    start(&mut d, 5);
    let held = json!([
        {"kind": "mods", "shift": true},
        {"kind": "key", "key": "a", "pressed": true},
        {"kind": "move", "x": x, "y": y},
        {"kind": "button", "button": "primary", "pressed": true},
    ]);
    state(&send(&mut d, 5, held));
    assert!(d.seat.mods().shift);
    let c = d.control.as_ref().unwrap();
    assert_eq!((c.held(), d.controlled()), ((1, true), true));
    let out = d.call(Call::Cancel { id: 5 });
    assert!(!d.seat.mods().shift);
    // The release reached the app, so a click ended as it began.
    let mut real = desk();
    let rw = open(&mut real, 7, widgets());
    let rb = global(&real, rw, 3);
    let at = center(&mut real, rb);
    press_at(&mut real, at);
    assert_eq!(out, real.input(Input::Button { pressed: false }).1);
}

#[test]
fn it_never_answers_a_prompt() {
    let mut d = desk();
    start(&mut d, 5);
    assert!(d.call(prompt_call(2, perm())).is_empty(), "waits for the person");
    let mid = |r: Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let (x, y) = mid(d.shown_prompt.unwrap().allow);
    let out = send(
        &mut d,
        5,
        json!([
            {"kind": "key", "key": "tab", "pressed": true},
            {"kind": "key", "key": "tab", "pressed": false},
            {"kind": "key", "key": "enter", "pressed": true},
            {"kind": "move", "x": x, "y": y},
            {"kind": "button", "button": "primary", "pressed": true},
            {"kind": "button", "button": "primary", "pressed": false},
        ]),
    );
    let (now, sent) = state(&out);
    assert_eq!((now["prompt"].clone(), sent.len()), (json!(true), 0));
    assert!(d.scene.node(prompt::PROMPT).is_some(), "still asking");
}

#[test]
fn pressing_the_top_bar_ends_it() {
    let mut d = desk();
    start(&mut d, 5);
    let at = center(&mut d, shell::SHARING);
    let out = click(&mut d, at);
    assert!(out.contains(&Out::Respond { id: 5, result: Ok(Value::Null) }), "{out:?}");
    assert_eq!(indicator(&d), None);
}

#[test]
fn a_bad_event_leaves_the_others_undone() {
    let mut d = desk();
    start(&mut d, 5);
    let before = d.seat.cursor();
    let bad = json!([{"kind": "motion", "dx": 5, "dy": 5}, {"kind": "key", "key": "hyper", "pressed": true}]);
    let out = send(&mut d, 5, bad);
    assert!(
        matches!(&out[..], [Out::Respond { id: 99, result: Err(e) }] if e.message.contains("hyper")),
        "{out:?}"
    );
    assert_eq!(d.seat.cursor(), before);
}

#[test]
fn it_can_end_its_own_control_from_the_top_bar() {
    let mut d = desk();
    start(&mut d, 5);
    let (x, y) = center(&mut d, shell::SHARING);
    let click = json!([
        {"kind": "move", "x": x, "y": y},
        {"kind": "button", "button": "primary", "pressed": true},
        {"kind": "button", "button": "primary", "pressed": false},
        {"kind": "motion", "dx": 0, "dy": 300},
    ]);
    let out = send(&mut d, 5, click);
    let (now, sent) = state(&out);
    assert!(sent.contains(&Out::Respond { id: 5, result: Ok(Value::Null) }), "{sent:?}");
    assert_eq!((now["control"].clone(), indicator(&d)), (json!(0), None));
    assert_eq!(d.seat.cursor(), (x, y), "what came after is for nobody");
    // The next click here works as ever.
    let w = open(&mut d, 7, widgets());
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    assert!(!crate::desktop::tests::click(&mut d, at).is_empty());
}

#[test]
fn a_strip_marks_the_edge_that_leads_back() {
    let mut d = desk();
    let (w, h) = d.seat.bounds();
    let strip = |d: &mut Desktop| {
        d.relayout();
        d.scene.screen_rects().get(&shell::WAY_BACK).map(|r| (r.0.x, r.0.y, r.0.w, r.0.h))
    };
    let t = shell::WAY_BACK_W;
    let edges = [
        ((0.0, h / 2.0), (0.0, 0.0, t, h)),
        ((w - 1.0, h / 2.0), (w - t, 0.0, t, h)),
        ((w / 2.0, 0.0), (0.0, 0.0, w, t)),
        ((w / 2.0, h - 1.0), (0.0, h - t, w, t)),
    ];
    for (id, ((x, y), at)) in (5..).zip(edges) {
        start(&mut d, id);
        assert_eq!(strip(&mut d), None, "it hasn't come yet");
        state(&send(&mut d, id, json!([{"kind": "move", "x": x, "y": y}])));
        assert_eq!(strip(&mut d), Some(at));
        state(&send(&mut d, id, json!([{"kind": "motion", "dx": 30, "dy": 30}])));
        assert_eq!(strip(&mut d), Some(at), "it stays where it is");
        d.call(Call::Cancel { id });
        assert_eq!(strip(&mut d), None);
    }
}

#[test]
fn the_pointer_is_gone_once_its_computer_has_it_back() {
    use crate::cursor::Shape;
    let mut d = desk();
    // A computer that only asks whether it may control this one takes no pointer away.
    start(&mut d, 5);
    d.call(Call::Cancel { id: 5 });
    assert_eq!(d.cursor_shape(), Shape::Arrow);

    let there = json!([{"kind": "move", "x": 0, "y": 300}, {"kind": "motion", "dx": 50, "dy": 0}]);
    start(&mut d, 6);
    state(&send(&mut d, 6, there.clone()));
    assert_eq!(d.cursor_shape(), Shape::Arrow);
    d.call(Call::Cancel { id: 6 });
    assert_eq!(d.cursor_shape(), Shape::Away);
    // Typing here isn't pointing.
    d.input(Input::Modifiers(crate::input::Mods::default()));
    assert_eq!(d.cursor_shape(), Shape::Away);
    d.input(Input::Motion { dx: 1.0, dy: 0.0 });
    assert_eq!(d.cursor_shape(), Shape::Arrow);

    // Or that computer comes again.
    start(&mut d, 7);
    state(&send(&mut d, 7, there.clone()));
    d.call(Call::Cancel { id: 7 });
    start(&mut d, 8);
    state(&send(&mut d, 8, there));
    assert_eq!(d.cursor_shape(), Shape::Arrow);
}

#[test]
fn a_call_is_named_by_its_method_or_its_kind() {
    assert_eq!(request(1, "commit", json!({}), false).name(), "commit");
    assert_eq!(Call::Cancel { id: 1 }.name(), "Cancel");
    assert_eq!(Call::Theme { dark: true }.name(), "Theme");
    assert_eq!(Call::BackupProblem(true).name(), "BackupProblem");
    assert_eq!(Call::Audio(None).name(), "Audio");
}
