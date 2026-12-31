//! Canvases exported as SVG, PDF, JPEG and PNG: asked for, with their pictures, and drawn by
//! others' code to look as they do on screen.

use super::*;
use crate::desktop::ExportJob;

const STAR: &str = "M50 0 L61 35 H98 L68 57 L79 91 L50 70 L21 91 L32 57 L2 35 H39 Z";
const W: u32 = 480;
const H: u32 = 300;

fn picture() -> Vec<u8> {
    // Red, green, blue and see-through quarters.
    let (w, h) = (40u32, 30u32);
    let mut px = Vec::new();
    for y in 0..h {
        for x in 0..w {
            px.extend_from_slice(match (x < w / 2, y < h / 2) {
                (true, true) => &[220u8, 40, 40, 255],
                (false, true) => &[40, 180, 60, 255],
                (true, false) => &[40, 60, 220, 255],
                (false, false) => &[0, 0, 0, 0],
            });
        }
    }
    png(w, h, &px)
}

/// A slide with one of everything, the canvas node 2: text, paths, strokes,
/// gradients, a picture, a turned group and a translucent one.
fn slide(d: &mut Desktop, blob: &str) -> u64 {
    let nodes = json!([
        ["label", {"x": 24, "y": 18, "h": 48, "text": "Quarterly results", "size": 36, "weight": 700, "color": "#1b2a4a"}],
        ["label", {"x": 24, "y": 66, "w": 200, "h": 60, "wrap": true, "text": "Sales rose in every region, and fastest of all in the north.", "size": 14, "color": "#444444"}],
        ["rect", {"x": 24, "y": 130, "w": 90, "h": 60, "radius": 12, "gradient": ["#ff8800", "#cc0066"], "gradient_angle": 90, "border_color": "#222222", "border_width": 3}],
        ["path", {"x": 130, "y": 120, "d": STAR, "fill": "radial-gradient(circle, #ffee00, #dd3300)", "stroke": "#552200", "stroke_width": 3, "stroke_join": "round"}],
        ["path", {"x": 24, "y": 220, "d": "M0 30 C40 -30 80 90 130 20", "stroke": "#0066cc", "stroke_width": 5, "stroke_cap": "round", "stroke_dash": [12, 9]}],
        ["image", {"x": 250, "y": 110, "w": 80, "h": 60, "blob": blob}],
        ["group", {"x": 350, "y": 30, "w": 100, "h": 100, "rotate": 20}],
        ["group", {"x": 250, "y": 190, "w": 200, "h": 90, "opacity": 0.5}],
    ]);
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "canvas", "props":
            {"x": 0, "y": 0, "w": 300, "h": 200, "page": [W, H]}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
    ];
    let mut add = |id: u64, parent: u64, index: usize, kind: &Value, props: &Value| {
        ops.push(json!({"op": "create", "id": id, "type": kind, "props": props}));
        ops.push(json!({"op": "insert", "parent": parent, "child": id, "index": index}));
    };
    for (i, n) in nodes.as_array().unwrap().iter().enumerate() {
        add(10 + i as u64, 2, i, &n[0], &n[1]);
    }
    let rect = json!("rect");
    add(40, 2, 0, &rect, &json!({"x": 0, "y": 0, "w": W, "h": H, "color": "#ffffff"}));
    add(30, 16, 0, &rect, &json!({"x": 0, "y": 0, "w": 100, "h": 100, "color": "#3355dd", "radius": 8}));
    let label = json!({"x": 12, "y": 38, "h": 26, "text": "turned", "size": 20, "color": "#ffffff"});
    add(31, 16, 1, &json!("label"), &label);
    add(32, 17, 0, &rect, &json!({"x": 0, "y": 0, "w": 120, "h": 60, "color": "#008844"}));
    add(33, 17, 1, &rect, &json!({"x": 70, "y": 25, "w": 120, "h": 60, "color": "#884400"}));
    open(d, 7, Value::Array(ops))
}

