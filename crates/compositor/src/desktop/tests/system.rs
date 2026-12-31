//! Asking about the screen, the clipboard, sleeping and waking, shutting down and screen sharing.

use super::*;

#[test]
fn apps_can_ask_about_the_screen() {
    let mut d = desk();
    let out = d.call(request(1, "screen", Value::Null, false));
    assert_eq!(
        out,
        [Out::Respond {
            id: 1,
            result: Ok(json!({
                "width": 1280, "height": 800, "workspaces": 4, "workspace": 1, "scale": 1.0,
                "gamma": false, "sleeps": false, "frames": {"fps": 0, "avg_ms": 0.0, "max_ms": 0.0}
            }))
        }]
    );
    // The display's scale and the last second's frames, as the backend says.
    d.set_pixel_scale(2.0);
    d.set_frame_stats(protocol::scene::FrameStats { fps: 60, avg_ms: 2.5, max_ms: 4.0 });
    let out = d.call(request(2, "screen", Value::Null, false));
    let [Out::Respond { result: Ok(v), .. }] = &out[..] else { panic!("{out:?}") };
    assert_eq!(v["scale"], 2.0);
    assert_eq!(v["frames"], json!({"fps": 60, "avg_ms": 2.5, "max_ms": 4.0}));
}

#[test]
fn tools_can_ask_what_gpu_memory_the_compositor_holds() {
    use protocol::scene::CompositorGpuMemory;
    let mut d = desk();
    let held = CompositorGpuMemory {
        windows: 100,
        images: 20,
        text: 3,
        effects: 4000,
        surfaces: 50000,
        display: 600000,
        aliases: 12,
        aliases_claim: 9_000_000,
        ..Default::default()
    };
    d.set_gpu_memory(held);
    let out = d.call(request(1, "gpu_memory", Value::Null, false));
    let [Out::Respond { result: Ok(v), .. }] = &out[..] else { panic!("{out:?}") };
    let got: CompositorGpuMemory = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(got.total, 654_123, "every kind, and not what the aliases count for");
    assert_eq!(got, CompositorGpuMemory { total: 654_123, ..held });
    // Asking, once a minute from sysmond, mustn't wake a still screen.
    d.scene.clear_dirty();
    d.set_gpu_memory(held);
    d.call(request(2, "gpu_memory", Value::Null, false));
    assert!(!d.scene.is_dirty(), "asking draws nothing");
}

#[test]
fn reading_the_clipboard_takes_a_grant() {
    let mut d = desk();
    d.call(request(1, "set_clipboard", json!({"text": "secret"}), false));
    let out = d.call(request(2, "get_clipboard", Value::Null, false));
    assert!(
        matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"),
        "{out:?}"
    );
    grant(
        &mut d,
        1,
        json!([{"id": 1, "app": "org.example.test", "capability": "clipboard", "granted": 0, "by": "t"}]),
    );
    let out = d.call(request(3, "get_clipboard", Value::Null, false));
    assert_eq!(out, [Out::Respond { id: 3, result: Ok(json!({"text": "secret"})) }]);
    // An older table doesn't undo a newer one.
    grant(&mut d, 0, json!([]));
    assert!(matches!(
        &d.call(request(4, "get_clipboard", Value::Null, false))[..],
        [Out::Respond { result: Ok(_), .. }]
    ));
}

#[test]
fn the_display_sleeps_by_itself_after_no_input_for_the_set_time() {
    let mut d = desk();
    d.call(Call::SleepAfter { after: Some(Duration::from_secs(60)) });
    let t0 = Instant::now();
    assert!(d.next_wake(t0) <= t0 + Duration::from_secs(60), "the frame loop comes back for it");
    d.tick(t0 + Duration::from_secs(30));
    assert!(!d.asleep());
    // Input puts it off.
    d.input(Input::Motion { dx: 1.0, dy: 0.0 });
    let t1 = Instant::now();
    d.tick(t1 + Duration::from_secs(59));
    assert!(!d.asleep());
    d.tick(t1 + Duration::from_secs(60));
    assert!(d.asleep());
    // Set to never, it doesn't.
    d.wake();
    d.call(Call::SleepAfter { after: None });
    d.tick(Instant::now() + Duration::from_secs(24 * 60 * 60));
    assert!(!d.asleep());
}

#[test]
fn a_shared_screen_doesnt_sleep_by_itself() {
    let mut d = desk();
    d.call(Call::SleepAfter { after: Some(Duration::from_secs(60)) });
    d.share_available(5900);
    d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
    assert!(d.share_wanted());
    let later = Instant::now() + Duration::from_secs(600);
    d.tick(later);
    assert!(!d.asleep());
    assert!(d.next_wake(later) > later, "and nothing's due");
}

