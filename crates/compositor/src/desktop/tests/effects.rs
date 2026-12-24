//! The desktop background and the snow.

use super::*;

/// A radial gradient's rings fill the screen round its middle, drawn by the
/// backdrop; going back to straight bands, or another kind, leaves none behind.
#[test]
fn a_radial_gradient_background_rings_the_middle_of_the_screen() {
    use crate::scene::{Extent, GradientShape};
    let mut d = desk();
    for (shape, circle) in [("circle", true), ("ellipse", false)] {
        background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "shape": shape}));
        let q = desktop_quad(&mut d);
        let want = GradientShape::Radial {
            circle,
            center: [crate::scene::Length::fraction(0.5); 2],
            size: Extent::FarthestCorner,
        };
        assert_eq!(q.gradient.expect("a gradient").shape, want);
        let list = d.draw_list();
        assert!(crate::render::backdrop(&list, (1280, 800), 1.0).is_some(), "the backdrop's rings draw it");
    }
    background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "angle": 90}));
    assert_eq!(desktop_quad(&mut d).gradient.unwrap().shape, GradientShape::Linear { angle: 90.0 });
    background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "shape": "circle"}));
    background(&mut d, json!({"kind": "drift", "palette": "ocean"}));
    assert!(
        matches!(desktop_quad(&mut d).gradient.unwrap().shape, GradientShape::Linear { .. }),
        "drift is straight"
    );
}

#[test]
fn choosing_a_colour_or_a_gradient_changes_the_desktop_at_once() {
    let mut d = desk();
    d.scene.clear_dirty();
    background(&mut d, json!({"kind": "color", "color": "#336699"}));
    assert!(d.scene.is_dirty());
    let q = desktop_quad(&mut d);
    assert_eq!((q.color, q.gradient), (crate::scene::Rgba([0x33, 0x66, 0x99, 255]), None));

    background(
        &mut d,
        json!({"kind": "gradient", "colors": ["#000000", "#ff0000", "#ffffff"], "stops": [0, 0.2, 1], "angle": 90}),
    );
    let g = desktop_quad(&mut d).gradient.expect("a gradient");
    assert_eq!(g.stops(1.0).len(), 3);
    assert_eq!(g.stops(1.0)[1].at, 0.2);
    assert_eq!(g.shape, crate::scene::GradientShape::Linear { angle: 90.0 }, "to the right");

    // No setting: the theme's gradient, as before.
    d.call(Call::Background { value: None });
    let theme = desktop_quad(&mut d);
    assert!(theme.gradient.is_some());
    assert_eq!(theme.color, d.scene.style(DESKTOP).resolve("$desktop").unwrap());
    let list = d.draw_list();
    assert_eq!((list.particles, list.backdrop_damage), (None, None), "a still background is still");
    // The menu bar's clock wakes it at the next minute, as little as a second
    // away; frames would be 16 ms apart.
    let now = Instant::now();
    assert!(d.next_wake(now) >= now + Duration::from_millis(500), "and wants no frames");
}

#[test]
fn a_photo_background_is_an_image_over_the_desktop_the_compositor_fetches() {
    let mut d = desk();
    let hash = "ab".repeat(32);
    let mut out = d.call(Call::Background {
        value: Some(json!({"kind": "photo", "blob": hash, "fit": "contain", "fill": "#102030"})),
    });
    let node = d.scene.node(DESKTOP_PHOTO).expect("an image node");
    assert_eq!(node.kind, NodeKind::Image);
    assert_eq!(node.props.get("fit"), Some(&json!("contain")));
    assert_eq!((num(&node.props, "w", 0.0), num(&node.props, "h", 0.0)), (1280.0, 800.0));
    assert_eq!(d.scene.top_level()[..2], [DESKTOP, DESKTOP_PHOTO], "just over the desktop");
    assert_eq!(desktop_quad(&mut d).color, crate::scene::Rgba([0x10, 0x20, 0x30, 255]), "on the fill");
    d.relayout();
    out.extend(d.take_outs());
    assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: None }), "{out:?}");

    // The screen growing grows it.
    d.scene.apply_all(demo::resize(1600.0, 900.0));
    d.tick(Instant::now());
    let p = &d.scene.node(DESKTOP_PHOTO).unwrap().props;
    assert_eq!((num(p, "w", 0.0), num(p, "h", 0.0)), (1600.0, 900.0));

    background(&mut d, json!({"kind": "color", "color": "#000000"}));
    assert!(d.scene.node(DESKTOP_PHOTO).is_none(), "another kind takes it away");
}

