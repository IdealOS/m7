//! Surfaces that other processes draw into, shown in app windows.

use super::*;
use crate::demo;
use crate::input::{Input, Key, Mods};
use serde_json::json;
use std::io::Write;

const APP: &str = "org.example.web";

fn desk() -> Desktop {
    let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
    d.scene.apply_all(demo::build(1280.0, 800.0, 0));
    d.set_screen(1280.0, 800.0);
    d
}

fn call(d: &mut Desktop, id: u64, method: &str, params: Value, stream: bool) -> Vec<Out> {
    let from = Some(Sender::App { app: APP.into(), conn: 3 });
    d.call(Call::Request { id, from, method: method.into(), params, stream })
}

/// The requests to `web` with method `method`, by their params.
fn to_web(out: &[Out], method: &str) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { to, method: m, params, .. } if to == "web" && m == method => Some(params.clone()),
            _ => None,
        })
        .collect()
}

fn buffer(bytes: &[u8]) -> std::os::fd::OwnedFd {
    let path = std::env::temp_dir().join(format!(
        "desktop-surface-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let mut f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    f.write_all(bytes).unwrap();
    f.into()
}

#[test]
fn a_surface_shows_dma_bufs_in_place_and_hands_each_back_once_the_gpu_is_done() {
    let mut d = desk();
    d.set_dmabuf_import(true);
    let out = call(&mut d, 1, "open_window", json!({"title": "Web", "width": 600, "height": 400}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 2, "type": "surface", "props": {"service": "web", "id": "p1", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
    let (node, params) = out
        .iter()
        .find_map(|o| match o {
            Out::AttachSurface { node, params, .. } => Some((*node, params.clone())),
            _ => None,
        })
        .expect("attaches");
    assert_eq!(params["dmabuf"], true, "offered dma-bufs: {params}");

    // Three dma-bufs (plain files stand in), then frames drawn into them.
    let layout = json!({"fourcc": protocol::surface::DRM_FORMAT_ABGR8888, "modifier": 0});
    let part = json!({"part": "buffers", "width": 2, "height": 1, "stride": 8, "count": 3, "dmabuf": layout});
    d.call(Call::SurfacePart { node, part, fds: vec![buffer(&[0; 8]), buffer(&[0; 8]), buffer(&[0; 8])] });
    let frame = |d: &mut Desktop, b: u32, seq: u64| {
        let part = json!({"part": "frame", "buffer": b, "seq": seq});
        to_web(&d.call(Call::SurfacePart { node, part, fds: vec![] }), "release")
    };
    let released = |d: &mut Desktop| {
        d.frames_done();
        to_web(&d.drain(), "release")
            .into_iter()
            .map(|p| (p["buffer"].clone(), p["seq"].clone()))
            .collect::<Vec<_>>()
    };
    // The compositor counts all three, with what the renderer says it converted.
    d.set_gpu_memory(protocol::scene::CompositorGpuMemory { surfaces: 100, ..Default::default() });
    assert_eq!((d.gpu_memory.surfaces, d.gpu_memory.total), (124, 124));
    // Shown in place: nothing copied, so nothing handed back yet.
    assert!(frame(&mut d, 0, 1).is_empty());
    let list = d.draw_list();
    let shown: Vec<_> = list.layers.iter().flat_map(|l| &l.images).filter(|i| i.node == node).collect();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].pixels.is_none());
    let first = shown[0].shared.clone().expect("the dma-buf itself");
    assert!(released(&mut d).is_empty(), "the frame on screen is kept");
    // A newer frame: the old buffer goes back only once that one's been drawn.
    assert!(frame(&mut d, 1, 2).is_empty(), "not while the GPU may still read it");
    let list = d.draw_list();
    let item = list.layers.iter().flat_map(|l| &l.images).find(|i| i.node == node).unwrap();
    assert_ne!(item.shared.as_ref().unwrap().id, first.id);
    assert_eq!(released(&mut d), [(json!(0), json!(1))]);
    // Frames replaced before they were drawn go back too, all at once.
    assert!(frame(&mut d, 2, 3).is_empty());
    assert!(frame(&mut d, 0, 4).is_empty());
    assert_eq!(released(&mut d), [(json!(1), json!(2)), (json!(2), json!(3))]);
    assert_eq!(d.images.keys().filter(|k| k.starts_with("surface:")).count(), 1);
}

#[test]
fn a_surface_attaches_as_its_app_shows_frames_and_gets_input() {
    let mut d = desk();
    let out = call(&mut d, 1, "open_window", json!({"title": "Web", "width": 600, "height": 400}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 2, "type": "surface", "props": {"service": "web", "id": "p1", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
    // Once laid out, it's attached as the app, at its size in pixels.
    let (node, params) = out
        .iter()
        .find_map(|o| match o {
            Out::AttachSurface { node, service, params } if service == "web" => Some((*node, params.clone())),
            _ => None,
        })
        .expect("attaches");
    let (r, _) = d.scene.screen_rects()[&node];
    assert_eq!(
        params,
        json!({"id": "p1", "as": APP, "width": r.w.round() as u32, "height": r.h.round() as u32, "scale": 1.0})
    );
    // On a Retina screen it's drawn at twice that.
    d.set_pixel_scale(2.0);
    let resize = to_web(&d.drain(), "resize");
    let (w, h) = ((r.w * 2.0).round() as u32, (r.h * 2.0).round() as u32);
    assert_eq!(resize, [json!({"id": "p1", "as": APP, "width": w, "height": h, "scale": 2.0})]);

    // Buffers, then a frame: it's shown, and its buffer handed back.
    let part = json!({"part": "buffers", "width": 2, "height": 1, "stride": 8, "count": 2});
    d.call(Call::SurfacePart { node, part, fds: vec![buffer(&[1; 8]), buffer(&[2; 8])] });
    let out = d.call(Call::SurfacePart {
        node,
        part: json!({"part": "frame", "buffer": 1, "seq": 1}),
        fds: vec![],
    });
    assert_eq!(to_web(&out, "release"), [json!({"id": "p1", "as": APP, "buffer": 1, "seq": 1})]);
    let list = d.draw_list();
    let shown: Vec<_> = list.layers.iter().flat_map(|l| &l.images).filter(|i| i.node == node).collect();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].pixels.as_ref().unwrap().rgba, [2; 8]);
    // The next frame replaces it in the cache, rather than piling up.
    d.call(Call::SurfacePart { node, part: json!({"part": "frame", "buffer": 0, "seq": 2}), fds: vec![] });
    assert_eq!(d.images.keys().filter(|k| k.starts_with("surface:")).count(), 1);

    // A click focuses it and goes to the page, in its pixels. (The window is
    // still sliding into place as it opens, so allow it a pixel or two.)
    let (r, _) = d.scene.screen_rects()[&node];
    let (x, y) = (r.x + 10.0, r.y + 20.0);
    d.input(Input::MotionTo { x, y });
    let mut out = d.input(Input::Button { pressed: true }).1;
    out.extend(d.input(Input::Button { pressed: false }).1);
    let events: Vec<Value> = to_web(&out, "input").into_iter().map(|p| p["event"].clone()).collect();
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["focus", "button", "button"], "{events:?}");
    assert_eq!(events[0]["on"], true);
    assert_eq!((events[1]["pressed"].clone(), events[2]["pressed"].clone()), (json!(true), json!(false)));
    let near = |e: &Value, k: &str, v: f64| (e[k].as_f64().unwrap() - v).abs() < 3.0;
    assert!(events[1..].iter().all(|e| near(e, "x", 20.0) && near(e, "y", 40.0) && e["button"] == "left"));

    // Keys go to it, down then up; Command shortcuts stay the system's.
    let sent = |out: &[Out]| -> Vec<Value> {
        to_web(out, "input").into_iter().map(|p| p["event"].clone()).collect()
    };
    let key = |key: &str, pressed: bool| json!({"kind": "key", "key": key, "pressed": pressed, "mods": {}});
    let press = |key| Input::Key { key, mods: Mods::default() };
    assert_eq!(sent(&d.input(press(Key::Enter)).1), [key("Enter", true)]);
    assert_eq!(sent(&d.input(press(Key::Enter)).1), [key("Enter", true)], "a repeat");
    assert_eq!(sent(&d.input(press(Key::Up)).1), [key("ArrowUp", true)], "two at once");
    assert_eq!(sent(&d.input(Input::KeyUp { key: Key::Enter }).1), [key("Enter", false)]);
    assert!(sent(&d.input(Input::KeyUp { key: Key::Enter }).1).is_empty(), "it's up already");
    // The keyboard going elsewhere lets go of the rest.
    assert_eq!(sent(&d.input(Input::KeysUp).1), [key("ArrowUp", false)]);
    assert!(sent(&d.input(Input::KeyUp { key: Key::Up }).1).is_empty());
    // So does the surface losing the focus.
    d.input(press(Key::Left));
    d.set_focus(None);
    assert_eq!(sent(&d.drain()), [key("ArrowLeft", false), json!({"kind": "focus", "on": false})]);
    // The app can ask for it back (a game, as it opens).
    let ops = json!([{"op": "set", "id": 2, "props": {"focus": true}}]);
    let out = call(&mut d, 3, "commit", json!({"window": window, "ops": ops}), false);
    assert_eq!(sent(&out), [json!({"kind": "focus", "on": true})]);
    let out = d.input(Input::Key { key: Key::Char('q'), mods: Mods { logo: true, ..Mods::default() } }).1;
    assert!(to_web(&out, "input").is_empty());

    // The wheel scrolls the page: down the page when content moves up.
    let out = d.input(Input::Scroll { dx: 0.0, dy: -3.0 }).1;
    let wheel = to_web(&out, "input");
    assert_eq!(
        (wheel.len(), &wheel[0]["event"]["kind"], &wheel[0]["event"]["dy"]),
        (1, &json!("wheel"), &json!(6.0))
    );
    assert_eq!(wheel[0]["event"]["mods"], json!({}));
    // It says which modifier keys are held, and no longer once they're let go.
    for (mods, sent) in [
        (Mods { ctrl: true, ..Mods::default() }, json!({"ctrl": true})),
        (Mods { shift: true, alt: true, ..Mods::default() }, json!({"shift": true, "alt": true})),
        (Mods::default(), json!({})),
    ] {
        d.input(Input::Modifiers(mods));
        let wheel = to_web(&d.input(Input::Scroll { dx: 0.0, dy: -3.0 }).1, "input");
        assert_eq!((wheel.len(), &wheel[0]["event"]["mods"]), (1, &sent));
    }

    // When the node goes, so does the attachment and its frame.
    let ops = json!([{"op": "destroy", "id": 2}]);
    let out = call(&mut d, 3, "commit", json!({"window": window, "ops": ops}), false);
    assert!(out.contains(&Out::Detach { node }), "{out:?}");
    assert_eq!(d.images.keys().filter(|k| k.starts_with("surface:")).count(), 0);
}

#[test]
fn a_surface_naming_no_proper_service_isnt_attached() {
    let mut d = desk();
    let out = call(&mut d, 1, "open_window", json!({"title": "Web", "width": 600, "height": 400}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "surface", "props": {"service": "../db", "id": "p1", "grow": 1}},
        {"op": "create", "id": 3, "type": "surface", "props": {"service": "web", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 1, "child": 3, "index": 1}
    ]);
    let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
    assert!(!out.iter().any(|o| matches!(o, Out::AttachSurface { .. })), "{out:?}");
}

/// What request `id`, an `offer_surface`, was told.
fn told(out: &[Out], id: u64) -> Vec<Value> {
    out.iter()
        .filter_map(|o| match o {
            Out::Part { id: to, data } if *to == id => Some(data.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn whats_over_a_surface_is_drawn_over_it() {
    let mut d = desk();
    let out = call(&mut d, 1, "open_window", json!({"title": "Own", "width": 600, "height": 400}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 4, "type": "group", "props": {"w": 300, "h": 300}},
        {"op": "create", "id": 5, "type": "rect", "props": {"w": 200, "h": 100, "color": "#0000ff"}},
        {"op": "create", "id": 2, "type": "surface", "props": {"id": "mine", "w": 200, "h": 100}},
        {"op": "create", "id": 6, "type": "rect", "props": {"w": 200, "h": 100, "color": "transparent"}},
        {"op": "create", "id": 7, "type": "rect", "props": {"y": 200, "w": 200, "h": 50, "color": "#ffff00"}},
        {"op": "create", "id": 3, "type": "rect", "props": {"x": 50, "y": 50, "w": 20, "h": 20, "color": "#00ff00"}},
        {"op": "insert", "parent": 1, "child": 4, "index": 0},
        {"op": "insert", "parent": 4, "child": 5, "index": 0},
        {"op": "insert", "parent": 4, "child": 2, "index": 1},
        {"op": "insert", "parent": 4, "child": 6, "index": 2},
        {"op": "insert", "parent": 4, "child": 7, "index": 3},
        {"op": "insert", "parent": 4, "child": 3, "index": 4}
    ]);
    call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
    let me = Some(Sender::App { app: APP.into(), conn: 3 });
    let params = json!({"id": "mine"});
    d.call(Call::Request { id: 9, from: me.clone(), method: "offer_surface".into(), params, stream: true });
    let params = json!({"id": "mine", "width": 2, "height": 1});
    d.call(Call::DrawSurface { id: 11, from: me, params, fds: vec![buffer(&[1; 8])] });
    let node = *d.surfaces.keys().next().unwrap();
    let list = d.draw_list();
    let surface = list.layers.iter().position(|l| l.images.iter().any(|i| i.node == node)).unwrap();
    let colour = |c: [u8; 4]| {
        list.layers.iter().position(|l| l.quads.iter().any(|q| q.color == crate::scene::Rgba(c))).unwrap()
    };
    // A layer's pictures go over its rects: so one that's over a surface is in a later one.
    assert_eq!(colour([0, 0, 255, 255]), surface, "under it");
    assert_eq!(colour([255, 255, 0, 255]), surface, "beside it, and after one that shows nothing");
    assert_eq!(colour([0, 255, 0, 255]), surface + 1, "over it");
}

#[test]
fn an_app_draws_a_surface_it_offers() {
    let mut d = desk();
    let out = call(&mut d, 1, "open_window", json!({"title": "Own", "width": 600, "height": 400}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 4, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 2, "type": "surface", "props": {"id": "mine", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 4, "index": 0},
        {"op": "insert", "parent": 4, "child": 2, "index": 0}
    ]);
    let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
    assert!(!out.iter().any(|o| matches!(o, Out::AttachSurface { .. })), "no service to attach to: {out:?}");

    // Offered, it's told its size at once. Another app's of the same name isn't it.
    let other = Some(Sender::App { app: "org.example.other".into(), conn: 4 });
    let offer = |id, from| Call::Request {
        id,
        from,
        method: "offer_surface".into(),
        params: json!({"id": "mine"}),
        stream: true,
    };
    assert_eq!(told(&d.call(offer(8, other.clone())), 8), Vec::<Value>::new());
    let me = Some(Sender::App { app: APP.into(), conn: 3 });
    let size = told(&d.call(offer(9, me.clone())), 9);
    let node = *d.surfaces.keys().next().unwrap();
    let r = d.scene.screen_rects()[&node].0;
    let (w, h) = (r.w.round() as u32, r.h.round() as u32);
    assert_eq!(size, [json!({"kind": "size", "width": w, "height": h, "scale": 1.0})]);
    let refused = d.call(offer(10, me.clone()));
    assert!(
        matches!(&refused[..], [Out::Respond { id: 10, result: Err(_) }]),
        "offered already: {refused:?}"
    );

    // A frame is shown, and its memory given back by the answer.
    let draw = |d: &mut Desktop, from: &Option<Sender>, w: u32, bytes: &[u8]| {
        let params = json!({"id": "mine", "width": w, "height": 1});
        let out = d.call(Call::DrawSurface { id: 11, from: from.clone(), params, fds: vec![buffer(bytes)] });
        let [Out::Respond { id: 11, result }] = &out[..] else { panic!("{out:?}") };
        result.clone().map_err(|e| e.message)
    };
    let shown = |d: &mut Desktop| {
        let list = d.draw_list();
        let i = list.layers.iter().flat_map(|l| &l.images).find(|i| i.node == node);
        i.map(|i| i.pixels.as_ref().unwrap().rgba.clone())
    };
    assert_eq!(draw(&mut d, &me, 2, &[1; 8]), Ok(Value::Null));
    assert_eq!(shown(&mut d), Some(vec![1; 8]));
    assert_eq!(draw(&mut d, &me, 1, &[2; 8]), Ok(Value::Null));
    assert_eq!(shown(&mut d), Some(vec![2; 4]), "another size, in memory with room to spare");
    assert_eq!(d.images.keys().filter(|k| k.starts_with("surface:")).count(), 1);
    assert!(draw(&mut d, &me, 3, &[3; 8]).is_err(), "too short");
    assert_eq!(draw(&mut d, &other, 2, &[4; 8]), Ok(Value::Null), "its own, which nothing shows");
    let nobody = Some(Sender::App { app: "org.example.third".into(), conn: 5 });
    assert!(draw(&mut d, &nobody, 2, &[4; 8]).is_err(), "never offered");
    assert_eq!(shown(&mut d), Some(vec![2; 4]));

    // What's done to it goes to the app.
    let r = d.scene.screen_rects()[&node].0;
    d.input(Input::MotionTo { x: r.x + 10.0, y: r.y + 20.0 });
    let out = d.input(Input::Button { pressed: true }).1;
    let kinds: Vec<Value> = told(&out, 9).iter().map(|e| e["event"]["kind"].clone()).collect();
    assert_eq!(kinds, [json!("focus"), json!("button")], "{out:?}");
    d.input(Input::Button { pressed: false });

    // A newer node of that id shows it instead, and wants its size of it.
    let ops = json!([
        {"op": "create", "id": 3, "type": "surface", "props": {"id": "mine", "grow": 1}},
        {"op": "insert", "parent": 4, "child": 3, "index": 1}
    ]);
    let out = call(&mut d, 12, "commit", json!({"window": window, "ops": ops}), false);
    assert_eq!(told(&out, 9).iter().filter(|e| e["kind"] == "size").count(), 1, "{out:?}");
    assert_eq!((shown(&mut d), d.surfaces.len()), (None, 1));

    // When the app stops offering it, its frame goes; offered again, it starts over.
    assert_eq!(draw(&mut d, &me, 1, &[5; 4]), Ok(Value::Null));
    d.call(Call::Cancel { id: 9 });
    assert_eq!(d.images.keys().filter(|k| k.starts_with("surface:")).count(), 0);
    assert!(draw(&mut d, &me, 1, &[5; 4]).is_err());
    assert_eq!(told(&d.call(offer(13, me)), 13).len(), 1);
}

/// A focused web page in a window: its surface node.
fn focused_page(d: &mut Desktop) -> NodeId {
    let out = call(d, 1, "open_window", json!({"title": "Web", "width": 600, "height": 400}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 2, "type": "surface", "props": {"service": "web", "id": "p1", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = call(d, 2, "commit", json!({"window": window, "ops": ops}), false);
    let node = out
        .iter()
        .find_map(|o| match o {
            Out::AttachSurface { node, .. } => Some(*node),
            _ => None,
        })
        .expect("attaches");
    d.set_focus(Some(node));
    node
}

fn edits(out: &[Out]) -> Vec<Value> {
    to_web(out, "input").into_iter().map(|p| p["event"].clone()).filter(|e| e["kind"] == "edit").collect()
}

#[test]
fn a_web_pages_copy_and_paste_go_through_the_compositors_clipboard() {
    let mut d = desk();
    let node = focused_page(&mut d);
    let cmd = |c| Input::Key { key: Key::Char(c), mods: Mods { logo: true, ..Mods::default() } };
    let ctrl = |c| Input::Key { key: Key::Char(c), mods: Mods { ctrl: true, ..Mods::default() } };
    // Command or Ctrl with C, X and A: Edit commands for the page, not keys.
    assert_eq!(edits(&d.input(cmd('c')).1), [json!({"kind": "edit", "action": "copy"})]);
    assert_eq!(edits(&d.input(ctrl('x')).1), [json!({"kind": "edit", "action": "cut"})]);
    assert_eq!(edits(&d.input(cmd('a')).1), [json!({"kind": "edit", "action": "select_all"})]);
    // A paste carries the clipboard's text along.
    d.clipboard.text = "from elsewhere".into();
    assert_eq!(
        edits(&d.input(cmd('v')).1),
        [json!({"kind": "edit", "action": "paste", "text": "from elsewhere"})]
    );
    // What the page copies lands on the clipboard.
    d.call(Call::SurfacePart { node, part: json!({"part": "clipboard", "text": "page text"}), fds: vec![] });
    assert_eq!(d.clipboard.text, "page text");
    // Ctrl-Shift-C is the page's own key.
    let out = d
        .input(Input::Key { key: Key::Char('c'), mods: Mods { ctrl: true, shift: true, ..Mods::default() } })
        .1;
    assert!(edits(&out).is_empty());
    assert_eq!(to_web(&out, "input").len(), 1, "down");
}

#[test]
fn a_right_click_on_a_web_page_offers_its_edit_commands() {
    let mut d = desk();
    let node = focused_page(&mut d);
    d.set_focus(None);
    d.relayout();
    let (r, _) = d.scene.screen_rects()[&node];
    d.input(Input::MotionTo { x: r.x + 30.0, y: r.y + 30.0 });
    d.input(Input::Secondary { pressed: true });
    d.input(Input::Secondary { pressed: false });
    assert_eq!(d.focus, Some(node));
    let m = d.menu.as_ref().expect("open");
    assert_eq!(m.labels, ["Cut", "Copy", "Paste", "Select All", "Speak Selection"]);
    let dimmed: Vec<bool> =
        m.values.iter().map(|v| v.starts_with(crate::desktop::menus::DISABLED_ITEM)).collect();
    assert_eq!(dimmed, [false, false, true, false, false], "nothing to paste");
    // Copy, the second.
    d.input(Input::Key { key: Key::Down, mods: Mods::default() });
    let out = d.input(Input::Key { key: Key::Enter, mods: Mods::default() }).1;
    assert_eq!(edits(&out), [json!({"kind": "edit", "action": "copy"})]);
}

#[test]
fn a_web_pages_selection_is_said_not_copied() {
    let mut d = desk();
    let node = focused_page(&mut d);
    let speak = protocol::keymap::Standard::Speak.into();
    let copied = |text: &str| Call::SurfacePart {
        node,
        part: json!({"part": "clipboard", "text": text}),
        fds: vec![],
    };
    let said = |out: &[Out]| {
        out.iter().find_map(|o| match o {
            Out::Speak { params, .. } => Some(params["text"].clone()),
            _ => None,
        })
    };
    // The page is asked for its selection as for a copy, and what it answers is said.
    let out = d.do_action(&speak, None).2;
    assert_eq!(edits(&out), [json!({"kind": "edit", "action": "copy"})]);
    assert_eq!(said(&d.call(copied("page text"))), Some(json!("page text")));
    assert_eq!(d.clipboard.text, "");
    d.do_action(&speak, None);
    // With nothing selected it doesn't answer: a copy after that is a copy.
    d.do_action(&speak, None);
    d.input(Input::Key { key: Key::Char('c'), mods: Mods { logo: true, ..Mods::default() } });
    assert_eq!(said(&d.call(copied("a copy"))), None);
    assert_eq!(d.clipboard.text, "a copy");
}

#[test]
fn a_surface_hears_when_its_window_is_hidden_and_shown_again() {
    let mut d = desk();
    let out = call(&mut d, 1, "open_window", json!({"title": "Web", "width": 600, "height": 400}), true);
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
        {"op": "create", "id": 2, "type": "surface", "props": {"service": "web", "id": "p1", "grow": 1}},
        {"op": "insert", "parent": 1, "child": 3, "index": 0},
        {"op": "insert", "parent": 3, "child": 2, "index": 0}
    ]);
    let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
    assert!(out.iter().any(|o| matches!(o, Out::AttachSurface { .. })), "attaches: {out:?}");
    let told = |d: &mut Desktop| {
        d.relayout();
        to_web(&d.drain(), protocol::surface::method::VISIBLE)
            .into_iter()
            .map(|p| (p["id"].clone(), p["visible"].clone()))
            .collect::<Vec<_>>()
    };
    assert!(told(&mut d).is_empty(), "visible from the start: nothing to say");
    d.switch_workspace(2);
    assert_eq!(told(&mut d), [(json!("p1"), json!(false))]);
    assert!(told(&mut d).is_empty(), "said once");
    d.switch_workspace(1);
    assert_eq!(told(&mut d), [(json!("p1"), json!(true))]);
}