#[test]
fn apps_may_not_put_the_display_to_sleep() {
    let mut d = desk();
    for method in ["sleep", "wake"] {
        let out = d.call(share_call(1, settings(), method, false));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
            "{out:?}"
        );
    }
    assert!(!d.asleep());
    // A tool may, and may wake it too.
    d.call(share_call(2, Some(Sender::Conn(9)), "sleep", false));
    assert!(d.asleep());
    let out = d.call(share_call(3, Some(Sender::Conn(9)), "wake", false));
    assert_eq!(out, [Out::Respond { id: 3, result: Ok(Value::Null) }]);
    assert!(!d.asleep());
}

#[test]
fn the_click_that_wakes_the_display_lands_nowhere() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let go = global(&d, w, 8);
    let at = center(&mut d, go);
    d.input(Input::MotionTo { x: at.0, y: at.1 });
    sleep_past_grace(&mut d);
    // Pressed and let go on the button, but the display was dark.
    let mut out = d.input(Input::Button { pressed: true }).1;
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert!(events(&out).is_empty(), "{out:?}");
    assert!(!d.asleep());
    assert!(d.scene.is_dirty(), "waking redraws");
    // Awake, the next click is the button's.
    let out = click(&mut d, at);
    assert_eq!(events(&out), [(8, "click".into(), Value::Null)]);
}

#[test]
fn the_key_that_wakes_the_display_types_nothing() {
    let mut d = desk();
    let w = open(&mut d, 7, widgets());
    let field = global(&d, w, 7);
    let at = center(&mut d, field);
    click(&mut d, at);
    sleep_past_grace(&mut d);
    assert!(typed(&mut d, "x").is_empty());
    assert!(!d.asleep());
    assert_eq!(prop(&d, field, "_value"), Value::Null, "the waking key typed nothing");
    let out = typed(&mut d, "y");
    assert!(events(&out).iter().any(|(_, e, v)| e == "change" && v == "y"), "{out:?}");
}

#[test]
fn asleep_media_keys_work_and_input_in_the_grace_period_is_ignored() {
    let mut d = desk();
    d.call(share_call(1, Some(Sender::Conn(9)), "sleep", false));
    // Just gone to sleep: the hand leaving the mouse doesn't wake it.
    d.input(Input::Motion { dx: 3.0, dy: 1.0 });
    assert!(d.asleep());
    let (_, out) = d.input(Input::Media(crate::input::MediaKey::PlayPause));
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { to, .. } if to == protocol::audio::SERVICE)),
        "{out:?}"
    );
    assert!(d.asleep(), "media keys don't wake it");
}

#[test]
fn shut_down_asks_first_and_then_asks_session() {
    let shutdowns = |out: &[Out]| {
        out.iter()
            .filter(
                |o| matches!(o, Out::Request { to, method, .. } if to == "session" && method == "shutdown"),
            )
            .count()
    };
    let mut d = desk();
    let choose_shut_down = |d: &mut Desktop| {
        let out = click(d, (20.0, 15.0));
        answer_apps(d, &out);
        key(d, Key::End);
        key(d, Key::Up);
        key(d, Key::Down);
        key(d, Key::Down);
        key(d, Key::Down);
        key(d, Key::Enter)
    };
    // Chosen: nothing stops yet; a prompt asks, with Cancel focused.
    let out = choose_shut_down(&mut d);
    assert_eq!(shutdowns(&out), 0);
    assert!(d.scene.node(prompt::PROMPT).is_some(), "asks first");
    let out = key(&mut d, Key::Enter);
    assert_eq!(shutdowns(&out), 0, "Enter is Cancel");
    assert!(d.scene.node(prompt::PROMPT).is_none());
    // Chosen again and Shut Down pressed: session is asked to shut down.
    choose_shut_down(&mut d);
    let shown = d.shown_prompt.unwrap();
    let (x, y) = (shown.allow.x + 10.0, shown.allow.y + 10.0);
    d.input(Input::MotionTo { x, y });
    let mut out = d.input(Input::Button { pressed: true }).1;
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert_eq!(shutdowns(&out), 1, "{out:?}");
    assert!(d.scene.node(prompt::PROMPT).is_none());
}