#[test]
fn a_background_whose_picture_is_gone_is_the_themes_until_it_changes() {
    let (day, night) = ("ab".repeat(32), "cd".repeat(32));
    let globe = json!({"kind": "globe", "day": {"$blob": day}, "night": {"$blob": night}});
    let failed = |hash: &str, why: &str| Call::Blob { hash: hash.into(), app: None, result: Err(why.into()) };
    let mut d = desk();
    let theme = desktop_quad(&mut d);

    background(&mut d, globe.clone());
    d.call(failed(&night, "no_such_service: db"));
    assert!(d.scene.node(DESKTOP_PHOTO).is_some(), "the database was only away");
    d.call(failed(&"ef".repeat(32), "not_found: no blob"));
    assert!(d.scene.node(DESKTOP_PHOTO).is_some(), "another picture's");
    d.call(failed(&night, "not_found: no blob"));
    assert!(d.scene.node(DESKTOP_PHOTO).is_none());
    assert_eq!(desktop_quad(&mut d), theme);

    background(&mut d, globe);
    assert!(d.scene.node(DESKTOP_PHOTO).is_some(), "the setting again tries again");
}

#[test]
fn the_globe_is_a_shader_node_over_the_desktop_lit_by_the_sun_now() {
    let mut d = desk();
    let (day, night) = ("ab".repeat(32), "cd".repeat(32));
    // 2026-12-21 20:50 UTC, the solstice: the sun over the Tropic of Capricorn.
    let wall = std::time::UNIX_EPOCH + Duration::from_secs(1_797_886_200);
    d.hold_time(wall, 0.0);
    let mut out = d.call(Call::Background {
        value: Some(json!({"kind": "globe", "day": day, "night": night, "lat": 10, "lon": -120})),
    });
    let node = d.scene.node(DESKTOP_PHOTO).expect("a shader node");
    assert_eq!(node.kind, NodeKind::Shader);
    assert_eq!(node.props.get("effect"), Some(&json!("globe")));
    assert_eq!(
        (node.props.get("blob"), node.props.get("backdrop")),
        (Some(&json!(day)), Some(&json!(night)))
    );
    // A square in the middle of the 1280x800 screen, 0.84 of its height.
    let at = ["x", "y", "w", "h"].map(|k| num(&node.props, k, 0.0));
    assert_eq!(at, [304.0, 64.0, 672.0, 672.0]);
    let params = node.props.get("params").expect("its parameters").clone();
    assert!((params["sun_lat"].as_f64().unwrap() + 23.44).abs() < 0.05, "{params}");
    assert_eq!((params["view_lat"].as_f64(), params["view_lon"].as_f64()), (Some(10.0), Some(-120.0)));
    assert_eq!(d.scene.top_level()[..2], [DESKTOP, DESKTOP_PHOTO], "just over the desktop");
    d.relayout();
    out.extend(d.take_outs());
    for hash in [&day, &night] {
        assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: None }), "{out:?}");
    }

    // As its clock moves (every GLOBE_RATE; a held one by its seconds), it looks
    // at the time again: an hour on, the sun is 15° west.
    d.hold_time(wall + Duration::from_secs(3600), 10.0);
    d.tick(Instant::now());
    let later = d.scene.node(DESKTOP_PHOTO).unwrap().props.get("params").cloned().unwrap();
    let west = params["sun_lon"].as_f64().unwrap() - later["sun_lon"].as_f64().unwrap();
    assert!((west - 15.0).abs() < 0.01, "{west}");

    background(&mut d, json!({"kind": "color", "color": "#000000"}));
    assert!(d.scene.node(DESKTOP_PHOTO).is_none(), "another kind takes it away");
}

#[test]
fn the_globe_faces_where_the_user_is() {
    let mut d = desk();
    d.hold_time(std::time::UNIX_EPOCH + Duration::from_secs(1_797_886_200), 0.0);
    background(&mut d, json!({"kind": "globe", "day": "ab".repeat(32), "night": "cd".repeat(32)}));
    let view = |d: &Desktop| {
        let p = d.scene.node(DESKTOP_PHOTO).unwrap().props.get("params").cloned().unwrap();
        (p["view_lat"].as_f64().unwrap() as f32, p["view_lon"].as_f64().unwrap() as f32)
    };
    // The time zone's city, at once.
    d.call(Call::TimeZone { name: Some("Europe/Paris".into()) });
    assert_eq!(view(&d), (48.8667, 2.3333));
    // Settings > Location's place wins over it.
    d.call(Call::Location { at: Some((44.05, -123.09)) });
    assert_eq!(view(&d), (44.05, -123.09));
    d.call(Call::Location { at: None });
    assert_eq!(view(&d), (48.8667, 2.3333), "back to the zone's city");
}

