//! Permission prompts and injected input.

use super::*;

#[test]
fn prompts_come_only_from_perm_and_take_all_input_until_answered() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let out = d.call(prompt_call(1, app()));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"));
    assert!(d.scene.node(prompt::PROMPT).is_none());

    assert!(d.call(prompt_call(2, perm())).is_empty(), "waits for the user");
    assert!(d.call(prompt_call(3, perm())).is_empty(), "queued behind the first");
    // It's drawn over everything, the top bar included.
    let list = d.draw_list();
    let last = list.layers.last().unwrap();
    assert!(last.texts.iter().any(|t| t.text == "“Photos” would like to"), "the top layer");
    // Clicking a window under it does nothing.
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    let out = click(&mut d, at);
    assert!(out.is_empty(), "{out:?}");
    // Enter refuses (Don't allow has the focus); then Tab and Enter allow the next.
    let (_, out) = d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
    assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"allow": false})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_some(), "the next one");
    d.input(Input::Key { key: Key::Tab, mods: Mods::default() });
    let (_, out) = d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
    assert_eq!(out, [Out::Respond { id: 3, result: Ok(json!({"allow": true})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
    assert!(!click(&mut d, at).is_empty(), "windows hear presses again");
}

fn inject(id: u64, from: Option<Sender>, events: Value) -> Call {
    Call::Request {
        id,
        from,
        method: "inspect_input".into(),
        params: json!({ "events": events }),
        stream: false,
    }
}

#[test]
fn injected_clicks_reach_apps_as_a_persons_do() {
    let mut d = desk();
    d.allow_injected_input(true);
    let w = open(&mut d, 7, widgets());
    let button = global(&d, w, 3);
    let (x, y) = center(&mut d, button);
    let out = d.call(inject(1, Some(Sender::Conn(9)), json!([{"kind": "click", "x": x, "y": y}])));
    let (answer, sent) = out.split_last().unwrap();
    assert_eq!(answer, &Out::Respond { id: 1, result: Ok(json!({"applied": 1})) });
    // What the click sent the app goes out ahead of the answer, as a real click's would.
    let mut real = desk();
    let rw = open(&mut real, 7, widgets());
    let rb = global(&real, rw, 3);
    let at = center(&mut real, rb);
    assert_eq!(sent, &click(&mut real, at)[..]);
    assert!(!sent.is_empty());
    // Unreadable events are refused before any is handled.
    let out = d.call(inject(2, Some(Sender::Conn(9)), json!([{"kind": "key", "key": "hyper"}])));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "bad_request"), "{out:?}");
}

#[test]
fn injected_input_is_refused_unless_allowed_and_never_from_apps() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let b = global(&d, w, 3);
    let at = center(&mut d, b);
    let click_at = json!([{"kind": "click", "x": at.0, "y": at.1}]);
    // Off unless the backend was started with --inject.
    assert!(refused(&d.call(inject(1, Some(Sender::Conn(9)), click_at.clone())), 1).contains("--inject"));
    d.allow_injected_input(true);
    // No app may, whatever it's granted.
    assert!(refused(&d.call(inject(2, app(), click_at.clone())), 2).contains("may not inject"));
    assert!(matches!(d.call(inject(3, perm(), click_at)).last(), Some(Out::Respond { result: Ok(_), .. })));
}

#[test]
fn injected_input_never_answers_a_prompt() {
    let mut d = desk();
    d.allow_injected_input(true);
    assert!(d.call(prompt_call(2, perm())).is_empty(), "waits for the person");
    let out = d.call(inject(
        1,
        Some(Sender::Conn(9)),
        json!([{"kind": "key", "key": "tab"}, {"kind": "key", "key": "enter"}]),
    ));
    assert!(refused(&out, 1).contains("prompt"));
    assert_eq!(out.len(), 1, "nothing answered the prompt: {out:?}");
    assert!(d.scene.node(prompt::PROMPT).is_some(), "still asking");
}

#[test]
fn a_dragged_rows_line_follows_the_system_sheets_edits_unlike_the_prompt() {
    let mut d = desk();
    let (_, list) = reorderable(&mut d);
    d.call(Call::StyleSheets { sheets: vec![("system".into(), ":root { --accent: #ff0000 }".into())] });
    let red = crate::scene::Rgba([255, 0, 0, 255]);
    let r = list_rect(&mut d, list);
    press_at(&mut d, (r.x + r.w - 60.0, r.y + 30.0));
    move_to(&mut d, (r.x + r.w - 60.0, r.y + 50.0));
    assert!(d.scene.node(DROP + 2).is_some(), "the line shows");
    assert_eq!(d.scene.style(DROP + 2).var("accent"), red, "the line is in the edited accent");
    // The prompt keeps the built-in look, whatever the edits say.
    d.input(Input::Button { pressed: false });
    d.call(prompt_call(1, perm()));
    assert_ne!(d.scene.style(prompt::PROMPT).var("accent"), red);
}

