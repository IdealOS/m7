//! What a long document costs in a text area, per keystroke and per caret move:
//! the desktop handling the key (editing, placing the caret), building the draw
//! list, and the renderer (shaping included). Run with `make text-bench`.
//!
//! The document is prose in paragraphs of a few hundred characters, typed into
//! and moved through from the middle, as when editing a chapter.
//!
//! `text-bench --syntax markdown` (`make text-bench SYNTAX=markdown`) styles the
//! text area as Markdown, with a heading every sixth paragraph and some words
//! in bold, to see what styling costs.
//!
//! `text-bench --pages` (`make text-bench PAGES=1`) has the prose as a document on
//! pages (see `flow.rs`), first alone and then with a thing on every page that the text
//! goes round: typing beside one, dragging it, and letting it go, which breaks the
//! lines anew.

use std::time::{Duration, Instant};

use compositor::desktop::{Call, Desktop, Out};
use compositor::headless::Offscreen;
use compositor::input::{Input, Key, Mods};
use compositor::scene::Rgba;
use protocol::{NodeKind, Sender};
use serde_json::{Value, json};

const W: f32 = 1280.0;
const H: f32 = 800.0;
const STEPS: usize = 40;

/// About `bytes` of prose: paragraphs of 40 to 80 words from a small vocabulary.
fn document(bytes: usize, markdown: bool) -> String {
    const WORDS: &[&str] = &[
        "the",
        "light",
        "over",
        "harbour",
        "was",
        "thin",
        "and",
        "grey",
        "when",
        "she",
        "walked",
        "down",
        "to",
        "boats",
        "a",
        "gull",
        "cried",
        "somewhere",
        "beyond",
        "breakwater",
        "nobody",
        "answered",
        "morning",
        "smelled",
        "of",
        "salt",
        "tar",
        "rope",
        "wet",
        "stone",
        "remembered",
        "letter",
        "folded",
        "in",
        "her",
        "coat",
        "pocket",
        "unread",
        "since",
        "Tuesday",
    ];
    let mut seed = 0x2545_f491_u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut out = String::new();
    let mut paragraph = 0;
    while out.len() < bytes {
        if markdown && paragraph % 6 == 0 {
            out.push_str("## ");
        }
        paragraph += 1;
        let n = 40 + next() % 40;
        for i in 0..n {
            if i > 0 {
                out.push(' ');
            }
            let word = WORDS[next() as usize % WORDS.len()];
            if markdown && next() % 12 == 0 {
                out.push_str(&format!("**{word}**"));
            } else {
                out.push_str(word);
            }
        }
        out.push_str(".\n\n");
    }
    out
}