#[test]
fn the_globe_turning_damages_only_where_the_desktop_shows() {
    let mut d = desk();
    let wall = std::time::UNIX_EPOCH + Duration::from_secs(1_797_886_200);
    d.hold_time(wall, 0.0);
    background(&mut d, json!({"kind": "globe", "day": "ab".repeat(32), "night": "cd".repeat(32)}));
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    let list = d.draw_list();
    assert!(list.backdrop_damage.is_some(), "where the desktop shows");
    let body = list
        .layers
        .iter()
        .find(|l| l.key.0 == frame)
        .unwrap()
        .quads
        .iter()
        .filter(|q| !q.is_shadow())
        .map(|q| q.rect)
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap();
    let middle = Rect { x: body.x + 20.0, y: body.y + 40.0, w: body.w - 40.0, h: body.h - 60.0 };
    let t0 = Instant::now();
    d.tick(t0);
    let before = d.draw_list();
    d.hold_time(wall + Duration::from_secs(60), 10.0);
    d.tick(t0 + background::GLOBE_RATE);
    let rects = crate::damage::diff(&before, &d.draw_list()).unwrap();
    assert!(!rects.is_empty(), "the globe turned");
    assert!(rects.iter().all(|r| r.intersect(&middle).is_empty()), "not under the window: {rects:?}");
}

#[test]
fn a_background_set_before_the_desktop_exists_waits_for_it() {
    let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
    background(&mut d, json!({"kind": "color", "color": "#336699"}));
    d.scene.apply_all(demo::build(1280.0, 800.0, 0));
    d.set_screen(1280.0, 800.0);
    d.tick(Instant::now());
    assert_eq!(desktop_quad(&mut d).color, crate::scene::Rgba([0x33, 0x66, 0x99, 255]));
}

#[test]
fn a_drifting_gradient_changes_at_its_rate_and_damages_only_the_desktop() {
    let mut d = desk();
    background(&mut d, json!({"kind": "drift", "palette": "ocean", "speed": "fast"}));
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    let list = d.draw_list();
    let shows = list.backdrop_damage.clone().expect("where the desktop shows");
    let layer = list.layers.iter().find(|l| l.key.0 == frame).expect("the window's layer");
    let body = layer
        .quads
        .iter()
        .filter(|q| !q.is_shadow())
        .map(|q| q.rect)
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap();
    let middle = Rect { x: body.x + 20.0, y: body.y + 40.0, w: body.w - 40.0, h: body.h - 60.0 };
    assert!(shows.iter().all(|r| r.intersect(&middle).is_empty()), "not under the window: {shows:?}");
    assert!(!shows.is_empty());

    let t0 = Instant::now();
    d.tick(t0);
    assert!(d.next_wake(t0) <= t0 + background::DRIFT_RATE);
    let before = desktop_quad(&mut d).gradient;
    d.scene.clear_dirty();
    d.tick(t0 + background::DRIFT_RATE / 2);
    assert!(!d.scene.is_dirty(), "not due yet");
    d.tick(t0 + background::DRIFT_RATE);
    assert!(d.scene.is_dirty());
    assert_ne!(desktop_quad(&mut d).gradient, before, "it moved on");

    // What that change damages: the desktop that shows, not the window.
    let before = d.draw_list();
    d.tick(t0 + background::DRIFT_RATE * 2);
    let rects = crate::damage::diff(&before, &d.draw_list()).unwrap();
    assert!(!rects.is_empty());
    assert!(rects.iter().all(|r| r.intersect(&middle).is_empty()), "{rects:?}");
}