#[test]
fn restart_is_there_on_a_device_and_asks_first() {
    let mut d = desk();
    let items = |d: &mut Desktop| {
        let out = click(d, (20.0, 15.0));
        answer_apps(d, &out);
        let labels = d.menu.as_ref().unwrap().labels.clone();
        labels[labels.len() - 2..].to_vec()
    };
    assert_eq!(items(&mut d), ["Sleep", "Shut Down"], "not in a window on a Mac");
    key(&mut d, Key::Escape);
    d.set_restarts(true);
    assert_eq!(items(&mut d), ["Restart", "Shut Down"]);
    let at = super::pie::label(&mut d, MENU, "Restart");
    let asked = |out: &[Out]| {
        out.iter()
            .any(|o| matches!(o, Out::Request { to, method, .. } if to == "session" && method == "restart"))
    };
    assert!(!asked(&click(&mut d, at)));
    let shown = d.shown_prompt.expect("asks first");
    let (x, y) = (shown.allow.x + 10.0, shown.allow.y + 10.0);
    d.input(Input::MotionTo { x, y });
    let mut out = d.input(Input::Button { pressed: true }).1;
    out.extend(d.input(Input::Button { pressed: false }).1);
    assert!(asked(&out), "{out:?}");
}

fn settings() -> Option<Sender> {
    Some(Sender::App { app: "org.moxon-os.settings".into(), conn: 4 })
}

#[test]
fn only_tools_and_apps_granted_share_may_turn_sharing_on() {
    let mut d = desk();
    d.share_available(5901);
    let denied = d.call(share_call(1, settings(), "share_start", false));
    assert!(
        matches!(&denied[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
        "{denied:?}"
    );
    assert!(!d.share_wanted());
    grant(
        &mut d,
        1,
        json!([{"id": 1, "app": "org.moxon-os.settings", "capability": "share", "granted": 0, "by": "t"}]),
    );
    assert!(d.call(share_call(2, settings(), "share_start", false)).is_empty(), "waits for the backend");
    assert!(d.share_wanted());
    let not_streamed = d.call(share_call(3, settings(), "share_watch", false));
    assert!(matches!(&not_streamed[..], [Out::Respond { result: Err(_), .. }]), "{not_streamed:?}");
    // A tool may too.
    let watch = d.call(share_call(4, Some(Sender::Conn(9)), "share_watch", true));
    assert_eq!(watch, [Out::Part { id: 4, data: json!({"state": "off", "port": 5901}) }]);
}

#[test]
fn sharing_is_unavailable_until_the_backend_says_it_can() {
    let mut d = desk();
    let out = d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
    assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "unavailable"), "{out:?}");
    assert!(!d.share_wanted());
}

#[test]
fn a_viewer_is_asked_about_and_the_top_bar_stops_sharing() {
    let mut d = desk();
    d.share_available(5901);
    let tool = || Some(Sender::Conn(9));
    d.call(share_call(1, tool(), "share_start", false));
    d.share_started(Ok(()));
    let out = d.take_outs();
    assert!(matches!(&out[..], [Out::Respond { id: 1, result: Ok(_) }]), "{out:?}");
    assert_eq!(prop(&d, 25, "label"), "● Sharing");
    assert_eq!(prop(&d, 25, "hidden"), false);

    // A viewer connects: the trusted prompt asks, and it gets nothing yet.
    assert!(d.share_viewer_joined(7, "192.168.1.30:51234"));
    let list = d.draw_list();
    let top = list.layers.last().unwrap();
    assert!(top.texts.iter().any(|t| t.text == "Let another computer watch your screen?"));
    assert!(top.texts.iter().any(|t| t.text == "Connected to screen sharing from 192.168.1.30:51234"));
    assert!(d.take_share_verdicts().is_empty());
    // Enter refuses (Don't allow has the focus), and the address can't ask again soon.
    d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
    assert_eq!(d.take_share_verdicts(), [(7, false)]);
    assert!(d.scene.node(prompt::PROMPT).is_none());
    assert!(!d.share_viewer_joined(8, "192.168.1.30:51300"), "turned down a moment ago");
    assert!(d.scene.node(prompt::PROMPT).is_none());

    // Another computer, allowed.
    assert!(d.share_viewer_joined(9, "192.168.1.40:40000"));
    d.input(Input::Key { key: Key::Tab, mods: Mods::default() });
    d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
    assert_eq!(d.take_share_verdicts(), [(9, true)]);
    d.take_outs();
    assert_eq!(prop(&d, 25, "label"), "● Sharing, watched");

    // A viewer that leaves while being asked about takes its prompt with it.
    assert!(d.share_viewer_joined(10, "192.168.1.50:1"));
    d.share_viewer_left(10);
    assert!(d.scene.node(prompt::PROMPT).is_none());

    // The indicator stops sharing.
    let at = center(&mut d, 25);
    click(&mut d, at);
    assert!(!d.share_wanted());
    d.take_outs();
    assert_eq!(prop(&d, 25, "hidden"), true);
}