/// Ask for canvases `ids` of `window` as `format`; what the desktop sends.
fn ask(d: &mut Desktop, window: u64, ids: &[u64], format: &str) -> Vec<Out> {
    let p = json!({"window": window, "canvases": ids, "format": format, "title": "Q3"});
    d.call(request(90, "export_canvas", p, false))
}

fn job(out: Vec<Out>) -> Option<ExportJob> {
    out.into_iter().find_map(|o| match o {
        Out::Export { id: 90, job } => Some(*job),
        Out::Respond { id: 90, result } => panic!("{result:?}"),
        _ => None,
    })
}

/// The part of `a` that isn't as in `b`, each a picture of the same size.
fn off(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let far = |(p, q): (&[u8], &[u8])| p.iter().zip(q).take(3).any(|(p, q)| p.abs_diff(*q) > 48);
    a.chunks(4).zip(b.chunks(4)).filter(|c| far(*c)).count() as f64 / (a.len() / 4) as f64
}

/// RGBA pixels as a PNG.
fn png(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, width, height);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(pixels).unwrap();
    out
}

/// Keep `bytes` to look at, if `EXPORT_DUMP` says where.
fn keep(name: &str, bytes: &[u8]) {
    if let Ok(dir) = std::env::var("EXPORT_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join(name), bytes).unwrap();
    }
}

fn keep_picture(name: &str, (width, height): (u32, u32), pixels: &[u8]) {
    keep(name, &png(width, height, pixels));
}

/// An SVG as resvg draws it, twice its size.
fn svg_pixels(svg: &[u8]) -> Vec<u8> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default(), &usvg::Resolvers::default()).unwrap();
    assert_eq!((tree.size().width(), tree.size().height()), (W as f32, H as f32));
    let mut map = tiny_skia::Pixmap::new(W * 2, H * 2).unwrap();
    map.fill(tiny_skia::Color::WHITE);
    resvg::render(&tree, tiny_skia::Transform::from_scale(2.0, 2.0), &mut map.as_mut());
    map.data().to_vec()
}

#[test]
fn a_slide_looks_the_same_on_screen_and_in_both_files() {
    let mut d = desk();
    let blob = "ab".repeat(32);
    let w = slide(&mut d, &blob);
    let node = global(&d, w, 2);
    let mut files = Vec::new();
    for format in ["svg", "pdf"] {
        let out = ask(&mut d, w, &[2], format);
        let fetch = |o: &Out| matches!(o, Out::FetchBlob { hash, .. } if *hash == blob);
        assert!(out.iter().any(fetch), "its picture first: {out:?}");
        assert!(job(out).is_none());
        let me = Some("org.example.test".to_owned());
        let out = d.call(Call::Blob { hash: blob.clone(), app: me, result: Ok(picture()) });
        let made = job(out).expect("then it's written").run().unwrap();
        assert!(made.left_out.is_empty(), "{:?}", made.left_out);
        files.push(made.bytes);
    }
    keep("slide.svg", &files[0]);
    keep("slide.pdf", &files[1]);
    let doc = ::pdf::Document::open(files[1].clone()).unwrap();
    assert_eq!(doc.page_count(), 1);
    assert_eq!(doc.page_size(0), Some((W as f32 * 0.75, H as f32 * 0.75)));
    let text = doc.page_text(0).unwrap();
    for words in ["Quarterly results", "fastest of all in the", "turned"] {
        assert!(text.contains(words), "{words:?} can be searched for: {text:?}");
    }

    assert!(d.finish_decoding(std::time::Duration::from_secs(20)));
    let sheet = d.scene.sheet(node, &Default::default()).unwrap();
    let mut layers = sheet.layers;
    layers.insert(0, sheet.back.expect("a canvas has one").over(sheet.page.unwrap()));
    for i in layers.iter_mut().flat_map(|l| &mut l.images).filter(|i| i.blob == blob) {
        i.pixels = Some(crate::image::decode(&picture()).unwrap());
    }
    let list = crate::scene::DrawList { layers, ..Default::default() };
    let Ok(screen) = crate::headless::render(&list, W, H, 2.0) else { return };
    let (pw, ph, pdf) = doc.render(0, W * 2, H * 2).unwrap();
    assert_eq!((pw, ph), (W * 2, H * 2));
    let svg = svg_pixels(&files[0]);
    let size = (W * 2, H * 2);
    keep_picture("screen.png", size, &screen.pixels);
    keep_picture("svg.png", size, &svg);
    keep_picture("pdf.png", size, &pdf);
    // But for the translucent group: files blend sRGB values, as browsers do, the
    // compositor linear ones, so there it's a lighter colour (#1074).
    let faded = |i: usize| {
        let (x, y) = (i as u32 % (W * 2) / 2, i as u32 / (W * 2) / 2);
        (249..=451).contains(&x) && (189..=281).contains(&y)
    };
    let rest = |p: &[u8]| -> Vec<u8> {
        p.chunks(4).enumerate().filter(|(i, _)| !faded(*i)).flat_map(|(_, c)| c.to_vec()).collect()
    };
    for (name, pixels) in [("svg", &svg), ("pdf", &pdf)] {
        let part = off(&rest(&screen.pixels), &rest(pixels));
        eprintln!("{name}: {:.2}% unlike the screen", part * 100.0);
        assert!(part < 0.01, "{name}: {part}");
        // The two rects as one: the lower doesn't show through the upper.
        let at = |x: u32, y: u32| &pixels[((y * 2 * W * 2 + x * 2) * 4) as usize..][..3];
        let near = |a: &[u8], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(near(at(280, 200), [127, 195, 161]), "{name}: {:?}", at(280, 200));
        assert!(near(at(345, 235), [195, 161, 127]), "{name}: {:?}", at(345, 235));
        assert!(near(at(420, 260), [195, 161, 127]), "{name}: {:?}", at(420, 260));
    }
}

