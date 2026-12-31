//! Pictures of HTML as the renderer draws it, to look at: each test here is
//! ignored unless asked for, and writes PNGs to `$HTML_SHOTS` (see [`crate::html`]).

use protocol::{NodeKind, SceneOp};
use serde_json::json;

use crate::html;
use crate::scene::{ROOT, Scene};

/// `laid` drawn `w` by `h` on white, its top or its bottom, to a PNG
/// `name` in `$HTML_SHOTS`.
fn picture(laid: &html::Laid, w: f32, h: f32, bottom: bool, name: &str) {
    picture_with(laid, &protocol::Props::default(), w, h, bottom, name);
}

/// `picture`, of a node with props `p`.
fn picture_with(laid: &html::Laid, p: &protocol::Props, w: f32, h: f32, bottom: bool, name: &str) {
    let out = std::path::PathBuf::from(std::env::var("HTML_SHOTS").expect("HTML_SHOTS"));
    std::fs::create_dir_all(&out).unwrap();
    let style =
        crate::style::Scope::system(std::sync::Arc::new(crate::style::Sheet::system()), false).root(None);
    let mut layer = crate::scene::Layer::default();
    let view = crate::scene::Rect { x: 0.0, y: 0.0, w, h };
    layer.quads.push(html::plain(view, crate::scene::Rgba([255, 255, 255, 255]), view));
    let y = if bottom { h - laid.height } else { 0.0 };
    let at = crate::scene::Rect { x: 0.0, y, w, h: laid.height };
    html::draw(1, p, Some(laid), at, view, &style, &mut layer);
    let list = crate::scene::DrawList { layers: vec![layer], ..Default::default() };
    let img = crate::headless::render(&list, w as u32, h as u32, 2.0).unwrap();
    img.save_png(&out.join(name)).unwrap();
}

/// A clicked link's ring, on one line and wrapped, as a PNG in `$HTML_SHOTS`.
#[test]
#[ignore = "writes a picture to $HTML_SHOTS"]
fn link_ring_shots() {
    let html = "<body style='margin:20px;font:16px sans-serif;line-height:1.5'><p>Read \
        <a href='https://a.example/'>all of the news from the river</a> today.</p><p>Trams are back, and \
        <a href='https://b.example/'>the whole timetable for the riverside line, with the new night \
        service on Fridays and Saturdays, is on the operator's own page</a> now.</p>\
        <p>It is a good day to <a href='https://c.example/'>take a tram</a>.</p></body>";
    let doc = html::parse(serde_json::to_value(simplehtml::normalize(html)).unwrap()).unwrap();
    let mut fonts = crate::fonts::ui_only();
    let mut cache = html::Cache::default();
    let laid = html::lay_out(&doc, 380.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
    for i in 0..laid.links.len() {
        let props = serde_json::json!({"_focus": true, "_link": i});
        picture_with(&laid, props.as_object().unwrap(), 380.0, laid.height, false, &format!("ring-{i}.png"));
    }
}

/// As `html`'s own tests build it. A tree that makes layout run away: each div lists the next one twice,
/// so 41 nodes are 2^40 paragraphs. `parse` refuses a tree whose nodes
/// share children, so it's laid out as built.
fn runaway() -> std::sync::Arc<simplehtml::Doc> {
    let mut doc = simplehtml::normalize("<div><p>A paragraph of a page that never ends.</p></div>");
    let div = doc.nodes.iter().skip(1).position(|n| n.children.len() == 1).unwrap() + 1;
    let p = doc.nodes[div].children[0] as usize;
    let (div_node, p_node, text) =
        (doc.nodes[div].clone(), doc.nodes[p].clone(), doc.nodes[doc.nodes[p].children[0] as usize].clone());
    doc.nodes.truncate(1);
    doc.nodes[0].children = vec![1];
    for i in 1..=40u32 {
        doc.nodes.push(simplehtml::Node { children: vec![i + 1, i + 1], ..div_node.clone() });
    }
    doc.nodes.push(simplehtml::Node { children: vec![42], ..p_node });
    doc.nodes.push(text);
    std::sync::Arc::new(doc)
}

/// The end of a page cut short, and a page shown as text, as PNGs in
/// `$HTML_SHOTS`: `HTML_SHOTS=/tmp/shots cargo test -p compositor render_tests::html -- --ignored`.
#[test]
#[ignore = "writes pictures to look at"]
fn safety_net_pictures() {
    let mut fonts = crate::fonts::ui_only();
    let mut cache = html::Cache::default();
    let laid = html::lay_out(&runaway(), 480.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
    picture(&laid, 480.0, 240.0, true, "cut-short.png");
    let doc = simplehtml::normalize(
        "<h1>Winter sale</h1><p>Everything in the shop is <b>half price</b> this week.<br>Ends Sunday.</p>\
         <table><tr><td>Boots</td><td>$40</td></tr><tr><td>Scarves</td><td>$12</td></tr></table>\
         <p><a href='https://shop.example'>Shop now</a></p>",
    );
    let text = std::sync::Arc::new(html::plain_page(&doc));
    let laid = html::lay_out(&text, 480.0, &|_| None, &mut fonts, &mut cache, &mut Default::default());
    picture(&laid, 480.0, 300.0, false, "as-text.png");
}

/// Draws the simplehtml corpus's pages to PNGs in `$HTML_SHOTS`, to look at:
/// `HTML_SHOTS=/tmp/shots cargo test -p compositor render_tests::html -- --ignored`.
#[test]
#[ignore = "writes pictures to look at"]
fn corpus_pictures() {
    let out = std::path::PathBuf::from(std::env::var("HTML_SHOTS").expect("HTML_SHOTS"));
    std::fs::create_dir_all(&out).unwrap();
    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/html/corpus");
    for name in ["mail/newsletter", "mail/reply", "help/sample"] {
        let html = std::fs::read_to_string(corpus.join(format!("{name}.html"))).unwrap();
        for width in [360u32, 640] {
            let doc = serde_json::to_value(simplehtml::normalize(&html)).unwrap();
            let mut scene = Scene::new();
            let props = |v: serde_json::Value| v.as_object().unwrap().clone();
            scene.apply_all([
                SceneOp::Create {
                    id: 1,
                    kind: NodeKind::Vstack,
                    props: props(json!({"x": 0, "y": 0, "w": width, "h": 1400})),
                },
                SceneOp::Insert { parent: ROOT, child: 1, index: usize::MAX },
                SceneOp::Create { id: 2, kind: NodeKind::Html, props: props(json!({"doc": doc})) },
                SceneOp::Insert { parent: 1, child: 2, index: usize::MAX },
            ]);
            let mut layout = crate::layout::Layout::new(crate::fonts::ui_only());
            layout.run(&mut scene);
            let img = crate::headless::render(&scene.draw_list(), width, 1400, 1.0).unwrap();
            img.save_png(&out.join(format!("{}-{width}.png", name.replace('/', "-")))).unwrap();
        }
    }
}