#[test]
fn an_animated_background_pauses_with_reduce_motion_asleep_and_covered() {
    let mut d = desk();
    background(&mut d, json!({"kind": "drift"}));
    d.draw_list();
    let t0 = Instant::now();
    d.tick(t0);
    let soon = |d: &Desktop, at: Instant| d.next_wake(at) <= at + background::DRIFT_RATE;
    assert!(soon(&d, t0));
    let moves = |d: &mut Desktop, at: Instant| {
        let before = desktop_quad(d).gradient;
        d.tick(at);
        desktop_quad(d).gradient != before
    };
    let mut t = t0;
    let mut step = || {
        t += background::DRIFT_RATE;
        t
    };

    d.call(Call::ReduceMotion { on: true });
    let at = step();
    assert!(!moves(&mut d, at), "reduce motion stops it");
    assert!(!soon(&d, at), "and its frames");
    d.call(Call::ReduceMotion { on: false });
    let at = step();
    d.tick(at);
    let at = step();
    assert!(moves(&mut d, at), "and it carries on");

    // A maximized window hides the whole desktop.
    open(&mut d, 1, json!([]));
    d.maximize_top();
    // Once it's done zooming (the desktop shows around it while it does).
    let mut at = step();
    d.tick(at);
    let zoomed = at + crate::anim::WINDOW_ZOOM * 2;
    while at < zoomed {
        at = step();
        d.tick(at);
    }
    let shows: f32 = d.draw_list().backdrop_damage.unwrap().iter().map(Rect::area).sum();
    assert!(shows < COVERED * 1280.0 * 800.0, "next to nothing of it shows: {shows}");
    let at = step();
    assert!(!moves(&mut d, at));
    assert!(!soon(&d, at));
    d.maximize_top();
    d.draw_list();
    // Shrinking back (its zoom starts at the next frame, and is done by the one
    // after), the desktop shows again.
    for _ in 0..2 {
        let at = step();
        d.tick(at);
        d.draw_list();
    }
    assert_eq!(d.background_paused(), None);
    let at = step();
    d.tick(at);
    let at = step();
    assert!(moves(&mut d, at), "restored, it moves again");

    d.take_outs();
    sleep_past_grace(&mut d);
    let at = step();
    assert!(!moves(&mut d, at), "asleep, it stops");
}

#[test]
fn the_inspector_sees_what_the_background_costs_and_why_it_paused() {
    let mut d = desk();
    let report = |d: &mut Desktop| -> protocol::scene::InspectBackgroundResult {
        d.take_outs();
        serde_json::from_value(answer(&d.call(tool(1, "inspect_background", json!({}))))).unwrap()
    };
    let still = report(&mut d);
    assert_eq!((still.kind.as_str(), still.rate, still.paused, still.frames), ("theme", None, None, 0));

    background(&mut d, json!({"kind": "snow"}));
    d.draw_list();
    let t0 = Instant::now();
    d.tick(t0);
    d.drew_frame(Instant::now(), Duration::from_millis(5));
    assert_eq!(report(&mut d).frames, 0, "a frame before it moved isn't its");
    d.tick(t0 + background::SNOW_RATE);
    d.drew_frame(Instant::now(), Duration::from_millis(20));
    d.drew_frame(Instant::now(), Duration::from_millis(7));
    let r = report(&mut d);
    assert_eq!(
        (r.kind.as_str(), r.paused.as_deref(), r.frames),
        ("snow", None, 1),
        "only the frame it moved in"
    );
    assert!((r.rate.unwrap() - 1.0 / background::SNOW_RATE.as_secs_f64()).abs() < 1e-9, "{r:?}");
    assert!((r.frame_ms - 20.0).abs() < 1e-9 && (r.share - 0.02).abs() < 1e-9, "{r:?}");

    d.call(Call::ReduceMotion { on: true });
    assert_eq!(report(&mut d).paused.as_deref(), Some("reduce motion is on"));
    d.call(Call::ReduceMotion { on: false });
    open(&mut d, 1, json!([]));
    d.maximize_top();
    // Once it's done zooming (the desktop shows around it while it does).
    let t1 = t0 + background::SNOW_RATE + Duration::from_secs(1);
    d.tick(t1);
    d.tick(t1 + crate::anim::WINDOW_ZOOM * 2);
    d.draw_list();
    assert_eq!(report(&mut d).paused.as_deref(), Some("windows cover the desktop"));
    // A still background is never paused, covered or not.
    background(&mut d, json!({"kind": "color", "color": "#336699"}));
    assert_eq!(report(&mut d).paused, None);
}

#[test]
fn snow_falls_in_the_draw_list_at_its_rate() {
    let mut d = desk();
    background(&mut d, json!({"kind": "snow", "density": "heavy", "speed": "slow"}));
    let list = d.draw_list();
    let p = list.particles.expect("snow");
    assert_eq!((p.time, p.per_megapixel), (0.0, background::Density::Heavy.per_megapixel()));
    assert!(desktop_quad(&mut d).gradient.is_some(), "over a night sky");
    let t0 = Instant::now();
    d.tick(t0);
    assert!(d.next_wake(t0) <= t0 + background::SNOW_RATE);
    d.scene.clear_dirty();
    d.tick(t0 + background::SNOW_RATE);
    assert!(d.scene.is_dirty(), "a frame follows");
    let p = d.draw_list().particles.unwrap();
    assert!((p.time - background::SNOW_RATE.as_secs_f32() * 0.5).abs() < 1e-4, "slow is half speed: {p:?}");
}