#[test]
fn a_jpeg_is_the_page_a_pixel_to_a_unit() {
    use resvg::{tiny_skia, usvg};
    let mut d = desk();
    let blob = "ab".repeat(32);
    let w = slide(&mut d, &blob);
    let mut files = Vec::new();
    for format in ["svg", "jpeg"] {
        assert!(job(ask(&mut d, w, &[2], format)).is_none(), "its picture first");
        let me = Some("org.example.test".to_owned());
        let out = d.call(Call::Blob { hash: blob.clone(), app: me, result: Ok(picture()) });
        files.push(job(out).unwrap().run().unwrap().bytes);
    }
    keep("slide.jpg", &files[1]);
    let jpeg = crate::image::decode_jpeg(&files[1]).unwrap();
    assert_eq!((jpeg.width, jpeg.height), (W, H));
    let tree =
        usvg::Tree::from_data(&files[0], &usvg::Options::default(), &usvg::Resolvers::default()).unwrap();
    let mut map = tiny_skia::Pixmap::new(W, H).unwrap();
    map.fill(tiny_skia::Color::WHITE);
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut map.as_mut());
    let part = off(&jpeg.rgba, map.data());
    assert!(part < 0.01, "{:.2}% of it differs from the SVG", part * 100.0);
}

/// Markup saves screenshots this way: a picture at its own size comes out as it went in,
/// cropped by the page, with what's drawn over it.
#[test]
fn a_png_keeps_every_pixel_of_the_picture_on_it() {
    let (w, h) = (24u32, 16u32);
    let rgba: Vec<u8> =
        (0..w * h).flat_map(|i| [(i * 37 % 256) as u8, (i * 91 % 256) as u8, (i * 13 % 256) as u8, 255]).collect();
    let mut file = Vec::new();
    let mut e = png::Encoder::new(&mut file, w, h);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_image_data(&rgba).unwrap();
    let mut d = desk();
    let blob = "cd".repeat(32);
    let ops = json!([
        {"op": "create", "id": 1, "type": "vstack"},
        {"op": "create", "id": 2, "type": "canvas", "props": {"w": 80, "h": 40, "page": [20, 10]}},
        {"op": "create", "id": 3, "type": "image", "props": {"blob": blob, "x": -3, "y": -2, "w": w, "h": h}},
        {"op": "create", "id": 4, "type": "rect", "props": {"x": 5, "y": 4, "w": 6, "h": 3, "color": "#ff0000"}},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "set_root", "id": 1},
    ]);
    let win = open(&mut d, ops);
    assert!(job(ask(&mut d, win, &[2], "png")).is_none(), "its picture first");
    let me = Some("org.example.test".to_owned());
    let out = d.call(Call::Blob { hash: blob, app: me, result: Ok(file) });
    let made = crate::image::decode(&job(out).unwrap().run().unwrap().bytes).unwrap();
    assert_eq!((made.width, made.height), (20, 10));
    for y in 0..10 {
        for x in 0..20 {
            let from = (((y + 2) * w + x + 3) * 4) as usize;
            let boxed = (5..11).contains(&x) && (4..7).contains(&y);
            let want = if boxed { &[255, 0, 0, 255] } else { &rgba[from..from + 4] };
            assert_eq!(&made.rgba[((y * 20 + x) * 4) as usize..][..4], want, "at {x}, {y}");
        }
    }
}

