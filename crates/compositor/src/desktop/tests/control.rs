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