/// Heavy, fast snow for `seconds` of the desktop's clock from `t0`, a step at
/// a time; returns the time it got to.
fn snow_for(d: &mut Desktop, t0: Instant, seconds: f32) -> Instant {
    let mut t = t0;
    while t < t0 + Duration::from_secs_f32(seconds) {
        d.tick(t);
        t += background::SNOW_RATE;
    }
    t
}

fn heavy_snow(d: &mut Desktop) {
    background(d, json!({"kind": "snow", "density": "heavy", "speed": "fast"}));
    d.draw_list();
}

fn cap_of(d: &Desktop, frame: NodeId) -> Option<&Cap> {
    d.snow_caps.get(&frame).map(|(c, _)| c)
}

#[test]
fn snow_settles_on_a_windows_top_while_it_snows() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(&mut d, frame, 300.0, 300.0, 500.0);
    heavy_snow(&mut d);
    let t = snow_for(&mut d, Instant::now(), 20.0);
    let cap = cap_of(&d, frame).expect("a cap").clone();
    assert_eq!(cap.heights().len(), 125, "as wide as the window");
    assert!(cap.area() > 500.0, "snow settled: {}", cap.area());
    // What osctl and the Inspector see.
    d.take_outs();
    let r: protocol::scene::InspectBackgroundResult =
        serde_json::from_value(answer(&d.call(tool(9, "inspect_background", json!({}))))).unwrap();
    let settled = r.settled.expect("settled snow");
    assert_eq!(settled.windows, 1);
    assert!((settled.area - f64::from(cap.area())).abs() < 1e-3);
    // A still background settles none, and what had melts away.
    background(&mut d, json!({"kind": "color", "color": "#336699"}));
    let t = snow_for(&mut d, t, 1.0);
    let melting = cap_of(&d, frame).expect("melting, not gone at once").area();
    assert!(melting < cap.area(), "{melting} of {}", cap.area());
    assert!(d.tick(t), "it wants frames while it melts");
    assert_eq!(d.next_wake(t), t + Duration::from_millis(16));
    let t = snow_for(&mut d, t, 3.0);
    assert!(d.snow_caps.is_empty());
    assert!(d.next_wake(t) > t + Duration::from_millis(16));
}

#[test]
fn turning_settling_off_melts_the_caps_but_the_snow_falls_on() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(&mut d, frame, 300.0, 300.0, 500.0);
    heavy_snow(&mut d);
    let t = snow_for(&mut d, Instant::now(), 10.0);
    assert!(cap_of(&d, frame).unwrap().area() > 0.0);
    d.fill_snow_caps();
    let settled = cap_of(&d, frame).unwrap().area();
    let falling = d.background_clock.seconds();
    background(&mut d, json!({"kind": "snow", "density": "heavy", "speed": "fast", "settle": false}));
    assert_eq!(d.background_clock.seconds(), falling, "the snow's clock isn't reset");
    let t = snow_for(&mut d, t, 1.0);
    assert!(cap_of(&d, frame).unwrap().area() < settled, "melting");
    snow_for(&mut d, t, 4.0);
    assert!(d.snow_caps.is_empty(), "melted, and none settles");
}

/// A window with a full cap, at 300, 300, 500 wide.
fn capped(d: &mut Desktop) -> NodeId {
    let window = open(d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(d, frame, 300.0, 300.0, 500.0);
    d.relayout();
    d.fill_snow_caps();
    frame
}

#[test]
fn minimizing_a_window_bursts_its_snow_off() {
    let mut d = desk();
    let frame = capped(&mut d);
    d.minimize_top();
    assert!(cap_of(&d, frame).is_none());
    assert!(d.flying_snow() > 0);
}

#[test]
fn closing_a_window_bursts_its_snow_off() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    d.call(Call::Cancel { id: 1 });
    assert!(cap_of(&d, frame).is_none());
    assert!(d.flying_snow() > 0);
}

#[test]
fn with_reduce_motion_a_closing_windows_snow_fades_with_it() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    d.call(Call::Cancel { id: 1 });
    assert_eq!(d.flying_snow(), 0);
    // Its layer fades with the window's ghost, then it's forgotten.
    let t = Instant::now();
    d.tick(t);
    d.tick(t + Duration::from_millis(30));
    let list = d.draw_list();
    let effect = |key| list.layers.iter().find(|l| l.key == key).map(|l| l.effect);
    if let Some(e) = effect((frame, 0)) {
        assert_eq!(effect((frame, CAP_PART)), Some(e));
    }
    d.tick(t + Duration::from_secs(3));
    d.draw_list();
    assert!(d.snow_caps.is_empty());
}