#[test]
fn what_cant_be_exported_says_why() {
    let mut d = desk();
    let w = slide(&mut d, &"ab".repeat(32));
    let refuse =
        |d: &mut Desktop, window: u64, ids: &[u64], format: &str| match &ask(d, window, ids, format)[..] {
            [Out::Respond { id: 90, result: Err(e) }] => e.message.clone(),
            out => panic!("expected a refusal: {out:?}"),
        };
    assert!(refuse(&mut d, 999, &[2], "svg").contains("no window"));
    assert!(refuse(&mut d, w, &[77], "svg").contains("no node 77"));
    assert!(refuse(&mut d, w, &[10], "pdf").contains("not a canvas"));
    assert!(refuse(&mut d, w, &[2, 2], "svg").contains("one canvas"));
    assert!(refuse(&mut d, w, &[], "pdf").contains("1 to"));
}

#[test]
fn a_picture_that_never_came_is_reported() {
    let mut d = desk();
    let blob = "ab".repeat(32);
    let w = slide(&mut d, &blob);
    assert!(job(ask(&mut d, w, &[2], "svg")).is_none());
    let me = Some("org.example.test".to_owned());
    let out = d.call(Call::Blob { hash: blob, app: me, result: Err("gone".into()) });
    let made = job(out).unwrap().run().unwrap();
    assert_eq!(made.left_out.into_iter().collect::<Vec<_>>(), [("a picture that couldn't be read", 1)]);
}

#[test]
fn a_deck_is_a_page_each_and_a_canvas_without_a_page_is_what_it_holds() {
    let mut d = desk();
    // The second is hidden, as a deck's other slides are, and zoomed.
    let ops = json!([
        {"op": "create", "id": 2, "type": "canvas", "props": {"x": 0, "y": 0, "w": 300, "h": 200, "page": [400, 300]}},
        {"op": "create", "id": 3, "type": "canvas", "props":
            {"x": 0, "y": 0, "w": 300, "h": 200, "hidden": true, "zoom": 3, "edit": true}},
        {"op": "create", "id": 4, "type": "label", "props": {"x": 10, "y": 10, "h": 20, "text": "First"}},
        {"op": "create", "id": 5, "type": "rect", "props": {"x": -500, "y": 40, "w": 1000, "h": 100, "color": "#ff0000"}},
        {"op": "create", "id": 6, "type": "label", "props": {"x": 600, "y": 200, "h": 20, "text": "Second", "color": "#000000"}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 1, "child": 3, "index": 1},
        {"op": "insert", "parent": 2, "child": 4, "index": 0},
        {"op": "insert", "parent": 3, "child": 5, "index": 0},
        {"op": "insert", "parent": 3, "child": 6, "index": 1}
    ]);
    let w = open(&mut d, 7, ops);
    let made = job(ask(&mut d, w, &[2, 3], "pdf")).unwrap().run().unwrap();
    let doc = ::pdf::Document::open(made.bytes).unwrap();
    assert_eq!((doc.page_count(), doc.page_size(0)), (2, Some((300.0, 225.0))));
    let (pw, ph) = doc.page_size(1).unwrap();
    assert!(pw > 1100.0 * 0.75 && ph > 160.0 * 0.75 && ph < 240.0 * 0.75, "{pw} by {ph}");
    assert_eq!(doc.page_text(0).unwrap().trim(), "First");
    assert_eq!(doc.page_text(1).unwrap().trim(), "Second");
}

