//! Closing windows and quitting apps: the app's answer, and its time running out.

use super::*;

const CMD: Mods = Mods { ctrl: false, alt: false, shift: false, logo: true };

fn press(d: &mut Desktop, c: char) -> Vec<Out> {
    d.input(Input::Key { key: Key::Char(c), mods: CMD }).1
}

/// The requests asked to close their windows, and whether to quit.
fn asked(out: &[Out]) -> Vec<(u64, bool)> {
    let mut asked: Vec<_> = out
        .iter()
        .filter_map(|o| match o {
            Out::Part { id, data } => match serde_json::from_value(data.clone()) {
                Ok(WindowEvent::Close { quit }) => Some((*id, quit)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    asked.sort();
    asked
}

fn answer(d: &mut Desktop, window: u64, answer: &str) -> Vec<Out> {
    d.call(request(90, "answer_close", json!({"window": window, "answer": answer}), false))
}

/// What's sent once every app has run out of time.
fn run_out(d: &mut Desktop) -> Vec<Out> {
    d.close_overdue(Instant::now() + d.close_grace);
    d.drain()
}

/// The apps session is told to stop.
fn stopped(out: &[Out]) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { to, method, params, .. } if to == "session" && method == "stop" => {
                Some(params["app"].clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_keys_and_the_close_button_ask_the_app() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    d.relayout();
    let button = d.scene.screen_rects()[&d.apps.frame_buttons(w)[0]].0;
    let out = click(&mut d, (button.x + button.w / 2.0, button.y + button.h / 2.0));
    assert_eq!(asked(&out), [(7, false)]);
    assert!(d.next_wake(Instant::now()) <= Instant::now() + d.close_grace);
    assert_eq!(asked(&press(&mut d, 'w')), [], "asked already");
    // It closes it.
    d.call(Call::Cancel { id: 7 });
    assert_eq!(d.apps.frame_of(w), None);
    assert!(run_out(&mut d).is_empty(), "and that's the end of it");

    open(&mut d, 8, json!([]));
    assert_eq!(asked(&press(&mut d, 'w')), [(8, false)]);
}

#[test]
fn an_app_that_doesnt_answer_has_its_window_closed_and_is_ended() {
    let mut d = desk();
    let (one, two) = (open(&mut d, 7, json!([])), open(&mut d, 8, json!([])));
    press(&mut d, 'w');
    d.close_overdue(Instant::now());
    assert!(d.apps.frame_of(two).is_some(), "it still has time");
    let out = run_out(&mut d);
    assert!(out.iter().any(|o| matches!(o, Out::Respond { id: 8, result: Ok(Value::Null) })), "{out:?}");
    assert_eq!(d.apps.frame_of(two), None);
    assert!(stopped(&out).is_empty(), "it has another window");
    press(&mut d, 'w');
    let out = run_out(&mut d);
    assert_eq!(d.apps.frame_of(one), None);
    assert_eq!(stopped(&out).len(), 1, "that was its last");
}

#[test]
fn an_app_that_holds_on_or_refuses_keeps_its_window() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    for said in ["holding", "refuse"] {
        assert_eq!(asked(&press(&mut d, 'w')), [(7, false)], "asked again, once it has answered");
        let out = answer(&mut d, w, said);
        assert!(matches!(out[..], [Out::Respond { result: Ok(_), .. }]), "{out:?}");
        assert!(run_out(&mut d).is_empty());
        assert!(d.apps.frame_of(w).is_some());
    }
}

#[test]
fn quitting_asks_every_window_and_shows_the_one_that_holds_on() {
    let mut d = desk();
    let (one, two) = (open(&mut d, 7, json!([])), open(&mut d, 8, json!([])));
    d.minimize(d.apps.frame_of(one).unwrap());
    assert_eq!(asked(&press(&mut d, 'q')), [(7, true), (8, true)]);
    answer(&mut d, one, "holding");
    assert_eq!(d.top_window(), d.apps.frame_of(one), "what it asks can be seen");
    let out = run_out(&mut d);
    assert_eq!(d.apps.frame_of(two), None);
    assert!(d.apps.frame_of(one).is_some());
    assert!(stopped(&out).is_empty(), "an app that's holding on isn't ended");

    // One that says nothing at all is ended, once.
    open(&mut d, 9, json!([]));
    press(&mut d, 'q');
    assert_eq!(stopped(&run_out(&mut d)).len(), 1);
    assert!(d.apps.is_empty());
}

#[test]
fn only_a_windows_own_app_answers_for_it() {
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    press(&mut d, 'w');
    let params = json!({"window": w, "answer": "refuse"});
    let from = Some(Sender::App { app: "org.example.other".into(), conn: 99 });
    let out = d.call(Call::Request { id: 91, from, method: "answer_close".into(), params, stream: false });
    assert!(matches!(out[..], [Out::Respond { result: Err(_), .. }]), "{out:?}");
    run_out(&mut d);
    assert_eq!(d.apps.frame_of(w), None);
}

#[test]
fn the_grace_setting_is_kept_within_reason() {
    let ms = |v: Value| close_grace_from(Some(&v)).as_millis();
    assert_eq!(close_grace_from(None).as_millis(), 1000);
    assert_eq!((ms(json!(2500)), ms(json!(0)), ms(json!(1e12)), ms(json!("x"))), (2500, 100, 60_000, 1000));
}

/// Ask for `events` as a script does.
fn script(d: &mut Desktop, id: u64, events: Value) -> Vec<Out> {
    d.allow_injected_input(true);
    let params = json!({"events": events});
    d.call(Call::Request {
        id,
        from: Some(Sender::Conn(9)),
        method: "inspect_input".into(),
        params,
        stream: false,
    })
}

/// What request `id` was answered.
fn answered(out: &[Out], id: u64) -> Option<Value> {
    out.iter().find_map(|o| match o {
        Out::Respond { id: i, result: Ok(v) } if *i == id => Some(v.clone()),
        _ => None,
    })
}

#[test]
fn a_script_hears_who_did_an_action() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_field", "props": {"w": 200, "value": "hi"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "set", "id": 1, "props": {"actions": [{"id": "mail.archive"}, {"id": "print", "enabled": false}]}},
    ]);
    let w = open(&mut d, 7, ops);
    open(&mut d, 8, json!([]));
    let all = json!([
        {"kind": "action", "action": "mail.archive"},
        {"kind": "action", "action": "mail.archive", "window": w},
        {"kind": "action", "action": "print"},
        {"kind": "action", "action": "next-window", "window": 12345},
        {"kind": "action", "action": "center-window"},
    ]);
    let out = script(&mut d, 60, all);
    let by: Vec<Value> =
        answered(&out, 60).unwrap()["actions"].as_array().unwrap().iter().map(|a| a["by"].clone()).collect();
    assert_eq!(by, ["none", "app", "none", "none", "system"], "the second in the window it names");
    let field = global(&d, w, 2);
    d.set_focus(Some(field));
    let out = script(&mut d, 61, json!([{"kind": "action", "action": "select-all"}]));
    let done = json!({"applied": 1, "actions": [{"action": "select-all", "by": "widget"}]});
    assert_eq!(answered(&out, 61), Some(done));
    let out = script(&mut d, 62, json!([{"kind": "action", "action": "selectall"}]));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "bad_request"), "{out:?}");
}

