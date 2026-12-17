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