#[test]
fn prompts_answer_to_presses_and_go_when_perm_gives_up() {
    let mut d = desk();
    d.call(prompt_call(5, perm()));
    let shown = d.shown_prompt.unwrap();
    let mid = |r: Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let (x, y) = mid(shown.allow);
    d.input(Input::MotionTo { x, y });
    let (_, out) = d.input(Input::Button { pressed: true });
    assert_eq!(out, [Out::Respond { id: 5, result: Ok(json!({"allow": true})) }]);
    d.call(prompt_call(6, perm()));
    d.call(Call::Cancel { id: 6 });
    assert!(d.scene.node(prompt::PROMPT).is_none(), "taken down");
    d.call(prompt_call(7, perm()));
    let (_, out) = d.input(Input::Key { key: Key::Escape, mods: Mods::default() });
    assert_eq!(out, [Out::Respond { id: 7, result: Ok(json!({"allow": false})) }]);
}

fn passwords_app() -> Option<Sender> {
    Some(Sender::App { app: "org.moxon-os.passwords".into(), conn: 4 })
}

fn ask_passphrase(id: u64, from: Option<Sender>, setup: bool) -> Call {
    Call::Request {
        id,
        from,
        method: "ask_passphrase".into(),
        params: json!({ "setup": setup }),
        stream: false,
    }
}

/// Ask for the passphrase, with passwordsd saying whether the recovery code can reset it.
fn asked(d: &mut Desktop, id: u64, from: Option<Sender>, setup: bool, can_reset: bool) {
    let out = d.call(ask_passphrase(id, from, setup));
    let [Out::Request { token, to, method, .. }] = &out[..] else {
        panic!("expected the vault's status to be asked for: {out:?}")
    };
    assert_eq!((to.as_str(), method.as_str()), ("passwords", "status"));
    let status = json!({"set_up": !setup, "locked": true, "can_reset": can_reset});
    assert!(d.call(Call::Reply { token: *token, result: Ok(status) }).is_empty());
}

fn prompt_texts(d: &mut Desktop) -> Vec<String> {
    d.draw_list().layers.last().unwrap().texts.iter().map(|t| t.text.clone()).collect()
}

/// The passphrase the compositor sent passwordsd, and the token its answer goes back with.
fn sent_passphrase(out: &[Out]) -> (u64, String, String) {
    match out {
        [Out::Request { token, to, method, params }] if to == "passwords" => {
            (*token, method.clone(), params["passphrase"].as_str().unwrap().to_owned())
        }
        other => panic!("expected one request to passwords: {other:?}"),
    }
}

#[test]
fn only_the_passwords_app_and_web_may_ask_for_the_passphrase() {
    let mut d = desk();
    for from in [app(), Some(Sender::Service("maild".into())), Some(Sender::Conn(9))] {
        let out = d.call(ask_passphrase(1, from, false));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"),
            "{out:?}"
        );
    }
    assert!(d.scene.node(prompt::PROMPT).is_none());
    asked(&mut d, 2, Some(Sender::Service("web".into())), false, false);
    assert!(prompt_texts(&mut d).contains(&"Asked by Web".to_owned()));
}