#[test]
fn a_script_hears_how_a_close_ended() {
    let close = |action: &str| json!([{"kind": "action", "action": action}]);
    let how = |out: &[Out], id| answered(out, id).map(|v| v["actions"][0]["close"].clone());
    let mut d = desk();
    let w = open(&mut d, 7, json!([]));
    for said in ["holding", "refuse"] {
        let out = script(&mut d, 60, close("close-window"));
        assert_eq!(asked(&out), [(7, false)]);
        assert_eq!(how(&out, 60), None, "not until the app has answered");
        assert_eq!(how(&answer(&mut d, w, said), 60), Some(json!(said)));
    }
    script(&mut d, 61, close("close-window"));
    assert_eq!(how(&d.call(Call::Cancel { id: 7 }), 61), Some(json!("done")));
    open(&mut d, 8, json!([]));
    script(&mut d, 62, close("close-window"));
    assert_eq!(how(&run_out(&mut d), 62), Some(json!("timeout")));
    assert_eq!(how(&script(&mut d, 63, close("close-window")), 63), Some(Value::Null), "no window left");

    // Quitting ends when every window has settled, as the one that held out longest did.
    let one = open(&mut d, 9, json!([]));
    open(&mut d, 10, json!([]));
    script(&mut d, 64, close("quit-app"));
    assert_eq!(how(&answer(&mut d, one, "refuse"), 64), None);
    assert_eq!(how(&d.call(Call::Cancel { id: 10 }), 64), Some(json!("refuse")));
}