#[test]
fn narrowing_a_window_spills_its_snow_off_the_end_as_it_goes() {
    let mut d = desk();
    let frame = capped(&mut d);
    let full = cap_of(&d, frame).unwrap().area();
    place(&mut d, frame, 300.0, 300.0, 300.0);
    d.draw_list();
    let left = cap_of(&d, frame).unwrap();
    assert_eq!(left.heights().len(), 75);
    assert!(left.area() < full * 0.7);
    assert!(d.flying_snow() > 0, "spilled at once, not at the next snowfall step");
    // Widened again, it spills nothing.
    let flying = d.flying_snow();
    place(&mut d, frame, 300.0, 300.0, 500.0);
    d.draw_list();
    assert_eq!(d.flying_snow(), flying);
}

#[test]
fn with_reduce_motion_spilled_snow_just_goes() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let frame = capped(&mut d);
    place(&mut d, frame, 300.0, 300.0, 300.0);
    d.draw_list();
    assert_eq!(cap_of(&d, frame).unwrap().heights().len(), 75);
    d.minimize_top();
    assert_eq!(d.flying_snow(), 0);
}

#[test]
fn snow_settles_only_where_no_other_window_is_over_the_edge() {
    let mut d = desk();
    let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    // b, on top, holds a's top edge from 200 to 600; a, under it, holds b's
    // edge nowhere (b's top is above a's).
    place(&mut d, fa, 200.0, 400.0, 800.0);
    place(&mut d, fb, 100.0, 200.0, 500.0);
    heavy_snow(&mut d);
    snow_for(&mut d, Instant::now(), 40.0);
    let (ca, cb) = (cap_of(&d, fa).unwrap(), cap_of(&d, fb).unwrap());
    assert!(cb.area() > 500.0 && ca.area() > 500.0, "{} {}", ca.area(), cb.area());
    // a's columns under b (to x 600: 100 columns) have only what rolled there.
    let under: f32 = ca.heights()[..90].iter().sum();
    assert_eq!(under, 0.0, "none under the window on top: {:?}", &ca.heights()[..100]);
    assert!(ca.heights()[110..190].iter().sum::<f32>() > 0.0, "some where it's open");
}

#[test]
fn no_snow_settles_on_an_edge_inside_a_window_below() {
    // b is on top, but its top edge lies across a's middle: flakes there have
    // fallen (or drifted) behind a, so none land on b.
    let mut d = desk();
    let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    place(&mut d, fa, 200.0, 200.0, 800.0);
    let a_rect = d.scene.local_rect(fa).unwrap();
    assert!(a_rect.h > 150.0);
    place(&mut d, fb, 400.0, 300.0, 400.0);
    let edges = d.snow_edges();
    let eb = edges.iter().find(|e| e.key == fb).unwrap();
    assert!(eb.open.is_empty(), "{:?}", eb.open);
    heavy_snow(&mut d);
    snow_for(&mut d, Instant::now(), 20.0);
    assert!(cap_of(&d, fb).unwrap().is_bare());
    assert!(cap_of(&d, fa).unwrap().area() > 100.0);
}

#[test]
fn a_cap_moves_with_its_window_and_keeps_its_snow_on_a_resize() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(&mut d, frame, 300.0, 300.0, 400.0);
    heavy_snow(&mut d);
    let mut t = snow_for(&mut d, Instant::now(), 30.0);
    let before = cap_of(&d, frame).unwrap().clone();
    assert!(before.area() > 500.0);
    // Moved: the same snow, carried along (and some more lands).
    background(&mut d, json!({"kind": "snow", "density": "light", "speed": "slow"}));
    place(&mut d, frame, 500.0, 350.0, 400.0);
    // (A new kind of snow starts its clock again: a step or two to see the move.)
    t = snow_for(&mut d, t, 1.0);
    assert_eq!(cap_of(&d, frame).unwrap().heights().len(), 100);
    assert!(cap_of(&d, frame).unwrap().area() >= before.area(), "carried along");
    // The left edge dragged 40 left: the snow stays where it was on screen.
    let held = cap_of(&d, frame).unwrap().heights().to_vec();
    place(&mut d, frame, 460.0, 350.0, 440.0);
    t = snow_for(&mut d, t, 0.2);
    let now = cap_of(&d, frame).unwrap().heights();
    assert_eq!(now.len(), 110);
    assert!(now[..10].iter().all(|h| *h < 1.6), "new room at the left: {:?}", &now[..12]);
    assert!(now[10..].iter().zip(&held).all(|(a, b)| a >= b), "the rest kept, plus any new snow");
    // Closed: its cap goes with it.
    d.call(Call::Cancel { id: 1 });
    d.tick(t + background::SNOW_RATE);
    assert!(cap_of(&d, frame).is_none());
}