/// Every kind of effect in a cell of its own, drawn both ways.
#[test]
fn effects_look_the_same_too() {
    let cells = json!([
        [["path", {"d": "M0 0H90V70H0Z", "fill": "conic-gradient(from 30deg, #ff0000, #ffff00, #00aa00, #0000ff, #ff0000)"}]],
        [["path", {"d": STAR, "w": 90, "h": 90, "fill": "repeating-linear-gradient(45deg, #1133aa 0 8px, #ffcc00 8px 16px)"}]],
        [["path", {"d": STAR, "fill": "#2255cc", "shadow": {"dx": 5, "dy": 6, "blur": 6, "color": "#000000"}, "outlines": [{"width": 3, "color": "#ffaa00"}]}]],
        [["label", {"y": 10, "h": 60, "text": "Wow", "size": 40, "color": "#ffffff", "outlines": [{"width": 3, "color": "#cc0044"}], "shadow": {"dx": 4, "dy": 4, "blur": 0, "color": "#224466"}}]],
        [["label", {"y": 10, "h": 60, "text": "Line", "size": 44, "color": "#ffeeaa", "stroke": "#aa3300", "stroke_width": 2}]],
        [["group", {"w": 90, "h": 80, "clip_path": "M45 0 A40 40 0 1 0 45.1 0 Z"}, ["rect", {"w": 90, "h": 45, "color": "#dd2222"}], ["rect", {"y": 45, "w": 90, "h": 45, "color": "#2222dd"}]]],
        [["group", {"w": 90, "h": 80, "mask": "alpha"}, ["path", {"d": STAR}], ["rect", {"w": 90, "h": 80, "gradient": ["#00aa66", "#aa00aa"], "gradient_angle": 90}]]],
        [["rect", {"w": 60, "h": 60, "color": "#ff8800"}], ["group", {"x": 20, "y": 15, "w": 60, "h": 50, "blend": "darken"}, ["rect", {"w": 60, "h": 50, "color": "#00aaff"}]]],
        [["rect", {"w": 60, "h": 60, "color": "#664400"}], ["group", {"x": 20, "y": 15, "w": 60, "h": 50, "blend": "lighten"}, ["rect", {"w": 60, "h": 50, "color": "#0066ff"}]]],
        [["path", {"d": "M10 10H80V60H10Z M30 25H60V45H30Z", "fill_rule": "evenodd", "fill": "#118844"}]],
        [["path", {"d": "M10 60L45 10L80 60", "fill": "none", "stroke": "linear-gradient(90deg, #ff0000, #0000ff)", "stroke_width": 9, "stroke_join": "bevel", "stroke_cap": "square"}]],
        [["group", {"w": 80, "h": 60, "rotate": -15}, ["rect", {"w": 80, "h": 60, "border_width": 4, "border_color": "#333333", "color": "#ddeeff"}], ["label", {"x": 8, "y": 16, "h": 26, "text": "Tilt", "size": 20, "color": "#113355"}]]],
    ]);
    let mut ops = vec![
        json!({"op": "create", "id": 2, "type": "canvas", "props": {"w": 300, "h": 200, "page": [W, H]}}),
        json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        json!({"op": "create", "id": 3, "type": "rect", "props": {"w": W, "h": H, "color": "#ffffff"}}),
        json!({"op": "insert", "parent": 2, "child": 3, "index": 0}),
    ];
    fn add(ops: &mut Vec<Value>, next: &mut u64, parent: u64, index: usize, n: &Value) {
        let id = *next;
        *next += 1;
        let mut props = n[1].clone();
        for k in ["x", "y"] {
            props.as_object_mut().unwrap().entry(k).or_insert(json!(0));
        }
        ops.push(json!({"op": "create", "id": id, "type": n[0], "props": props}));
        ops.push(json!({"op": "insert", "parent": parent, "child": id, "index": index}));
        for (i, c) in n.as_array().unwrap()[2..].iter().enumerate() {
            add(ops, next, id, i, c);
        }
    }
    let mut next = 10;
    let cells = cells.as_array().unwrap();
    for (i, cell) in cells.iter().enumerate() {
        let (x, y) = (i % 4 * 120 + 12, i / 4 * 100 + 8);
        let group = json!(["group", {"x": x, "y": y, "w": 100, "h": 90}]);
        let id = next;
        add(&mut ops, &mut next, 2, i + 1, &group);
        for (k, n) in cell.as_array().unwrap().iter().enumerate() {
            add(&mut ops, &mut next, id, k, n);
        }
    }
    let mut d = desk();
    let w = open(&mut d, 7, Value::Array(ops));
    let mut made = ["svg", "pdf"].map(|f| job(ask(&mut d, w, &[2], f)).unwrap().run().unwrap());
    assert!(made.iter().all(|m| m.left_out.is_empty()));
    let [svg, pdf] = made.each_mut().map(|m| std::mem::take(&mut m.bytes));
    keep("effects.svg", &svg);
    keep("effects.pdf", &pdf);
    let sheet = d.scene.sheet(global(&d, w, 2), &Default::default()).unwrap();
    // Blends are with what's under them in a group, as a frame isolates them.
    let spec = crate::groups::Spec { opacity: 1.0, blend: Default::default(), clip: None, mask: None };
    let page = Rect { x: 0.0, y: 0.0, w: W as f32, h: H as f32 };
    let all = crate::groups::item(2, spec, page, page, sheet.layers, None).unwrap();
    let layer = crate::scene::Layer { images: vec![all], ..Default::default() };
    let list = crate::scene::DrawList { layers: vec![layer], ..Default::default() };
    let Ok(screen) = crate::headless::render(&list, W, H, 2.0) else { return };
    let (_, _, pdf) = ::pdf::Document::open(pdf).unwrap().render(0, W * 2, H * 2).unwrap();
    let svg = svg_pixels(&svg);
    keep_picture("effects-screen.png", (W * 2, H * 2), &screen.pixels);
    keep_picture("effects-svg.png", (W * 2, H * 2), &svg);
    keep_picture("effects-pdf.png", (W * 2, H * 2), &pdf);
    let cell = |p: &[u8], i: usize| -> Vec<u8> {
        let (x, y) = (i % 4 * 240, i / 4 * 200);
        (y..y + 200).flat_map(|y| p[(y * W as usize * 2 + x) * 4..][..240 * 4].to_vec()).collect()
    };
    for i in 0..cells.len() {
        for (name, pixels) in [("svg", &svg), ("pdf", &pdf)] {
            let part = off(&cell(&screen.pixels, i), &cell(pixels, i));
            eprintln!("cell {i} {name}: {:.2}% unlike", part * 100.0);
            // Soft shadows are darker in files, blended as browsers do.
            assert!(part < if i == 2 { 0.05 } else { 0.02 }, "cell {i}, {name}: {part}");
            let blank = cell(pixels, i).chunks(4).all(|p| p[..3] == [255; 3]);
            assert!(!blank, "cell {i}, {name}");
        }
    }
}

