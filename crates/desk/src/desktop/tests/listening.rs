//! The microphone sign: what the top bar shows while something records.

use super::*;
use crate::shell::{LISTENING, SHARING};

/// audiod says `who` is recording, or that no one is.
fn recording(d: &mut Desktop, who: Option<&str>) -> Vec<Out> {
    let Call::Audio(Some(mut status)) = audio_status("stopped", 0.5) else { unreachable!() };
    status.recording = who.map(str::to_owned);
    d.call(Call::Audio(Some(status)))
}

/// What the sign says, if it's there.
fn sign(d: &Desktop) -> Option<String> {
    (prop(d, LISTENING, "hidden") == json!(false))
        .then(|| prop(d, LISTENING, "label").as_str().unwrap().to_owned())
}

/// The name asked of db: the request's token.
fn asked(out: &[Out]) -> Option<u64> {
    out.iter().find_map(|o| match o {
        Out::Request { token, to, params, .. } if to == "db" && params["type"] == "App" => Some(*token),
        _ => None,
    })
}

fn named(d: &mut Desktop, token: u64, name: &str) {
    let found = json!({"docs": [{"id": "x.talk", "type": "App", "data": {"id": "x.talk", "name": name}}]});
    d.call(Call::Reply { token, result: Ok(found) });
}

#[test]
fn the_top_bar_says_which_app_is_listening() {
    let mut d = desk();
    assert_eq!(sign(&d), None);
    let sharing = prop(&d, SHARING, "x").as_f64().unwrap();
    let out = recording(&mut d, Some("x.talk"));
    assert_eq!(sign(&d).as_deref(), Some("Microphone on"), "at once, before its name is known");
    named(&mut d, asked(&out).expect("its name asked for"), "Talk");
    assert_eq!(sign(&d).as_deref(), Some("Talk"));
    assert!(d.scene.node(SWITCHER).is_none(), "the bar is there to see: no note");
    assert!(prop(&d, SHARING, "x").as_f64().unwrap() < sharing, "the rest moves over");
    assert_eq!(asked(&recording(&mut d, Some("x.talk"))), None, "asked once");
    // A resize puts the bar back together, with the sign still on it.
    d.set_screen(1600.0, 900.0);
    assert_eq!(sign(&d).as_deref(), Some("Talk"));
    let at = center(&mut d, LISTENING);
    let out = click(&mut d, at);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
            if to == "session" && method == "open_url" && params["url"] == "settings:permissions")),
        "{out:?}"
    );
    recording(&mut d, None);
    assert_eq!(sign(&d), None);
}

#[test]
fn what_has_no_name_still_shows() {
    let mut d = desk();
    assert_eq!(asked(&recording(&mut d, Some("tool"))), None);
    assert_eq!(sign(&d).as_deref(), Some("Microphone on"));
    // db couldn't say.
    let token = asked(&recording(&mut d, Some("x.talk"))).unwrap();
    d.call(Call::Reply { token, result: Ok(json!({"docs": []})) });
    assert_eq!(sign(&d).as_deref(), Some("Microphone on"));
    // audiod is gone, and its recording with it.
    d.call(Call::Audio(None));
    assert_eq!(sign(&d), None);
}

#[test]
fn a_late_name_is_not_put_on_another() {
    let mut d = desk();
    let token = asked(&recording(&mut d, Some("x.talk"))).unwrap();
    recording(&mut d, Some("tool"));
    named(&mut d, token, "Talk");
    assert_eq!(sign(&d).as_deref(), Some("Microphone on"));
    recording(&mut d, None);
    named(&mut d, token, "Talk");
    assert_eq!(sign(&d), None);
}

#[test]
fn a_full_screen_window_gets_a_note_over_it() {
    let mut d = desk();
    let window = open(&mut d, 7, widgets());
    key(&mut d, Key::Char('f'));
    d.call(request(500, "full_screen", json!({"window": window, "on": true}), false));
    assert!(d.is_full_screen());
    let token = asked(&recording(&mut d, Some("x.talk"))).unwrap();
    named(&mut d, token, "Talk");
    assert!(d.scene.node(SWITCHER).is_some(), "a note");
    assert!(d.is_full_screen(), "which the window stays under");
}
