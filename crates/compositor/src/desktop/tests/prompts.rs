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