#[test]
fn the_passphrase_is_typed_in_the_prompt_and_given_to_passwordsd() {
    let mut d = desk();
    asked(&mut d, 5, passwords_app(), false, false);
    assert!(prompt_texts(&mut d).contains(&"Unlock your passwords".to_owned()));
    typed(&mut d, "correct horsf");
    key(&mut d, Key::Backspace);
    typed(&mut d, "e");
    let texts = prompt_texts(&mut d);
    assert!(texts.iter().any(|t| t == &format!("{}|", "•".repeat(13))), "bullets only: {texts:?}");
    assert!(!texts.iter().any(|t| t.contains("horse")), "never the text");

    let (token, method, passphrase) = sent_passphrase(&key(&mut d, Key::Enter));
    assert_eq!((method.as_str(), passphrase.as_str()), ("unlock", "correct horse"));
    // Typing waits for the answer.
    typed(&mut d, "x");
    // A wrong one is asked for again, with the field emptied.
    let e = BusError { code: "wrong_passphrase".into(), message: "no".into() };
    assert!(d.call(Call::Reply { token, result: Err(e) }).is_empty());
    assert!(prompt_texts(&mut d).contains(&"That passphrase didn't open the vault. Try again.".to_owned()));
    typed(&mut d, "right one");
    let (token, _, passphrase) = sent_passphrase(&key(&mut d, Key::Enter));
    assert_eq!(passphrase, "right one", "nothing typed while waiting got in");
    let out = d.call(Call::Reply { token, result: Ok(Value::Null) });
    assert_eq!(out, [Out::Respond { id: 5, result: Ok(json!({"unlocked": true})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
}

/// Click field `i`'s button that shows what's typed.
fn press_show(d: &mut Desktop, i: usize) {
    let r = d.shown_prompt.unwrap().shows[i].expect("a button");
    click(d, (r.x + r.w / 2.0, r.y + r.h / 2.0));
}

#[test]
fn a_passphrase_shows_when_its_button_is_pressed() {
    let mut d = desk();
    asked(&mut d, 5, passwords_app(), false, false);
    typed(&mut d, "correct");
    press_show(&mut d, 0);
    assert!(prompt_texts(&mut d).contains(&"correct|".to_owned()));
    typed(&mut d, " horse");
    assert!(prompt_texts(&mut d).contains(&"correct horse|".to_owned()));
    press_show(&mut d, 0);
    assert!(!prompt_texts(&mut d).iter().any(|t| t.contains("horse")));

    // A wrong one is typed again hidden.
    press_show(&mut d, 0);
    let (token, ..) = sent_passphrase(&key(&mut d, Key::Enter));
    let e = BusError { code: "wrong_passphrase".into(), message: "no".into() };
    d.call(Call::Reply { token, result: Err(e) });
    typed(&mut d, "right");
    assert!(prompt_texts(&mut d).contains(&"•••••|".to_owned()));

    // Setting up, each field has its own.
    let mut d = desk();
    asked(&mut d, 6, passwords_app(), true, false);
    typed(&mut d, "one");
    press_show(&mut d, 1);
    typed(&mut d, "two");
    let texts = prompt_texts(&mut d);
    assert!(texts.contains(&"•••".to_owned()) && texts.contains(&"two|".to_owned()), "{texts:?}");
}

#[test]
fn setting_up_asks_twice_and_escape_cancels() {
    let mut d = desk();
    asked(&mut d, 6, passwords_app(), true, false);
    typed(&mut d, "short");
    key(&mut d, Key::Enter);
    typed(&mut d, "short");
    assert!(key(&mut d, Key::Enter).is_empty(), "too short to send");
    assert!(prompt_texts(&mut d).contains(&"It needs at least 8 characters.".to_owned()));
    // Clear both and try a pair that doesn't match.
    for _ in 0..5 {
        key(&mut d, Key::Backspace);
    }
    key(&mut d, Key::Tab);
    for _ in 0..5 {
        key(&mut d, Key::Backspace);
    }
    key(&mut d, Key::Tab);
    typed(&mut d, "a long passphrase");
    key(&mut d, Key::Tab);
    typed(&mut d, "a long passphrasf");
    assert!(key(&mut d, Key::Enter).is_empty());
    assert!(prompt_texts(&mut d).contains(&"The two don't match. Type it again.".to_owned()));
    typed(&mut d, "a long passphrase");
    let (_, method, passphrase) = sent_passphrase(&key(&mut d, Key::Enter));
    assert_eq!((method.as_str(), passphrase.as_str()), ("setup", "a long passphrase"));

    let mut d = desk();
    asked(&mut d, 7, passwords_app(), false, false);
    typed(&mut d, "whatever");
    assert_eq!(key(&mut d, Key::Escape), [Out::Respond { id: 7, result: Ok(json!({"unlocked": false})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
}

/// Shift-Tab goes back a field: prompts take the actions, not the keys.
#[test]
fn shift_tab_goes_back_in_the_passphrase_prompt() {
    let mut d = desk();
    asked(&mut d, 6, passwords_app(), true, false);
    key(&mut d, Key::Tab);
    typed(&mut d, "a long passphrase");
    key_with(&mut d, Key::Tab, Mods { shift: true, ..Mods::default() });
    typed(&mut d, "a long passphrase");
    key(&mut d, Key::Tab);
    let (_, method, passphrase) = sent_passphrase(&key(&mut d, Key::Enter));
    assert_eq!((method.as_str(), passphrase.as_str()), ("setup", "a long passphrase"));
}

#[test]
fn a_forgotten_passphrase_is_reset_with_the_recovery_code() {
    let mut d = desk();
    asked(&mut d, 8, passwords_app(), false, false);
    assert!(!prompt_texts(&mut d).contains(&"Forgot It…".to_owned()), "no code can");
    key(&mut d, Key::Escape);

    asked(&mut d, 9, passwords_app(), false, true);
    assert!(prompt_texts(&mut d).contains(&"Forgot It…".to_owned()));
    typed(&mut d, "a guess");
    key(&mut d, Key::Tab);
    typed(&mut d, "x");
    assert!(key(&mut d, Key::Enter).is_empty());
    typed(&mut d, "apple bear");
    assert!(prompt_texts(&mut d).contains(&"apple bear|".to_owned()), "the code shows, without the guess");
    key(&mut d, Key::Enter);
    typed(&mut d, "a new passphrase");
    key(&mut d, Key::Enter);
    typed(&mut d, "a new passphrasf");
    assert!(key(&mut d, Key::Enter).is_empty());
    assert!(prompt_texts(&mut d).contains(&"The two don't match. Type it again.".to_owned()));
    typed(&mut d, "a new passphrase");
    let reset = |out: Vec<Out>, code: &str| match &out[..] {
        [Out::Request { token, to, method, params }] => {
            assert_eq!((to.as_str(), method.as_str()), ("passwords", "reset_passphrase"));
            assert_eq!(params, &json!({"recovery_code": code, "new": "a new passphrase"}));
            *token
        }
        other => panic!("{other:?}"),
    };
    let token = reset(key(&mut d, Key::Enter), "apple bear");
    // A wrong code can be put right where it is.
    let e = BusError { code: "wrong_code".into(), message: "a recovery code is 12 words; that was 2".into() };
    d.call(Call::Reply { token, result: Err(e) });
    assert!(prompt_texts(&mut d).contains(&"A recovery code is 12 words; that was 2.".to_owned()));
    typed(&mut d, " cat");
    key(&mut d, Key::Enter);
    key(&mut d, Key::Enter);
    let token = reset(key(&mut d, Key::Enter), "apple bear cat");
    let out = d.call(Call::Reply { token, result: Ok(Value::Null) });
    assert_eq!(out, [Out::Respond { id: 9, result: Ok(json!({"unlocked": true})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
}

#[test]
fn going_to_sleep_locks_the_vault() {
    let mut d = desk();
    let out = d.call(Call::Request {
        id: 1,
        from: Some(Sender::Conn(2)),
        method: "sleep".into(),
        params: Value::Null,
        stream: false,
    });
    assert!(
        out.iter()
            .any(|o| matches!(o, Out::Request { to, method, .. } if to == "passwords" && method == "lock")),
        "{out:?}"
    );
}

#[test]
fn secrets_are_zeroed_as_they_shrink() {
    let mut s = crate::desktop::Secret::default();
    for c in "pässword".chars() {
        s.push(c);
    }
    s.pop();
    assert_eq!(s.as_str(), "pässwor");
    s.clear();
    assert_eq!(s.as_str(), "");
}

fn ask_computer(id: u64, from: &str) -> Call {
    Call::Request {
        id,
        from: Some(Sender::Service(from.into())),
        method: "ask_computer".into(),
        params: json!({"name": "Studio Mac", "permission": "messages"}),
        stream: false,
    }
}

#[test]
fn a_computer_is_asked_about_for_computers_alone_until_its_answered_or_given_up_on() {
    let mut d = desk();
    let out = d.call(ask_computer(1, "mail"));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"));
    assert!(d.call(ask_computer(2, "computers")).is_empty());
    let texts = prompt_texts(&mut d);
    assert!(texts.contains(&"“Studio Mac” would like to".to_owned()), "{texts:?}");
    assert!(texts.contains(&"•  show its messages on this device".to_owned()), "{texts:?}");
    assert_eq!(key(&mut d, Key::Escape), [Out::Respond { id: 2, result: Ok(json!({"allow": false})) }]);
    d.call(ask_computer(3, "computers"));
    d.call(Call::Cancel { id: 3 });
    assert!(d.scene.node(prompt::PROMPT).is_none(), "allowed in Settings, say");
}

fn ask_print(id: u64, from: &str) -> Call {
    Call::Request {
        id,
        from: Some(Sender::Service(from.into())),
        method: "ask_print".into(),
        params: json!({"name": "Reader", "title": "Garden Notes", "pages": 12}),
        stream: false,
    }
}

/// What the compositor asked `print`, and the token its answer goes back with.
fn asked_print(out: &[Out]) -> (u64, String) {
    match out {
        [Out::Request { token, to, method, .. }] if to == "print" => (*token, method.clone()),
        other => panic!("expected one request to print: {other:?}"),
    }
}

fn printers_found() -> Value {
    let printer = json!({"id": "a", "name": "Laser", "uri": "ipp://a/", "usable": true, "default": true});
    json!({ "printers": [printer] })
}

fn laser() -> Value {
    json!({
        "id": "a", "name": "Laser", "color": false, "sides": ["one", "long"], "copies": 9,
        "paper": [], "loaded": [], "stopped": false, "problems": [],
    })
}

#[test]
fn the_print_dialog_is_prints_alone_and_answers_with_whats_chosen() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let out = d.call(ask_print(1, "mail"));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"));
    let (token, method) = asked_print(&d.call(ask_print(2, "print")));
    assert_eq!(method, "printers");
    let (token, method) = asked_print(&d.call(Call::Reply { token, result: Ok(printers_found()) }));
    assert_eq!(method, "printer");
    assert!(d.call(Call::Reply { token, result: Ok(laser()) }).is_empty());
    let texts = prompt_texts(&mut d);
    assert!(
        texts.iter().any(|t| t == "Print “Garden Notes”") && texts.iter().any(|t| t == "Laser"),
        "{texts:?}"
    );
    // It takes the keyboard from the window under it, and what's typed there.
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    assert!(click(&mut d, at).is_empty());
    key(&mut d, Key::Tab);
    typed(&mut d, "x");
    key(&mut d, Key::Up);
    key(&mut d, Key::Tab);
    typed(&mut d, "2-5");
    let out = key(&mut d, Key::Enter);
    let chosen = json!({"printer": "a", "pages": [2, 5], "copies": 2, "sides": "one", "color": false});
    assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({ "chosen": chosen })) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
}

#[test]
fn the_print_dialog_answers_that_its_to_be_saved() {
    let mut d = desk();
    let ask = Call::Request {
        id: 2,
        from: Some(Sender::Service("print".into())),
        method: "ask_print".into(),
        params: json!({"name": "Mail", "title": "Lunch", "pages": 1, "can_save": true}),
        stream: false,
    };
    let (token, _) = asked_print(&d.call(ask));
    assert!(d.call(Call::Reply { token, result: Ok(json!({"printers": []})) }).is_empty());
    let texts = prompt_texts(&mut d);
    assert!(texts.iter().any(|t| t == "Save as PDF") && texts.iter().any(|t| t == "Save"), "{texts:?}");
    assert!(key(&mut d, Key::Enter).is_empty(), "a stray Return does nothing");
    for _ in 0..3 {
        key(&mut d, Key::Tab);
    }
    let save = json!({"save": {"paper": "na_letter_8.5x11in"}});
    assert_eq!(key(&mut d, Key::Enter), [Out::Respond { id: 2, result: Ok(save) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
}

#[test]
fn the_print_dialog_goes_when_cancelled_or_given_up_on() {
    let mut d = desk();
    let (token, _) = asked_print(&d.call(ask_print(3, "print")));
    assert_eq!(key(&mut d, Key::Escape), [Out::Respond { id: 3, result: Ok(json!({})) }]);
    assert!(d.call(Call::Reply { token, result: Ok(printers_found()) }).is_empty(), "too late to matter");
    assert!(d.scene.node(prompt::PROMPT).is_none());

    // Behind a permission prompt, it still hears of its printers.
    d.call(prompt_call(4, perm()));
    let (token, _) = asked_print(&d.call(ask_print(5, "print")));
    let (token, _) = asked_print(&d.call(Call::Reply { token, result: Ok(printers_found()) }));
    assert!(prompt_texts(&mut d).contains(&"“Photos” would like to".to_owned()));
    let e = BusError { code: "no_such_service".into(), message: "no".into() };
    d.call(Call::Reply { token, result: Err(e) });
    key(&mut d, Key::Enter);
    assert!(prompt_texts(&mut d).contains(&"Printing isn't running.".to_owned()));
    d.call(Call::Cancel { id: 5 });
    assert!(d.scene.node(prompt::PROMPT).is_none());
}