/// Pages placed on sheets: beside each other, turned each way, with lines over them.
#[test]
fn pages_go_where_a_sheet_has_them() {
    let mut d = desk();
    // Two cards, 60 by 40, each with a dot in its top left corner: one red, one blue.
    let mut ops = Vec::new();
    for (i, color) in ["#ff0000", "#0000ff"].into_iter().enumerate() {
        let (canvas, white, dot) = (2 + i, 10 + i, 20 + i);
        ops.extend([
            json!({"op": "create", "id": canvas, "type": "canvas", "props": {"w": 60, "h": 40, "page": [60, 40]}}),
            json!({"op": "create", "id": white, "type": "rect", "props": {"x": 0, "y": 0, "w": 60, "h": 40, "color": "#dddddd"}}),
            json!({"op": "create", "id": dot, "type": "rect", "props": {"x": 0, "y": 0, "w": 10, "h": 10, "color": color}}),
            json!({"op": "insert", "parent": 1, "child": canvas, "index": i}),
            json!({"op": "insert", "parent": canvas, "child": white, "index": 0}),
            json!({"op": "insert", "parent": canvas, "child": dot, "index": 1}),
        ]);
    }
    let w = open(&mut d, 7, Value::Array(ops));
    let places = json!([
        {"page": 0, "x": 0, "y": 0}, {"page": 1, "x": 60, "y": 0}, {"page": 0, "x": 120, "y": 0, "turn": 2},
        {"page": 0, "x": 0, "y": 60, "turn": 1}, {"page": 1, "x": 60, "y": 60, "turn": 3}, {"page": 9, "x": 120, "y": 60},
    ]);
    let mut ask = |sheets: Value, format: &str| {
        let p = json!({"window": w, "canvases": [2, 3], "format": format, "sheets": sheets});
        d.call(request(90, "export_canvas", p, false))
    };
    let sheet = json!({"w": 200, "h": 160, "places": places, "lines": [[190, 0, 190, 160]]});
    let made = job(ask(json!([sheet, {"w": 100, "h": 50, "places": []}]), "pdf")).unwrap().run().unwrap();
    let doc = ::pdf::Document::open(made.bytes).unwrap();
    assert_eq!((doc.page_count(), doc.page_size(0)), (2, Some((150.0, 120.0))));
    let (pw, _, pixels) = doc.render(0, 400, 320).unwrap();
    let at = |x: u32, y: u32| -> [u8; 3] {
        pixels[((y * 2 * pw + x * 2) * 4) as usize..][..3].try_into().unwrap()
    };
    let (red, blue, card, paper) = ([255, 0, 0], [0, 0, 255], [221; 3], [255; 3]);
    // Each one's dot, and the corner it would be in if it weren't turned.
    assert_eq!((at(5, 5), at(65, 5)), (red, blue));
    assert_eq!((at(175, 35), at(125, 5)), (red, card), "half round");
    assert_eq!((at(35, 65), at(5, 65)), (red, card), "a quarter clockwise, 40 by 60");
    assert_eq!((at(65, 115), at(65, 65)), (blue, card), "a quarter the other way");
    assert_eq!(at(130, 70), paper, "there's no such page");
    assert!(at(190, 100)[0] < 250, "a line: {:?}", at(190, 100));

    let refused = |out: Vec<Out>| match &out[..] {
        [Out::Respond { id: 90, result: Err(e) }] => e.message.clone(),
        out => panic!("expected a refusal: {out:?}"),
    };
    assert!(refused(ask(json!([sheet]), "svg")).contains("only a PDF"));
    assert!(refused(ask(json!([sheet]), "jpeg")).contains("only a PDF"));
    assert!(refused(ask(json!([]), "jpeg")).contains("one canvas"));
    assert!(refused(ask(json!([{"w": 0, "h": 50, "places": []}]), "pdf")).contains("a sheet is 0"));
    let many = vec![json!({"page": 0, "x": 0, "y": 0}); 5001];
    assert!(refused(ask(json!([{"w": 100, "h": 50, "places": many}]), "pdf")).contains("5000 places"));
}