/// `raise_window` brings one of the asking app's windows forward while one of
/// its windows is on top, or just after the user pressed a key or clicked;
/// otherwise it says it didn't. Another app's window isn't the asker's to raise.
#[test]
fn an_app_raises_its_own_window_only_when_the_user_is_with_it() {
    let mut d = desk();
    let first = open(&mut d, 7, json!([]));
    let second = open(&mut d, 8, json!([]));
    let raise = |d: &mut Desktop, window: u64, from: Option<Sender>| {
        let call = Call::Request {
            id: 95,
            from,
            method: "raise_window".into(),
            params: json!({"window": window}),
            stream: false,
        };
        match &d.call(call)[..] {
            [Out::Respond { result: Ok(v), .. }] => Ok(v["raised"].as_bool().unwrap()),
            [Out::Respond { result: Err(e), .. }] => Err(e.message.clone()),
            out => panic!("{out:?}"),
        }
    };
    let top = |d: &Desktop| d.top_window();
    // Its own window on top: it may raise another of its own.
    assert_eq!(raise(&mut d, first, app()), Ok(true));
    assert_eq!(top(&d), d.apps.frame_of(first));
    // Another app's window on top, and nothing pressed lately: no.
    let other = Some(Sender::App { app: "org.example.other".into(), conn: 99 });
    let out = d.call(Call::Request {
        id: 96,
        from: other.clone(),
        method: "open_window".into(),
        params: json!({"title": "Other", "width": 200, "height": 100}),
        stream: true,
    });
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window: theirs, .. } = serde_json::from_value(data.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(raise(&mut d, second, app()), Ok(false));
    assert_eq!(top(&d), d.apps.frame_of(theirs));
    // Just after a key (opening a document, say): yes.
    d.input(Input::Key { key: Key::Char('x'), mods: Mods::default() });
    assert_eq!(raise(&mut d, second, app()), Ok(true));
    assert_eq!(top(&d), d.apps.frame_of(second));
    // Never another app's.
    assert!(raise(&mut d, theirs, app()).is_err());
    assert_eq!(raise(&mut d, theirs, other), Ok(true), "its own, while the key is recent");
}

/// `raise_app`, from session alone, brings a running app's window forward for the
/// app on top, and never starts one.
#[test]
fn session_raises_an_app_only_for_the_app_on_top() {
    const ASKER: &str = "org.example.asker";
    const TEST: &str = "org.example.test";
    let session = || Some(Sender::Service("session".into()));
    let raise = |d: &mut Desktop, from: Option<Sender>, app: &str| {
        let params = json!({"app": app, "asker": ASKER});
        d.call(Call::Request { id: 95, from, method: "raise_app".into(), params, stream: false })
    };
    // Whether it was raised; nothing is ever asked of session (a launch would
    // restart the app).
    let raised = |out: Vec<Out>| {
        assert!(!out.iter().any(|o| matches!(o, Out::Request { .. })), "{out:?}");
        out.iter().find_map(|o| match o {
            Out::Respond { result: Ok(v), .. } => v["raised"].as_bool(),
            _ => None,
        })
    };
    let mut d = desk();
    let behind = open(&mut d, 7, json!([]));
    let behind = d.apps.frame_of(behind).unwrap();
    let out = d.call(Call::Request {
        id: 96,
        from: Some(Sender::App { app: ASKER.into(), conn: 99 }),
        method: "open_window".into(),
        params: json!({"title": "Asker", "width": 200, "height": 100}),
        stream: true,
    });
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    let asker = d.apps.frame_of(window).unwrap();
    d.scene.end_window_animation(asker);

    // Only session may ask, not the app itself.
    let out = raise(&mut d, Some(Sender::App { app: ASKER.into(), conn: 99 }), TEST);
    assert!(
        matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"),
        "{out:?}"
    );
    assert_eq!(d.top_window(), Some(asker));

    // Running with no window yet: left to start.
    assert_eq!(raised(raise(&mut d, session(), "org.example.starting")), Some(false));
    assert_eq!(d.top_window(), Some(asker));

    // Behind the asker: raised.
    assert_eq!(raised(raise(&mut d, session(), TEST)), Some(true));
    assert_eq!(d.top_window(), Some(behind));

    // The asker is behind now: refused, even just after a key.
    let other = open(&mut d, 8, json!([]));
    let other = d.apps.frame_of(other).unwrap();
    d.scene.raise(behind);
    d.scene.raise(other);
    d.input(Input::Key { key: Key::Char('x'), mods: Mods::default() });
    assert_eq!(raised(raise(&mut d, session(), TEST)), Some(false));
    assert_eq!(d.top_window(), Some(other));
    d.call(Call::Cancel { id: 8 });

    // Minimized: restored.
    d.minimize(behind);
    d.scene.raise(asker);
    assert!(d.wm.is_minimized(behind));
    assert_eq!(raised(raise(&mut d, session(), TEST)), Some(true));
    assert!(!d.wm.is_minimized(behind));
    assert_eq!(d.top_window(), Some(behind));

    // On another workspace: that one is shown.
    d.set(behind, json!({"workspace": 2}));
    d.switch_workspace(1);
    d.scene.raise(asker);
    assert_eq!(d.top_window(), Some(asker));
    assert_eq!(raised(raise(&mut d, session(), TEST)), Some(true));
    assert_eq!(d.workspace, 2);
    assert_eq!(d.top_window(), Some(behind));
}