#[test]
fn stopping_sharing_takes_down_the_viewer_prompt_but_not_permds() {
    let mut d = desk();
    d.share_available(5901);
    d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
    d.share_started(Ok(()));
    d.call(prompt_call(2, perm()));
    assert!(d.share_viewer_joined(7, "10.0.0.2:5"));
    d.call(share_call(3, Some(Sender::Conn(9)), "share_stop", false));
    assert_eq!(d.prompts.len(), 1, "permd's prompt stays");
    let (_, out) = d.input(Input::Key { key: Key::Escape, mods: Mods::default() });
    assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"allow": false})) }]);
    assert!(d.scene.node(prompt::PROMPT).is_none(), "nothing left to ask");
}

#[test]
fn the_clipboard_is_shared_with_apps_and_bad_requests_get_errors() {
    let mut d = desk();
    grant(
        &mut d,
        1,
        json!([{"id": 1, "app": "org.example.test", "capability": "clipboard", "granted": 0, "by": "t"}]),
    );
    d.call(request(1, "set_clipboard", json!({"text": "copied", "doc": "d9"}), false));
    let out = d.call(request(2, "get_clipboard", Value::Null, false));
    assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"text": "copied", "doc": "d9"})) }]);
    // Styled text and a picture (by its blob) go along with the text.
    let image = json!({"blob": "0f".repeat(32), "mime": "image/jpeg", "width": 640, "height": 480});
    let item = json!({"text": "A cat", "html": "<p>A <b>cat</b></p>", "image": image});
    d.call(request(7, "set_clipboard", item.clone(), false));
    let out = d.call(request(8, "get_clipboard", Value::Null, false));
    assert_eq!(out, [Out::Respond { id: 8, result: Ok(item) }]);
    // A picture that isn't a blob's hash is refused, and the clipboard kept.
    let bad =
        json!({"text": "", "image": {"blob": "../etc/passwd", "mime": "image/png", "width": 1, "height": 1}});
    let out = d.call(request(9, "set_clipboard", bad, false));
    assert!(
        matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.message.contains("SHA-256")),
        "{out:?}"
    );
    assert_eq!(d.clipboard.text, "A cat");
    let err = |out: Vec<Out>| match &out[..] {
        [Out::Respond { result: Err(e), .. }] => e.message.clone(),
        other => panic!("{other:?}"),
    };
    assert!(err(d.call(request(3, "open_window", json!({"title": "x"}), false))).contains("streamed"));
    assert!(err(d.call(request(4, "commit", json!({"window": 5, "ops": []}), false))).contains("no window"));
    assert!(err(d.call(request(5, "explode", Value::Null, false))).contains("no method"));
    assert!(
        err(d.call(Call::Request {
            id: 6,
            from: None,
            method: "get_clipboard".into(),
            params: Value::Null,
            stream: false
        }))
        .contains("sender")
    );
}

#[test]
fn night_shift_tints_the_screen_and_redraws_it_until_it_settles() {
    use crate::night::Setting;
    let mut d = desk();
    let start = Instant::now();
    d.tick(start);
    assert_eq!(d.tint(), None, "off without a setting");
    let on = Setting::from_value(Some(&json!({"schedule": "always", "kelvin": 3400})));
    d.call(Call::NightShift { setting: on });
    d.scene.clear_dirty();
    d.tick(start);
    assert_eq!(d.tint(), Some(crate::night::warm(3400.0)));
    assert!(d.scene.is_dirty(), "the whole screen is drawn again");
    // Off again fades: it wakes for each step, and draws nothing once it's done.
    d.call(Call::NightShift { setting: Setting::default() });
    d.tick(start);
    assert!(d.next_wake(start) <= start + Duration::from_millis(50));
    d.tick(start + Duration::from_secs(2));
    assert_eq!(d.tint(), None);
    d.scene.clear_dirty();
    d.tick(start + Duration::from_secs(3));
    assert!(!d.scene.is_dirty());
}

#[test]
fn the_monitors_correction_is_off_until_asked_for_and_joins_night_shift() {
    use crate::monitor::{Monitor, Primaries, SRGB, then};
    let mut d = desk();
    let wide = Primaries { red: [0.68, 0.32], green: [0.265, 0.69], ..SRGB };
    let monitor = Monitor {
        maker: "GSM".into(),
        product: 1,
        serial: 0,
        name: Some("Wide".into()),
        primaries: Some(wide),
        gamma: None,
        bt2020: false,
        hdr: None,
    };
    let correction = monitor.correction().unwrap();
    d.set_monitor(Some(monitor));
    let out = d.call(request(1, "screen", Value::Null, false));
    let [Out::Respond { result: Ok(info), .. }] = &out[..] else { panic!("{out:?}") };
    assert_eq!(info["monitor"], json!({"name": "Wide", "correctable": true}));
    assert_eq!(d.tint(), None);
    d.scene.clear_dirty();
    d.call(Call::ColorCorrection { on: true });
    assert_eq!(d.tint(), Some(correction));
    assert!(d.scene.is_dirty());
    let warm = crate::night::Setting::from_value(Some(&json!({"schedule": "always", "kelvin": 3000})));
    d.call(Call::NightShift { setting: warm });
    d.tick(Instant::now());
    assert_eq!(d.tint(), Some(then(&crate::night::warm(3000.0), &correction)));
}