#[test]
fn a_cap_is_drawn_as_a_layer_of_its_own_just_under_its_window() {
    let mut d = desk();
    let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
    let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
    place(&mut d, fa, 100.0, 300.0, 400.0);
    place(&mut d, fb, 600.0, 200.0, 400.0);
    d.relayout();
    let bare = d.draw_list();
    assert!(bare.layers.iter().all(|l| l.key.1 != CAP_PART), "no snow, no caps");

    d.fill_snow_caps();
    let list = d.draw_list();
    let at = |key: (NodeId, u32)| list.layers.iter().position(|l| l.key == key);
    let (wa, ca) = (at((fa, 0)).unwrap(), at((fa, CAP_PART)).expect("a's cap"));
    let (wb, cb) = (at((fb, 0)).unwrap(), at((fb, CAP_PART)).expect("b's cap"));
    assert_eq!((ca, cb), (wa - 1, wb - 1), "each just under its window, over the one below");
    assert!(cb > wa, "b's cap over a");
    let cap = &list.layers[ca];
    assert!(cap.quads.iter().all(|q| q.rect.y >= 300.0 - 11.0 && q.rect.x >= 98.0 && q.rect.x <= 502.0));
    // Snow on a cap changes only the cap's layer, not its window's.
    let window_layer = list.layers[wa].clone();
    let mut shed = Vec::new();
    d.snow_caps.get_mut(&fa).unwrap().0.shed(0.5, 0.0, &mut shed);
    let after = d.draw_list();
    let layer = |l: &crate::scene::DrawList, key| l.layers.iter().find(|x| x.key == key).cloned();
    assert_eq!(layer(&after, (fa, 0)), Some(window_layer));
    assert_ne!(layer(&after, (fa, CAP_PART)), Some(cap.clone()));
    // Moved, its cap goes with it at once, without waiting for the snow.
    place(&mut d, fa, 150.0, 350.0, 400.0);
    let moved = layer(&d.draw_list(), (fa, CAP_PART)).unwrap();
    let left = moved.quads.iter().map(|q| q.rect.x).fold(f32::MAX, f32::min);
    assert!((148.0..=150.0).contains(&left), "{left}");
    // A bare cap draws no layer.
    d.snow_caps.get_mut(&fb).unwrap().0.shed(1.0, 0.0, &mut shed);
    assert!(layer(&d.draw_list(), (fb, CAP_PART)).is_none());
}

#[test]
fn a_cap_fades_and_moves_with_its_window() {
    let mut d = desk();
    let t0 = Instant::now();
    d.tick(t0);
    let ops = json!([{"op": "create", "id": 2, "type": "label", "props": {"text": "hello"}},
                     {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
    // Opened as an app does (`open` ends the animation at once).
    let out = d.call(request(1, "open_window", json!({"title": "T", "width": 400, "height": 300}), true));
    let window = out.iter().find_map(|o| match o {
        Out::Part { data, .. } => data["window"].as_u64(),
        _ => None,
    });
    let window = window.unwrap();
    d.call(request(2, "commit", json!({"window": window, "ops": ops}), false));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    // Opening, the window grows and fades in: its cap does too.
    d.tick(t0 + Duration::from_millis(16));
    d.tick(t0 + Duration::from_millis(60));
    let list = d.draw_list();
    let effect = |key| list.layers.iter().find(|l| l.key == key).map(|l| l.effect);
    let e = effect((frame, 0)).expect("the window");
    assert!(e.is_some(), "animating");
    assert_eq!(effect((frame, CAP_PART)), Some(e));
}

/// Shake window `frame` side to side, 80 px each way 6 times a second, for
/// half a second from `t0`, as a drag would move it.
fn shake(d: &mut Desktop, frame: NodeId, t0: Instant) {
    let r = d.scene.local_rect(frame).unwrap();
    for i in 0..=50 {
        let t = i as f64 * 0.01;
        let x = r.x + 80.0 * (t * 6.0 * std::f64::consts::TAU).sin() as f32;
        d.shake_window(frame, t0 + Duration::from_secs_f64(t), x, r.y);
    }
}

#[test]
fn shaking_a_window_knocks_its_snow_off_in_a_burst_that_falls_away() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    let full = cap_of(&d, frame).unwrap().area();
    let t0 = Instant::now();
    d.tick(t0);
    shake(&mut d, frame, t0);
    let left = cap_of(&d, frame).unwrap().area();
    assert!(left < full * 0.7, "{left} of {full} left");
    assert!(left > 0.0, "partly, not all at once");
    assert!(!d.burst.is_empty());
    let list = d.draw_list();
    let burst = list.layers.iter().position(|l| l.key == BURST_KEY).expect("drawn");
    let window_at = list.layers.iter().position(|l| l.key.0 == frame).unwrap();
    assert!(burst > window_at, "over the window");
    assert!(!list.layers[burst].quads.is_empty());
    // It wants frames while it flies, then is gone.
    let t = t0 + Duration::from_millis(500);
    assert!(d.tick(t));
    assert_eq!(d.next_wake(t), t + Duration::from_millis(16));
    for i in 1..=100 {
        d.tick(t + Duration::from_millis(16 * i));
    }
    assert!(d.burst.is_empty());
    assert!(d.draw_list().layers.iter().all(|l| l.key != BURST_KEY));
}

#[test]
fn moving_a_window_smoothly_keeps_its_snow() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    let full = cap_of(&d, frame).unwrap().area();
    let r = d.scene.local_rect(frame).unwrap();
    let t0 = Instant::now();
    for i in 0..=50 {
        d.shake_window(frame, t0 + Duration::from_millis(10 * i), r.x + 6.0 * i as f32, r.y);
    }
    assert_eq!(cap_of(&d, frame).unwrap().area(), full);
    assert!(d.burst.is_empty());
}

#[test]
fn with_reduce_motion_shaken_snow_just_goes() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    d.fill_snow_caps();
    let full = cap_of(&d, frame).unwrap().area();
    shake(&mut d, frame, Instant::now());
    assert!(cap_of(&d, frame).unwrap().area() < full);
    assert!(d.burst.is_empty());
}

