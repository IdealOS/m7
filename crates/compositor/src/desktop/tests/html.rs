//! `html` nodes: a page drawn from its tree, its links clicked and tabbed through.

use super::*;

/// A page with a link out, a link down the page, and the place it goes.
const PAGE: &str = r##"<p>Read <a href="https://example.com/a">the news</a> or
    <a href="#end">skip to the end</a>.</p>
    <div style="height: 2000px"></div>
    <p id="end">The end.</p>"##;

fn doc(html: &str) -> Value {
    serde_json::to_value(simplehtml::normalize(html)).unwrap()
}

/// A window with `PAGE` in a scroll view (app ids 2 and 3), and a button
/// after it (4). Returns the window, the scroll view and the page.
fn page(d: &mut Desktop) -> (u64, NodeId, NodeId) {
    let w = open(
        d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 200}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": doc(PAGE)}},
            {"op": "create", "id": 4, "type": "button", "props": {"label": "Done"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 1, "child": 4, "index": 1},
        ]),
    );
    d.relayout();
    (w, global(d, w, 2), global(d, w, 3))
}

/// Link `i`'s first box on screen, by its middle.
fn link_point(d: &mut Desktop, page: NodeId, i: usize) -> (f32, f32) {
    d.relayout();
    let (at, _) = d.scene.screen_rects()[&page];
    let r = d.scene.html_laid(page).unwrap().links[i].rects[0];
    (at.x + r.x + r.w / 2.0, at.y + r.y + r.h / 2.0)
}

#[test]
fn layout_reports_the_html_part_of_its_work_apart() {
    let mut d = desk();
    d.relayout();
    d.take_phases();
    page(&mut d);
    let p = d.take_phases();
    assert_eq!(p.html.nodes, 1, "one page laid out: {p:?}");
    assert!(p.html.runs >= 1 && p.html.time <= p.layout.time, "html is part of layout: {p:?}");
    // A window with no page lays out no html.
    open(&mut d, 2, widgets());
    d.relayout();
    let p = d.take_phases();
    assert!(p.layout.runs >= 1, "{p:?}");
    assert_eq!(p.html, crate::stats::Work::default(), "{p:?}");
}

#[test]
fn a_page_is_as_tall_as_its_tree_and_draws_its_text() {
    let mut d = desk();
    let (_, scroll, page) = page(&mut d);
    let laid = d.scene.html_laid(page).expect("laid out").clone();
    let rect = d.scene.layout_rect(page).unwrap();
    assert_eq!(laid.width, rect.w.round(), "laid out at the node's width");
    assert!(rect.h > 2000.0, "as tall as the page: {}", rect.h);
    assert!(d.scene.scroll_content(scroll).unwrap().1 > 2000.0, "and its scroll view scrolls it");
    // The doc isn't kept in the props: the scene has it parsed.
    assert_eq!(prop(&d, page, "doc"), Value::Null);
    // Words in one style, a space apart, are one run of text.
    let texts: Vec<String> = laid
        .items
        .iter()
        .filter_map(|i| match i {
            crate::html::Item::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t == "the news"), "{texts:?}");
    // Only what shows is drawn: the end of the page is scrolled out of view.
    let frame = d.draw_list().layers;
    let drawn: Vec<&str> = frame
        .iter()
        .flat_map(|l| l.texts.iter())
        .filter(|t| t.node == page)
        .map(|t| t.text.as_str())
        .collect();
    assert!(drawn.contains(&"the news"), "{drawn:?}");
    assert!(!drawn.contains(&"The end."), "{drawn:?}");
}

#[test]
fn clicking_a_link_tells_the_app_and_a_link_in_the_page_scrolls_there() {
    let mut d = desk();
    let (_, scroll, page) = page(&mut d);
    let at = link_point(&mut d, page, 0);
    let out = click(&mut d, at);
    assert_eq!(events(&out), vec![(3, "link".into(), json!({"href": "https://example.com/a", "index": 0}))]);
    let at = link_point(&mut d, page, 1);
    let out = click(&mut d, at);
    assert!(events(&out).is_empty(), "the app hears nothing: {out:?}");
    let scrolled = prop(&d, scroll, "_scroll").as_f64().unwrap();
    assert!(scrolled > 1900.0, "scrolled to the end: {scrolled}");
}

#[test]
fn tab_moves_through_a_pages_links_then_on_and_enter_follows_one() {
    let mut d = desk();
    let (w, _, page) = page(&mut d);
    let button = global(&d, w, 4);
    key(&mut d, Key::Tab);
    assert_eq!(d.focus, Some(page));
    assert_eq!(prop(&d, page, "_link"), json!(0));
    let out = key(&mut d, Key::Enter);
    assert_eq!(events(&out), vec![(3, "link".into(), json!({"href": "https://example.com/a", "index": 0}))]);
    key(&mut d, Key::Tab);
    assert_eq!((d.focus, prop(&d, page, "_link")), (Some(page), json!(1)), "the next link");
    key(&mut d, Key::Tab);
    assert_eq!(d.focus, Some(button), "then on past the page");
    key_with(&mut d, Key::Tab, Mods { shift: true, ..Mods::default() });
    assert_eq!((d.focus, prop(&d, page, "_link")), (Some(page), json!(1)), "back onto its last link");
    // The focused link has a ring round it.
    let frame = d.draw_list().layers;
    let ring = frame.iter().flat_map(|l| l.quads.iter()).any(|q| q.border_width == 2.0);
    assert!(ring);
}