#[test]
fn brightness_keys_step_the_backlight_and_keep_the_setting() {
    use crate::input::MediaKey;
    let mut d = desk();
    let saved = |out: &[Out]| -> Vec<(String, Value)> {
        let to_db = |o: &Out| match o {
            Out::Request { to, method, params, .. } if to == "db" => {
                Some((method.to_string(), params.clone()))
            }
            _ => None,
        };
        out.iter().filter_map(to_db).collect()
    };
    let out = d.input(Input::Media(MediaKey::BrightnessUp)).1;
    assert!(saved(&out).is_empty(), "no backlight, nothing to set");
    d.set_panel(Some(71), true);
    let out = d.input(Input::Media(MediaKey::BrightnessUp)).1;
    let data = json!({"key": "display.brightness", "value": 75});
    assert_eq!(saved(&out), [("create".to_owned(), json!({"type": "Setting", "data": data}))]);
    assert_eq!(d.brightness(), Some(75));
    // The setting's document, once there is one, is changed.
    d.call(Call::Brightness { percent: Some(10), doc: Some("doc1".into()) });
    d.input(Input::Media(MediaKey::BrightnessDown));
    let out = d.input(Input::Media(MediaKey::BrightnessDown)).1;
    assert_eq!(saved(&out), [("update".to_owned(), json!({"id": "doc1", "patch": {"value": 5}}))]);
    // Without a setting, the backlight stays where it is.
    d.call(Call::Brightness { percent: None, doc: None });
    assert_eq!(d.brightness(), Some(5));
}

#[test]
fn screen_says_what_the_panel_can_do() {
    let mut d = desk();
    let info = |d: &mut Desktop| {
        let out = d.call(request(1, "screen", Value::Null, false));
        let [Out::Respond { result: Ok(info), .. }] = &out[..] else { panic!("{out:?}") };
        info.clone()
    };
    let plain = info(&mut d);
    assert_eq!((plain.get("brightness"), &plain["gamma"]), (None, &json!(false)));
    d.set_panel(Some(71), true);
    d.call(Call::Gamma { gamma: 1.2 });
    let laptop = info(&mut d);
    assert_eq!((&laptop["brightness"], &laptop["gamma"]), (&json!(71), &json!(true)));
    assert_eq!(d.gamma(), 1.2);
    assert_eq!(d.tint(), None, "the hardware's to do, not the shader's");
}

/// The `suspend` requests in `out`: their tokens, and whether the lid was closed.
fn suspends(out: &[Out]) -> Vec<(u64, bool)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { token, to, method, params } if to == "session" && method == "suspend" => {
                Some((*token, params["lid_closed"] == true))
            }
            _ => None,
        })
        .collect()
}

/// What `d` asks of session within `secs` from now, its lid reading as `closed`.
fn suspends_within(d: &mut Desktop, secs: u64, closed: Option<bool>) -> Vec<(u64, bool)> {
    let now = Instant::now();
    for tenth in 0..secs * 10 {
        d.tick_lid(now + Duration::from_millis(tenth * 100), |_| closed);
    }
    suspends(&d.take_outs())
}

#[test]
fn sleep_in_the_apps_menu_puts_a_laptop_to_sleep_and_only_the_screen_elsewhere() {
    for laptop in [false, true] {
        let mut d = desk();
        if laptop {
            d.set_suspends(false);
        }
        let out = click(&mut d, (20.0, 15.0));
        answer_apps(&mut d, &out);
        let at = super::pie::label(&mut d, MENU, "Sleep");
        click(&mut d, at);
        assert!(d.asleep(), "the screen goes dark first");
        let asked = suspends_within(&mut d, 2, Some(false));
        assert_eq!(asked.len(), usize::from(laptop), "asked for once");
        if let [(token, closed)] = asked[..] {
            assert!(!closed);
            d.call(Call::Reply { token, result: Ok(json!({"secs": 60})) });
            assert!(!d.asleep(), "awake again, so is the screen");
            assert!(suspends_within(&mut d, 60, Some(false)).is_empty());
        }
    }
}