#[test]
fn dragging_a_window_by_its_title_bar_watches_it_for_shakes() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    let r = d.scene.local_rect(frame).unwrap();
    press_at(&mut d, (r.x + r.w / 2.0, r.y + 10.0));
    move_to(&mut d, (r.x + r.w / 2.0 + 30.0, r.y + 10.0));
    assert_eq!(d.shaking.as_ref().map(|(f, ..)| *f), Some(frame));
    d.input(Input::Button { pressed: false });
    move_to(&mut d, (r.x, r.y + 200.0));
    assert!(d.shaking.is_none());
}

#[test]
fn a_maximized_window_settles_no_snow() {
    let mut d = desk();
    open(&mut d, 1, json!([]));
    d.maximize_top();
    heavy_snow(&mut d);
    // Covered, the snow pauses: give it a frame of desktop to fall past.
    let frame = d.top_window().unwrap();
    assert!(d.snow_edges().iter().all(|e| e.key != frame));
}

#[test]
fn the_top_bar_closes_the_edge_of_a_window_under_it() {
    let mut d = desk();
    let window = open(&mut d, 1, json!([]));
    let frame = d.apps.frame_of(window).unwrap();
    place(&mut d, frame, 100.0, BAR_HEIGHT / 2.0, 600.0);
    assert!(d.snow_edges().iter().find(|e| e.key == frame).is_none_or(|e| e.open.is_empty()));
    place(&mut d, frame, 100.0, BAR_HEIGHT + 40.0, 600.0);
    let edges = d.snow_edges();
    let e = edges.iter().find(|e| e.key == frame).expect("its edge");
    assert_eq!(e.open, vec![[100.0, 700.0]], "open all along, under nothing");
}

#[test]
fn a_budget_slows_snow_on_a_big_screen() {
    let rate_at = |w: f32, h: f32, budget: Option<f64>| {
        let mut d = Desktop::with_fonts(w, h, crate::fonts::ui_only());
        d.scene.apply_all(demo::build(w, h, 0));
        d.set_screen(w, h);
        d.set_animation_budget(budget);
        background(&mut d, json!({"kind": "snow"}));
        d.draw_list();
        let rate = d.background_rate().unwrap();
        // And it wakes for it.
        let t0 = Instant::now();
        d.tick(t0);
        assert_eq!(d.next_wake(t0), t0 + rate);
        rate
    };
    let budget = Some(background::V3D_BUDGET);
    let wide = rate_at(3440.0, 1440.0, budget);
    assert!(
        wide > background::SNOW_RATE + Duration::from_millis(20) && wide <= background::SLOWEST,
        "{wide:?}"
    );
    assert_eq!(rate_at(1920.0, 1080.0, budget), background::SNOW_RATE, "1080p");
    assert_eq!(rate_at(3440.0, 1440.0, None), background::SNOW_RATE, "no budget");
}