#[test]
fn a_doc_that_isnt_a_tree_draws_nothing() {
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 3, "type": "vstack"},
            {"op": "create", "id": 2, "type": "html", "props": {"doc": {"version": 1, "nodes": "no"}}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]),
    );
    d.relayout();
    let page = global(&d, w, 2);
    assert!(d.scene.html_laid(page).is_none());
    assert_eq!(d.scene.layout_rect(page).unwrap().h, 0.0);
}

#[test]
fn a_pages_pictures_load_from_the_blobs_its_images_name() {
    let mut d = desk();
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 30, 20);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[200u8; 30 * 20 * 3]).unwrap();
    }
    let hash = "ab".repeat(32);
    // By Content-ID (an email's), by relative path (a help page's), or by web
    // URL (an article's, which feedd fetched).
    let page = r#"<p>Hi</p><img src="cid:Logo@X" alt="Logo"><img src="cid:missing" width="10" height="10">
        <img src="pics/Pane.png"><img src="https://Comics.example/1.png"><img src="https://comics.example/not-fetched.png">"#;
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 3, "type": "scroll", "props": {"h": 200}},
            {"op": "create", "id": 2, "type": "html", "props": {"doc": doc(page), "images": {"logo@x": hash, "pics/pane.png": hash, "https://comics.example/1.png": hash}}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]),
    );
    let me = Some("org.example.test".to_owned());
    let out = d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(png) });
    assert!(out.iter().all(|o| !matches!(o, Out::FetchBlob { .. })));
    let node = global(&d, w, 2);
    let pictures = |d: &mut Desktop| -> Vec<crate::scene::ImageItem> {
        d.relayout();
        d.draw_list().layers.iter().flat_map(|l| l.images.clone()).collect()
    };
    assert!(pictures(&mut d).is_empty(), "boxes while it decodes");
    assert!(d.finish_decoding(DECODE_WAIT));
    // Matched ignoring case, laid out at its own size, and drawn.
    assert_eq!(
        prop(&d, node, "_sizes"),
        json!({"logo@x": [30, 20], "pics/pane.png": [30, 20], "https://comics.example/1.png": [30, 20]})
    );
    let drawn = pictures(&mut d);
    assert_eq!(drawn.len(), 3, "only the pictures it has: {drawn:?}");
    assert_eq!((drawn[0].blob.as_str(), drawn[0].rect.w, drawn[0].rect.h), (hash.as_str(), 30.0, 20.0));
    assert!(drawn[0].pixels.as_ref().is_some_and(|p| p.width == 30));
    // Given no pictures, it draws boxes again.
    commit(&mut d, 2, w, json!([{"op": "set", "id": 2, "props": {"images": {}}}]));
    assert!(pictures(&mut d).is_empty());
    assert_eq!(prop(&d, node, "_sizes"), json!({}));
}

const DECODE_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

#[test]
fn a_large_picture_draws_a_box_with_a_button_that_asks_the_app_to_load_it() {
    let mut d = desk();
    let src = "https://www.nasa.example/Uploads/Orion.jpg";
    let tree = doc(&format!(r#"<p>The crew inspects Orion.</p><p><img src="{src}" alt=""></p>"#));
    let label = "Load picture (19 MB)";
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 600}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": tree, "largeImages": {src: label}}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
        ]),
    );
    d.relayout();
    let page = global(&d, w, 3);
    // Unsized and without alt text it would take no room; offered, it gets a box.
    let laid = d.scene.html_laid(page).unwrap().clone();
    let r = laid
        .items
        .iter()
        .find_map(|i| match i {
            crate::html::Item::Image { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("the picture");
    assert!(r.w > 100.0 && r.h > 50.0, "{r:?}");
    let drawn = d.draw_list().layers;
    assert!(drawn.iter().flat_map(|l| l.texts.iter()).any(|t| t.node == page && t.text == label));
    // Its button, in the middle of the box, asks the app, with the URL as given.
    let (at, _) = d.scene.screen_rects()[&page];
    let out = click(&mut d, (at.x + r.x + r.w / 2.0, at.y + r.y + r.h / 2.0));
    assert_eq!(events(&out), vec![(3, "load_image".into(), json!({"src": src}))]);
    // The box's corner isn't the button.
    let out = click(&mut d, (at.x + r.x + 4.0, at.y + r.y + 4.0));
    assert!(events(&out).is_empty(), "{out:?}");
}

#[test]
fn a_large_picture_loading_shows_a_bar_that_fills() {
    let mut d = desk();
    let src = "https://www.nasa.example/orion.jpg";
    let tree = doc(&format!(r#"<p><img src="{src}" alt=""></p>"#));
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 400}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": tree,
                "largeImages": {src: {"label": "Loading… 40%", "progress": 0.4}}}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
        ]),
    );
    d.relayout();
    let page = global(&d, w, 3);
    let frame = d.draw_list().layers;
    let accent = d.scene.style(page).accent;
    let quads: Vec<_> = frame
        .iter()
        .flat_map(|l| l.quads.iter())
        .filter(|q| q.radius == 3.0 && q.border_width == 0.0)
        .collect();
    assert_eq!(quads.len(), 2, "the bar's track and what's done: {quads:?}");
    let (track, done) = (quads[0], quads[1]);
    assert_eq!(done.color, accent);
    assert!(track.color.0[3] < accent.0[3], "the track is fainter");
    assert!((done.rect.w - track.rect.w * 0.4).abs() < 0.5, "{} of {}", done.rect.w, track.rect.w);
    assert!(frame.iter().flat_map(|l| l.texts.iter()).any(|t| t.text == "Loading… 40%"));
}