#[test]
fn closing_the_lid_sleeps_and_opening_it_wakes_the_screen() {
    let mut d = desk();
    d.set_suspends(false);
    d.lid_moved(true);
    let asked = suspends_within(&mut d, 3, Some(true));
    let [(token, true)] = asked[..] else { panic!("{asked:?}") };
    assert!(d.asleep());
    // The lid opened, which is what woke it.
    d.lid_moved(false);
    assert!(!d.asleep());
    d.call(Call::Reply { token, result: Ok(json!({"secs": 60})) });
    assert!(!d.asleep());
    // A stale event says it's closed, but it reads as open.
    d.lid_moved(true);
    assert!(suspends_within(&mut d, 60, Some(false)).is_empty());
    assert!(!d.asleep());
}

#[test]
fn a_laptop_that_cant_sleep_doesnt_keep_trying() {
    let mut d = desk();
    d.set_suspends(false);
    d.lid_moved(true);
    let [(token, _)] = suspends_within(&mut d, 3, Some(true))[..] else { panic!() };
    let e = BusError { code: "unavailable".into(), message: "cannot sleep".into() };
    d.call(Call::Reply { token, result: Err(e) });
    assert!(d.asleep(), "nobody sees the screen");
    assert!(suspends_within(&mut d, 9, Some(true)).is_empty());
    assert_eq!(suspends_within(&mut d, 12, Some(true)).len(), 1);
}

#[test]
fn a_closed_lid_does_nothing_on_an_external_screen_until_unplugged() {
    let mut d = desk();
    d.set_suspends(true);
    d.lid_moved(true);
    assert!(suspends_within(&mut d, 60, Some(true)).is_empty());
    assert!(!d.asleep());
    let battery = |plugged_in| {
        Call::Battery(Some(crate::battery::Shown {
            percent: 50,
            icon: "battery-medium",
            class: "battery",
            plugged_in,
        }))
    };
    d.call(battery(true));
    assert!(suspends_within(&mut d, 60, Some(true)).is_empty());
    d.call(battery(false));
    assert_eq!(suspends_within(&mut d, 3, Some(true)).len(), 1);
}

/// A laptop on battery that sleeps after 15 minutes alone, and what it asks the services
/// `mins` from now: tokens, by service.
fn left_alone(d: &mut Desktop, mins: u64, logged_in: bool) -> Vec<(String, u64)> {
    d.tick_idle(Instant::now() + Duration::from_secs(mins * 60), || logged_in);
    let asked = d.take_outs().into_iter().filter_map(|o| match o {
        Out::Request { token, to, .. } if token != 0 => Some((to, token)),
        _ => None,
    });
    asked.collect()
}

fn on_battery() -> Desktop {
    let mut d = desk();
    d.set_suspends(false);
    d.call(Call::Battery(Some(crate::battery::Shown {
        percent: 50,
        icon: "battery-medium",
        class: "battery",
        plugged_in: false,
    })));
    d.call(Call::SleepAfter { after: None });
    d.take_outs();
    d
}

#[test]
fn a_laptop_left_alone_on_battery_sleeps_though_its_screen_never_does() {
    let mut d = on_battery();
    assert!(left_alone(&mut d, 14, false).is_empty());
    // Before it's due, it wasn't time; the answers are judged by the clock.
    d.call(Call::IdleSleep { after: Some(Duration::ZERO) });
    let asked = left_alone(&mut d, 1, false);
    let to: Vec<&str> = asked.iter().map(|(to, _)| to.as_str()).collect();
    assert_eq!(to, ["backup", "import", "sched"]);
    assert!(left_alone(&mut d, 2, false).is_empty(), "asked once");
    for (_, token) in asked {
        assert!(!d.asleep());
        d.call(Call::Reply { token, result: Ok(json!({})) });
    }
    assert!(d.asleep(), "the screen goes dark first");
    let [(token, false)] = suspends_within(&mut d, 2, Some(false))[..] else { panic!() };
    d.call(Call::Reply { token, result: Ok(json!({"secs": 60})) });
    assert!(!d.asleep(), "a key woke it");
}

/// A laptop put to sleep by its lid, or else the Apps menu.
fn put_to_sleep(shut: bool) -> Desktop {
    let mut d = desk();
    d.set_suspends(false);
    d.call(Call::SleepAfter { after: None });
    if shut {
        d.lid_moved(true);
    } else {
        d.sleep_machine();
    }
    d
}

/// Tick `d`'s lid for `secs` from `from`, schedd saying the next alarm is `alarm_in` seconds
/// from now, and then that it
/// has gone off. Returns the seconds after `from` it asked session for sleep, and when to wake.
fn sleeps_with_alarm(
    d: &mut Desktop,
    from: Instant,
    secs: u64,
    shut: bool,
    alarm_in: Option<u64>,
) -> Option<(u64, Option<u64>)> {
    let wall = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64;
    let mut wakeups: Vec<Value> = alarm_in.iter().map(|s| json!({"at": wall + s * 1000})).collect();
    for tenth in 0..secs * 10 {
        d.tick_lid(from + Duration::from_millis(tenth * 100), |_| Some(shut));
        for out in d.take_outs() {
            let Out::Request { token, to, method, params } = out else { continue };
            if to == "sched" {
                assert_eq!((method.as_str(), &params), ("list", &json!({"all": true})));
                d.call(Call::Reply { token, result: Ok(json!({"wakeups": std::mem::take(&mut wakeups)})) });
            } else if method == "suspend" {
                return Some((tenth / 10, params["wake_after"].as_u64()));
            }
        }
    }
    None
}

