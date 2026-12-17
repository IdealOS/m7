//! The shortcut sheet, and the assistant's way to a window's actions.

use super::shortcuts::SHORTCUTS;
use super::*;
use protocol::scene::ASSISTANT_APP;

const CMD: Mods = Mods { ctrl: false, alt: false, shift: false, logo: true };

fn mail(d: &mut Desktop) -> u64 {
    let actions = json!([
        {"id": "new-document", "label": "New Mail"},
        {"id": "print", "enabled": false},
        {"id": "mail.archive", "label": "Archive"},
    ]);
    open(d, 7, json!([{"op": "set", "id": 1, "props": {"actions": actions}}]))
}

fn press(d: &mut Desktop, c: char) -> Vec<Out> {
    d.input(Input::Key { key: Key::Char(c), mods: CMD }).1
}

fn texts(d: &Desktop) -> Vec<String> {
    (SHORTCUTS + 2..)
        .map_while(|id| Some(d.scene.node(id)?.props.get("text")?.as_str()?.to_owned()))
        .collect()
}

fn ask(d: &mut Desktop, method: &str, params: Value) -> Out {
    let from = Some(Sender::App { app: ASSISTANT_APP.into(), conn: 9 });
    let out = d.call(Call::Request { id: 80, from, method: method.into(), params, stream: false });
    out.into_iter().find(|o| matches!(o, Out::Respond { id: 80, .. })).unwrap()
}

#[test]
fn the_sheet_lists_the_apps_actions_and_the_systems_with_their_keys() {
    let mut d = desk();
    mail(&mut d);
    press(&mut d, '/');
    let texts = texts(&d);
    assert_eq!(
        texts[..6],
        ["Test", "New Mail", "\u{2318}N", "Print\u{2026}", "\u{2318}P", "Archive"],
        "{texts:?}"
    );
    assert!(texts.windows(2).any(|t| t == ["Close Window", "\u{2318}W"]), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "Save"), "what the app doesn't do isn't listed");
    let rect = d.scene.screen_rects()[&SHORTCUTS].0;
    let (w, h) = d.seat.bounds();
    assert!(rect.x >= 0.0 && rect.y >= 0.0 && rect.x + rect.w <= w && rect.y + rect.h <= h, "{rect:?}");
}

#[test]
fn keys_and_presses_put_the_sheet_away() {
    let mut d = desk();
    mail(&mut d);
    let shown = |d: &Desktop| d.scene.node(SHORTCUTS).is_some();
    press(&mut d, '/');
    press(&mut d, '/');
    assert!(!shown(&d), "the same keys");
    press(&mut d, '/');
    key(&mut d, Key::Escape);
    assert!(!shown(&d));
    press(&mut d, '/');
    assert!(click(&mut d, (200.0, 200.0)).is_empty(), "and the press does nothing else");
    assert!(!shown(&d));
    press(&mut d, '/');
    assert_eq!(events(&press(&mut d, 'n')), [(1, "action".to_owned(), json!({"id": "new-document"}))]);
    assert!(!shown(&d), "another key does what it does");
}

#[test]
fn the_assistant_finds_and_runs_what_the_window_behind_it_does() {
    let mut d = desk();
    let w = mail(&mut d);
    let Out::Respond { result: Ok(found), .. } = ask(&mut d, "window_actions", Value::Null) else { panic!() };
    assert_eq!(found["window"], json!(w));
    assert_eq!(
        found["actions"][0],
        json!({"action": "new-document", "label": "New Mail", "keys": "\u{2318}N", "enabled": true})
    );
    assert_eq!(found["actions"][2], json!({"action": "mail.archive", "label": "Archive", "enabled": true}));
    let by = |out: Out| match out {
        Out::Respond { result: Ok(v), .. } => v["by"].clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(by(ask(&mut d, "run_action", json!({"window": w, "action": "mail.archive"}))), "app");
    assert_eq!(
        by(ask(&mut d, "run_action", json!({"window": w, "action": "print"}))),
        "none",
        "it can't now"
    );
    assert_eq!(
        by(ask(&mut d, "run_action", json!({"window": w, "action": "close-window"}))),
        "none",
        "not its own"
    );
    for method in ["window_actions", "run_action"] {
        let out = d.call(request(81, method, json!({"window": w, "action": "mail.archive"}), false));
        assert!(refused(&out, 81).contains("only the assistant"));
    }
}