struct Timed {
    desktop: Duration,
    draw_list: Duration,
    render: Duration,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Apply `input` `STEPS` times, timing each part of a frame, and report the mean.
fn run(d: &mut Desktop, gpu: &mut Option<Offscreen>, input: Input) -> Timed {
    each(d, gpu, |d, _| {
        d.input(input);
    })
}

/// The same, of whatever `step` does.
fn each(d: &mut Desktop, gpu: &mut Option<Offscreen>, mut step: impl FnMut(&mut Desktop, usize)) -> Timed {
    let mut t = Timed { desktop: Duration::ZERO, draw_list: Duration::ZERO, render: Duration::ZERO };
    for i in 0..STEPS {
        let started = Instant::now();
        step(d, i);
        t.desktop += started.elapsed();
        let started = Instant::now();
        let list = d.draw_list();
        t.draw_list += started.elapsed();
        if let Some(gpu) = gpu.as_mut() {
            gpu.render(&list, 1.0, Rgba::TRANSPARENT, None, |_| {}).expect("renders");
            t.render += gpu.timing.encode;
        }
    }
    let n = STEPS as u32;
    Timed { desktop: t.desktop / n, draw_list: t.draw_list / n, render: t.render / n }
}

/// The size of a thing on the pages, and how far down each it is.
const THING: (f32, f32, f32) = (280.0, 200.0, 180.0);

/// `text` on pages, with a thing on each that it goes round if `around`: what each step
/// costs.
fn pages(gpu: &mut Option<Offscreen>, text: &str, around: bool) {
    let app = Some(Sender::App { app: "org.moxon-os.bench".into(), conn: 1 });
    let mut d = Desktop::with_fonts(W, H, compositor::fonts::ui_only());
    d.scene.apply_all(compositor::demo::build(W, H, 0));
    d.set_screen(W, H);
    let params = json!({"title": "Bench", "width": 900, "height": 640});
    let method = "open_window".into();
    let out = d.call(Call::Request { id: 1, from: app.clone(), method, params, stream: true });
    let window = out.iter().find_map(|o| match o {
        Out::Part { data, .. } => data.get("window").and_then(Value::as_u64),
        _ => None,
    });
    let window = window.expect("a window");
    let mut id = 1;
    let mut commit = |d: &mut Desktop, ops: Value| {
        id += 1;
        let params = json!({"window": window, "ops": ops});
        d.call(Call::Request { id, from: app.clone(), method: "commit".into(), params, stream: false });
        d.relayout();
    };
    let paras: Vec<Value> = (text.split("\n\n").filter(|p| !p.is_empty()))
        .map(|p| json!({"runs": [{"text": p, "size": 15}], "after": 8}))
        .collect();
    let (w, h, down) = THING;
    // The first page's is where it's been taken to, and the rest stay.
    let avoid = |x: f32| -> Value {
        let on = if around { text.len() / 2500 + 1 } else { 0 };
        let one = |page: usize| {
            let x = if page == 0 { x } else { 440.0 };
            json!({"object": format!("t{page}"), "on": {"page": page}, "x": x, "w": w, "y": down, "h": h})
        };
        (0..on).map(one).collect()
    };
    let started = Instant::now();
    commit(
        &mut d,
        json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"w": 860, "h": 580, "size": 15,
                "rich": {"rev": 0, "insert": paras}, "avoid": avoid(440.0),
                "pages": {"w": 816, "h": 1056, "margins": [96, 96, 96, 96], "numbers": true}}},
            {"op": "create", "id": 3, "type": "canvas", "props": {"edit": true}},
            {"op": "create", "id": 4, "type": "canvas", "props": {"edit": true}},
            {"op": "create", "id": 5, "type": "group", "props": {"anchor": {"page": 0}}},
            {"op": "create", "id": 6, "type": "rect", "props":
                {"object": "t0", "x": 440, "y": down, "w": w, "h": h, "color": "#dbe9f6"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "insert", "parent": 5, "child": 6, "index": 0},
        ]),
    );
    d.draw_list();
    let opened = ms(started.elapsed());
    let ids: Vec<_> = d.scene.ids().collect();
    let area = ids.iter().find(|&&id| d.scene.node(id).is_some_and(|n| n.kind == NodeKind::TextArea));
    let (rect, _) = d.scene.screen_rects()[area.expect("the text area")];
    let press = |d: &mut Desktop, x: f32, y: f32, pressed: bool| {
        d.input(Input::MotionTo { x, y });
        d.input(Input::Button { pressed });
    };
    let name = if around { "around" } else { "alone" };
    let say = |step: &str, t: Timed| {
        let total = ms(t.desktop + t.draw_list + t.render);
        let (desktop, draw, render) = (ms(t.desktop), ms(t.draw_list), ms(t.render));
        println!(
            "{:>9} {name:>9}  {step:<12} {desktop:>9.2} {draw:>9.2} {render:>9.2} {total:>9.2}",
            text.len()
        );
    };
    println!("{:>9} {name:>9}  {:<12} {:>9} {:>9} {:>9} {opened:>9.2}", text.len(), "open", "", "", "");
    // Beside the thing.
    let (x, y) = (rect.x + 200.0, rect.y + 24.0 + down + h / 2.0);
    press(&mut d, x, y, true);
    press(&mut d, x, y, false);
    let plain = Mods::default();
    say("type", run(&mut d, gpu, Input::Key { key: Key::Char('x'), mods: plain }));
    let typed = d.draw_list().layers.iter().any(|l| l.texts.iter().any(|t| t.text.contains("xxxxxxxx")));
    assert!(typed, "the keys typed into the document");
    say("caret down", run(&mut d, gpu, Input::Key { key: Key::Down, mods: plain }));
    d.input(Input::Scroll { dx: 0.0, dy: -100_000.0 });
    let at = (rect.x + 22.0 + 440.0 + w / 2.0, rect.y + 24.0 + down + h / 2.0);
    press(&mut d, at.0, at.1, true);
    say(
        "drag",
        each(&mut d, gpu, |d, i| {
            d.input(Input::MotionTo { x: at.0 - 10.0 - i as f32 * 3.0, y: at.1 });
        }),
    );
    d.input(Input::Button { pressed: false });
    if around {
        let to = |i: usize| avoid(430.0 - i as f32 * 3.0);
        say(
            "let go",
            each(&mut d, gpu, |d, i| {
                commit(d, json!([{"op": "set", "id": 2, "props": {"avoid": to(i)}}]));
            }),
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let syntax = args.iter().position(|a| a == "--syntax").and_then(|i| args.get(i + 1)).cloned();
    if let Some(s) = &syntax {
        println!("syntax: {s}");
    }
    let mut gpu = match Offscreen::new(W as u32, H as u32, wgpu::TextureFormat::Rgba8UnormSrgb) {
        Ok(o) => {
            println!("renderer: {} ({:?})", o.adapter.name, o.adapter.backend);
            Some(o)
        }
        Err(e) => {
            println!("renderer: none ({e}); timing the desktop only");
            None
        }
    };
    let on_pages = args.iter().any(|a| a == "--pages");
    let what = if on_pages { "text" } else { "paras" };
    println!(
        "{:>9} {:>9}  {:<12} {:>9} {:>9} {:>9} {:>9}",
        "bytes", what, "step", "desktop", "draw", "render", "total"
    );
    if on_pages {
        for bytes in [2_000, 20_000, 200_000] {
            let text = document(bytes, false);
            for around in [false, true] {
                pages(&mut gpu, &text, around);
            }
        }
        println!("(milliseconds, the mean of {STEPS} steps each)");
        return;
    }
    for bytes in [2_000, 20_000, 200_000] {
        let text = document(bytes, syntax.as_deref() == Some("markdown"));
        let mut d = Desktop::with_fonts(W, H, compositor::fonts::ui_only());
        d.scene.apply_all(compositor::demo::build(W, H, 0));
        d.set_screen(W, H);
        let app = Some(Sender::App { app: "org.moxon-os.bench".into(), conn: 1 });
        let out = d.call(Call::Request {
            id: 1,
            from: app.clone(),
            method: "open_window".into(),
            params: json!({"title": "Bench", "width": 900, "height": 640}),
            stream: true,
        });
        let window = out
            .iter()
            .find_map(|o| match o {
                Out::Part { data, .. } => data.get("window").and_then(Value::as_u64),
                _ => None,
            })
            .expect("a window");
        let ops = json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"value": text, "w": 860, "h": 580, "syntax": syntax}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        d.call(Call::Request {
            id: 2,
            from: app,
            method: "commit".into(),
            params: json!({"window": window, "ops": ops}),
            stream: false,
        });
        // Find the text area on screen and click into it.
        d.relayout();
        let area = d
            .scene
            .ids()
            .find(|&id| d.scene.node(id).is_some_and(|n| n.kind == NodeKind::TextArea))
            .expect("the text area");
        let (rect, _) = d.scene.screen_rects()[&area];
        d.input(Input::MotionTo { x: rect.x + rect.w / 2.0, y: rect.y + rect.h / 2.0 });
        d.input(Input::Button { pressed: true });
        d.input(Input::Button { pressed: false });
        let started = Instant::now();
        let list = d.draw_list();
        if let Some(gpu) = gpu.as_mut() {
            gpu.render(&list, 1.0, Rgba::TRANSPARENT, None, |_| {}).expect("renders");
        }
        let first = started.elapsed();
        let paras = text.split("\n\n").count();
        println!(
            "{:>9} {:>9}  {:<12} {:>9} {:>9} {:>9} {:>9.2}",
            text.len(),
            paras,
            "first frame",
            "",
            "",
            "",
            ms(first)
        );
        // The first scroll needs the whole text's height.
        let started = Instant::now();
        d.input(Input::Scroll { dx: 0.0, dy: 40.0 });
        let list = d.draw_list();
        if let Some(gpu) = gpu.as_mut() {
            gpu.render(&list, 1.0, Rgba::TRANSPARENT, None, |_| {}).expect("renders");
        }
        println!(
            "{:>9} {:>9}  {:<12} {:>9} {:>9} {:>9} {:>9.2}",
            text.len(),
            paras,
            "first scroll",
            "",
            "",
            "",
            ms(started.elapsed())
        );
        d.input(Input::Scroll { dx: 0.0, dy: -40.0 });
        let plain = Mods::default();
        let before = d.draw_list().layers.iter().flat_map(|l| l.texts.iter()).map(|t| t.text.len()).max();
        for (name, input) in [
            ("type", Input::Key { key: Key::Char('x'), mods: plain }),
            ("caret down", Input::Key { key: Key::Down, mods: plain }),
            ("caret right", Input::Key { key: Key::Right, mods: plain }),
            ("scroll", Input::Scroll { dx: 0.0, dy: 20.0 }),
        ] {
            let t = run(&mut d, &mut gpu, input);
            println!(
                "{:>9} {:>9}  {:<12} {:>9.2} {:>9.2} {:>9.2} {:>9.2}",
                text.len(),
                paras,
                name,
                ms(t.desktop),
                ms(t.draw_list),
                ms(t.render),
                ms(t.desktop + t.draw_list + t.render)
            );
        }
        let after = d.draw_list().layers.iter().flat_map(|l| l.texts.iter()).map(|t| t.text.len()).max();
        assert_eq!(after, before.map(|b| b + STEPS), "the keys typed into the text area");
    }
    println!("(milliseconds, the mean of {STEPS} steps each)");
}