#[test]
fn a_laptop_put_to_sleep_wakes_for_an_alarm_and_sleeps_on_after_it() {
    for (shut, ring) in [(true, 300), (false, 600)] {
        let mut d = put_to_sleep(shut);
        let now = Instant::now();
        let (_, wake) = sleeps_with_alarm(&mut d, now, 5, shut, Some(200)).expect("sleeps");
        let wake = wake.expect("a time to wake at");
        assert!((138..=140).contains(&wake), "a minute ahead: {wake}");
        // The clock doesn't move here, so it's told of an alarm that's near by now.
        let soon = d.wall_ms() + 60_000;
        d.idle.set_alarm(&json!({"wakeups": [{"at": soon}]}));
        d.suspended(Ok(json!({"secs": wake, "timed": true})), Some(shut), now);
        assert!(d.asleep(), "the screen stays dark");
        let (after, wake) = sleeps_with_alarm(&mut d, now, 900, shut, None).expect("sleeps on");
        assert!((ring + 58..=ring + 62).contains(&after), "once it has rung a while: {after}");
        assert_eq!(wake, None, "nothing else is set");
        assert!(d.asleep());
    }
}

#[test]
fn an_alarm_about_to_ring_as_the_lid_closes_is_waited_for() {
    let mut d = put_to_sleep(true);
    let now = Instant::now();
    let (after, _) = sleeps_with_alarm(&mut d, now, 900, true, Some(120)).expect("sleeps, later");
    assert!((418..=423).contains(&after), "two minutes, and five of ringing: {after}");
}

#[test]
fn opening_the_lid_to_an_alarm_wakes_the_screen_for_good() {
    let mut d = put_to_sleep(true);
    let now = Instant::now();
    assert_eq!(sleeps_with_alarm(&mut d, now, 60, true, Some(30)), None, "waiting for it");
    d.lid_moved(false);
    assert!(!d.asleep(), "to stop or snooze it");
    assert_eq!(sleeps_with_alarm(&mut d, now, 900, false, None), None);
}

#[test]
fn a_laptop_sleeps_though_schedd_doesnt_answer() {
    let mut d = put_to_sleep(true);
    assert_eq!(suspends_within(&mut d, 3, Some(true)).len(), 1);
}

#[test]
fn what_a_laptop_is_doing_keeps_it_awake() {
    use protocol::audio::PlayState;
    let audio = |state| {
        let status = json!({"state": state, "queue": [], "position": 0.0, "at": 0, "volume": 1.0,
            "shuffle": false, "repeat": "off"});
        Call::Audio(Some(serde_json::from_value(status).expect("a status")))
    };
    let mut d = on_battery();
    assert!(left_alone(&mut d, 20, true).is_empty(), "someone's logged in");
    assert_eq!(left_alone(&mut d, 22, false).len(), 3, "until they've gone");

    let mut d = on_battery();
    d.call(audio(json!(PlayState::Playing)));
    assert!(left_alone(&mut d, 20, false).is_empty());
    d.call(audio(json!(PlayState::Paused)));
    assert!(left_alone(&mut d, 14, false).is_empty(), "counted from when it stopped");
    assert_eq!(left_alone(&mut d, 16, false).len(), 3);

    let mut d = on_battery();
    d.share_available(5900);
    d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
    assert!(left_alone(&mut d, 20, false).is_empty());
}

#[test]
fn only_a_laptop_on_battery_sleeps_by_itself() {
    let mut d = desk();
    d.set_suspends(false);
    assert!(left_alone(&mut d, 600, false).is_empty(), "plugged in");
    let mut d = on_battery();
    d.call(Call::IdleSleep { after: None });
    assert!(left_alone(&mut d, 600, false).is_empty(), "never");
    let mut d = on_battery();
    d.lid = None;
    assert!(left_alone(&mut d, 600, false).is_empty(), "it can't sleep");
}

/// A battery at `percent`, running down or charging.
fn a_battery(percent: u8, plugged_in: bool) -> protocol::sysmon::Battery {
    use protocol::sysmon::BatteryState::{Charging, Discharging};
    protocol::sysmon::Battery {
        percent,
        state: if plugged_in { Charging } else { Discharging },
        plugged_in,
        secs_left: None,
        watts: None,
        health: None,
        cycles: None,
    }
}

/// Follow `d`'s own clock for `secs` from `from`, its battery at `battery` whenever it
/// asks. Returns the methods it asked session for, and when it's done.
fn live(
    d: &mut Desktop,
    from: Instant,
    secs: u64,
    battery: Option<protocol::sysmon::Battery>,
) -> (Vec<String>, Instant) {
    let mut asked = Vec::new();
    for s in 0..secs {
        let now = from + Duration::from_secs(s);
        d.tick_battery(now);
        d.tick_lid(now, |_| None);
        for out in d.take_outs() {
            match out {
                Out::Request { to, method, .. } if to == "sysmon" && method == "battery" => {
                    d.battery_read(battery.as_ref(), now);
                }
                Out::Request { to, method, .. } if to == "session" => asked.push(method),
                _ => {}
            }
        }
    }
    asked.extend(d.take_outs().into_iter().filter_map(|o| match o {
        Out::Request { to, method, .. } if to == "session" => Some(method),
        _ => None,
    }));
    (asked, from + Duration::from_secs(secs))
}

/// A laptop whose battery came down to 5%, its warning read.
fn a_low_laptop() -> Desktop {
    let mut d = desk();
    d.set_restarts(true);
    d.set_suspends(false);
    for p in (5..=30).rev() {
        d.battery_read(Some(&a_battery(p, false)), Instant::now());
    }
    assert!(matches!(d.prompts.front(), Some(Ask::LowBattery { percent: 10 })));
    d.answer_prompt(prompt::Choice::Allow);
    assert!(d.prompts.is_empty());
    d
}

#[test]
fn a_battery_running_out_shuts_the_device_down_after_a_countdown() {
    let mut d = a_low_laptop();
    d.call(Call::Battery(Some(crate::battery::shown(&a_battery(4, false)))));
    let (asked, now) = live(&mut d, Instant::now(), 60, Some(a_battery(4, false)));
    assert!(asked.is_empty(), "{asked:?}");
    assert!(matches!(d.prompts.front(), Some(Ask::EmptyBattery)));
    // Putting the note away doesn't stop it, nor does closing the lid put it to sleep.
    d.answer_prompt(prompt::Choice::Allow);
    d.lid_moved(true);
    let (asked, _) = live(&mut d, now, 30, Some(a_battery(4, false)));
    assert_eq!(asked[..1], ["shutdown"], "{asked:?}");
}

#[test]
fn the_charger_stops_the_countdown_and_takes_its_note_away() {
    let mut d = a_low_laptop();
    d.call(Call::Battery(Some(crate::battery::shown(&a_battery(4, false)))));
    let (_, now) = live(&mut d, Instant::now(), 40, Some(a_battery(4, false)));
    assert!(matches!(d.prompts.front(), Some(Ask::EmptyBattery)));
    d.call(Call::Battery(Some(crate::battery::shown(&a_battery(4, true)))));
    let (asked, _) = live(&mut d, now, 200, Some(a_battery(4, true)));
    assert!(asked.is_empty(), "{asked:?}");
    assert!(d.prompts.is_empty());
}

#[test]
fn asleep_it_looks_at_the_battery_each_hour_and_sleeps_on() {
    let mut d = a_low_laptop();
    d.call(Call::Battery(Some(crate::battery::shown(&a_battery(5, false)))));
    d.take_outs();
    d.low_battery.reading();
    d.lid_moved(true);
    let mut t = Instant::now();
    let woke = |d: &mut Desktop, t| {
        d.suspended(Ok(json!({"secs": 3600, "timed": true})), None, t);
        assert!(d.asleep(), "the screen stays dark");
    };
    let (asked, now) = live(&mut d, t, 5, Some(a_battery(5, false)));
    assert_eq!(asked, ["suspend"]);
    t = now;
    woke(&mut d, t);
    let (asked, now) = live(&mut d, t, 9, Some(a_battery(5, false)));
    assert_eq!(asked, ["suspend"], "still enough");
    t = now;
    woke(&mut d, t);
    let (asked, _) = live(&mut d, t, 85, Some(a_battery(3, false)));
    assert_eq!(asked, ["shutdown"], "not left to run flat");
}

#[test]
fn a_look_at_the_battery_ends_the_sleep_if_someone_is_there() {
    let mut d = a_low_laptop();
    d.sleep_machine();
    let (asked, t) = live(&mut d, Instant::now(), 3, None);
    assert_eq!(asked, ["suspend"]);
    d.suspended(Ok(json!({"secs": 3600, "timed": true})), None, t);
    d.wake();
    let (asked, _) = live(&mut d, t, 60, Some(a_battery(5, false)));
    assert!(asked.is_empty(), "{asked:?}");
    assert!(!d.asleep());
}
