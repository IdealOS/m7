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

/// The ring round a clicked link is one round all its words; wrapped, one shape
/// round the lines that lie over each other, and one a line where they don't.
#[test]
fn a_clicked_link_has_one_ring() {
    // How many boxes and outlines a page's drawing gains when its first link is clicked.
    let rings = |html: &str| {
        let mut d = desk();
        let (w, _, page) = page(&mut d);
        commit(&mut d, 2, w, json!([{"op": "set", "id": 3, "props": {"doc": doc(html)}}]));
        d.relayout();
        let ringed = |d: &mut Desktop| {
            let list = d.draw_list();
            let accent = d.scene.sheet_style(NodeKind::Html, "").accent;
            let boxes = list.layers.iter().flat_map(|l| &l.quads);
            let boxes =
                boxes.filter(|q| q.border_color == accent && q.border_width == 2.0 && q.radius == 3.0);
            let rects: Vec<Rect> = boxes.map(|q| q.rect).collect();
            let paths = list.layers.iter().flat_map(|l| &l.paths).filter(|p| p.color == accent).count();
            (rects, paths)
        };
        let words = d.scene.html_laid(page).unwrap().links[0].rects.len();
        assert_eq!(ringed(&mut d), (vec![], 0));
        let at = link_point(&mut d, page, 0);
        click(&mut d, at);
        let (rects, paths) = ringed(&mut d);
        (words, rects, paths)
    };
    let (words, rects, paths) = rings("<p>See <a href='https://e.example/'>all of the news</a> today.</p>");
    assert!(words > 1, "a box a word: {words}");
    assert_eq!((rects.len(), paths), (1, 0), "{rects:?}");
    assert!(rects[0].w > 80.0, "round all of it: {rects:?}");
    // Two links on a line stay apart.
    let (_, rects, _) =
        rings("<p><a href='https://a.example/'>one two</a> <a href='https://b.example/'>three</a></p>");
    assert_eq!(rects.len(), 1);
    // Wrapped, its lines over each other.
    let long = "and on and on ".repeat(30);
    let (_, rects, paths) = rings(&format!("<p><a href='https://e.example/'>{long}</a></p>"));
    assert_eq!((rects.len(), paths), (0, 1));
    // Its second line ends before its first starts.
    let (_, rects, paths) = rings(
        "<div style='width:165px'><span style='display:inline-block;width:120px'>x</span>\
         <a href='https://e.example/'>first then</a></div>",
    );
    assert_eq!((rects.len(), paths), (2, 0), "{rects:?}");
}

#[test]
fn a_page_with_other_links_has_none_focused_and_tab_starts_at_its_first() {
    let mut d = desk();
    let (w, _, page) = page(&mut d);
    let at = link_point(&mut d, page, 0);
    click(&mut d, at);
    assert_eq!(prop(&d, page, "_link"), json!(0));
    // The same page again (one changed as it's written) keeps it.
    let again = format!("{PAGE}<p>More.</p>");
    commit(&mut d, 2, w, json!([{"op": "set", "id": 3, "props": {"doc": doc(&again)}}]));
    d.relayout();
    assert_eq!(prop(&d, page, "_link"), json!(0));
    // Another page, as a click on a link brings: the ring was on whichever
    // link had the same number.
    let next = "<p><a href='https://example.com/x'>x</a> <a href='https://example.com/y'>y</a></p>";
    commit(&mut d, 3, w, json!([{"op": "set", "id": 3, "props": {"doc": doc(next)}}]));
    d.relayout();
    assert_eq!((d.focus, prop(&d, page, "_link")), (Some(page), Value::Null));
    key(&mut d, Key::Tab);
    assert_eq!((d.focus, prop(&d, page, "_link")), (Some(page), json!(0)));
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

/// A CSS mask: the page's box shows its picture's shape in the box's own
/// colour, from a copy of the picture made once and kept.
#[test]
fn a_masks_picture_is_drawn_in_the_boxs_colour() {
    let mut d = desk();
    // A white dot on nothing: two pixels, the second see-through.
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 2, 1);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[255, 255, 255, 255, 0, 0, 0, 0]).unwrap();
    }
    let hash = "cd".repeat(32);
    let page = r#"<div style="width:16px;height:16px;background-color:#3366cc;mask-image:url(https://icons.example/menu.png);mask-size:16px;mask-repeat:no-repeat"></div>
        <div style="width:16px;height:16px;background-color:#3366cc;mask-image:url(https://icons.example/menu.png);mask-size:16px;mask-repeat:no-repeat"></div>
        <div style="width:16px;height:16px;background:url(https://icons.example/menu.png) no-repeat"></div>"#;
    let tree = serde_json::to_value(simplehtml::normalize_profile(page, simplehtml::Profile::Web)).unwrap();
    // A web page: only one (or an app's own) may have a mask.
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 3, "type": "scroll", "props": {"h": 200}},
            {"op": "create", "id": 2, "type": "html", "props": {"doc": tree, "webPage": true, "images": {"https://icons.example/menu.png": hash}}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]),
    );
    d.call(Call::Blob { hash: hash.clone(), app: Some("org.example.test".to_owned()), result: Ok(png) });
    assert!(d.finish_decoding(DECODE_WAIT));
    let pictures = |d: &mut Desktop| -> Vec<crate::scene::ImageItem> {
        d.relayout();
        d.draw_list().layers.iter().flat_map(|l| l.images.clone()).collect()
    };
    let drawn = pictures(&mut d);
    assert_eq!(drawn.len(), 3, "{drawn:?}");
    // The masks: a picture of their own by name, all the box's blue.
    let tinted = crate::image::tinted_blob(&hash, [0x33, 0x66, 0xcc, 0xff]);
    assert_eq!(drawn[0].blob, tinted);
    let pixels = drawn[0].pixels.as_ref().expect("the tinted copy");
    assert_eq!(pixels.rgba, [0x33, 0x66, 0xcc, 255, 0x33, 0x66, 0xcc, 0]);
    // One copy, shared by both boxes and kept from frame to frame.
    assert!(std::sync::Arc::ptr_eq(pixels, drawn[1].pixels.as_ref().unwrap()));
    assert!(std::sync::Arc::ptr_eq(pixels, pictures(&mut d)[0].pixels.as_ref().unwrap()));
    // An ordinary background of the same picture is the picture itself.
    assert_eq!(drawn[2].blob, hash);
    assert_eq!(drawn[2].pixels.as_ref().unwrap().rgba[..4], [255, 255, 255, 255]);
    // The copy holds the picture it was made from, so it goes when that does:
    // a minute after the page lets go of it.
    drop((drawn, pictures));
    assert_eq!(d.tinted.len(), 1);
    commit(&mut d, 2, w, json!([{"op": "set", "id": 2, "props": {"images": {}}}]));
    let t = std::time::Instant::now();
    d.tick(t);
    assert_eq!(d.tinted.len(), 1, "not a minute yet");
    d.tick(t + crate::desktop::IDLE_IMAGE_KEEP + std::time::Duration::from_secs(1));
    assert!(d.tinted.is_empty());
    assert_eq!(d.decoded_image_bytes(), 0);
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
        .filter(|q| q.radius == 3.0 && q.border_width == 0.0 && !q.is_shadow())
        .collect();
    assert_eq!(quads.len(), 2, "the bar's track and what's done: {quads:?}");
    let (track, done) = (quads[0], quads[1]);
    assert_eq!(done.color, accent);
    assert!(track.color.0[3] < accent.0[3], "the track is fainter");
    assert!((done.rect.w - track.rect.w * 0.4).abs() < 0.5, "{} of {}", done.rect.w, track.rect.w);
    assert!(frame.iter().flat_map(|l| l.texts.iter()).any(|t| t.text == "Loading… 40%"));
}

/// A window with `html` in a scroll view (app ids 2 and 3); returns the window
/// and the page.
fn window_of_page(d: &mut Desktop, html: &str) -> (u64, NodeId) {
    let w = open(
        d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 300}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": doc(html)}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
        ]),
    );
    d.relayout();
    (w, global(d, w, 3))
}

fn page_of(d: &mut Desktop, html: &str) -> NodeId {
    window_of_page(d, html).1
}

/// Run `text`'s rectangle on screen, as laid out in `page`.
fn run_rect(d: &mut Desktop, page: NodeId, text: &str) -> Rect {
    d.relayout();
    let (at, _) = d.scene.screen_rects()[&page];
    let laid = d.scene.html_laid(page).unwrap();
    let r = laid
        .items
        .iter()
        .find_map(|i| match i {
            crate::html::Item::Text { rect, text: t, font, .. } if t == text => {
                Some(Rect { w: rect.w - font.size, ..*rect })
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no run {text:?}"));
    Rect { x: at.x + r.x, y: at.y + r.y, ..r }
}

fn command(d: &mut Desktop, c: char) {
    key_with(d, Key::Char(c), Mods { logo: true, ..Mods::default() });
}

#[test]
fn dragging_over_a_pages_text_selects_it_and_command_c_copies_it() {
    let mut d = desk();
    let page = page_of(&mut d, "<p>Hello world</p><p>Second line</p>");
    let first = run_rect(&mut d, page, "Hello world");
    let second = run_rect(&mut d, page, "Second line");
    // From the start of the first paragraph to the middle of the second.
    let from = (first.x + 1.0, first.y + first.h / 2.0);
    let to = (second.x + second.w * 0.45, second.y + second.h / 2.0);
    let out = drag(&mut d, from, to);
    assert!(events(&out).is_empty(), "the app hears nothing: {out:?}");
    assert_eq!(d.focus, Some(page), "the page has the keyboard");
    let sel = prop(&d, page, "_sel");
    assert_eq!(sel.as_array().map(Vec::len), Some(2), "a box on each line: {sel}");
    command(&mut d, 'c');
    let copied = d.clipboard.text.clone();
    assert!(copied.starts_with("Hello world\nSec") && !copied.contains("line"), "{copied:?}");
    // The selection is drawn: a box behind each line's selected words.
    let boxes = |d: &mut Desktop| {
        let frame = d.draw_list().layers;
        frame
            .iter()
            .flat_map(|l| l.quads.iter())
            .filter(|q| q.rect.y >= first.y - 1.0 && q.rect.h > 0.0)
            .count()
    };
    let with = boxes(&mut d);
    // A click elsewhere in the page drops it.
    click(&mut d, (second.x + 2.0, second.y + 2.0));
    command(&mut d, 'c');
    assert_eq!(d.clipboard.text, copied, "nothing selected: the clipboard keeps its text");
    assert_eq!(prop(&d, page, "_sel"), json!([]));
    assert_eq!(boxes(&mut d), with - 2, "its boxes are gone");
}

#[test]
fn command_a_selects_a_whole_page_and_copies_its_blocks_and_breaks_as_lines() {
    let mut d = desk();
    let page = page_of(
        &mut d,
        "<h1>Title</h1><p>One <b>bold</b> word<br>and a break</p><ul><li>First</li><li>Second</li></ul>",
    );
    let title = run_rect(&mut d, page, "Title");
    click(&mut d, (title.x + 2.0, title.y + 2.0));
    command(&mut d, 'a');
    command(&mut d, 'c');
    assert_eq!(d.clipboard.text, "Title\nOne bold word\nand a break\nFirst\nSecond");
}

#[test]
fn a_line_wrapped_in_a_paragraph_copies_as_a_space() {
    let mut d = desk();
    let words = "word ".repeat(60);
    let page = page_of(&mut d, &format!("<p>{}</p>", words.trim()));
    let laid = d.scene.html_laid(page).unwrap().clone();
    let lines = laid.items.iter().filter(|i| matches!(i, crate::html::Item::Text { .. })).count();
    assert!(lines > 1, "the paragraph wraps");
    let at = center(&mut d, page);
    click(&mut d, at);
    command(&mut d, 'a');
    command(&mut d, 'c');
    assert_eq!(d.clipboard.text, words.trim());
}

#[test]
fn a_double_click_selects_a_word_and_a_triple_click_its_paragraph() {
    let mut d = desk();
    let page = page_of(&mut d, "<p>Hello world</p><p>Other</p>");
    let r = run_rect(&mut d, page, "Hello world");
    let at = (r.x + r.w * 0.8, r.y + r.h / 2.0);
    click(&mut d, at);
    click(&mut d, at);
    command(&mut d, 'c');
    assert_eq!(d.clipboard.text, "world");
    click(&mut d, at);
    command(&mut d, 'c');
    assert_eq!(d.clipboard.text, "Hello world");
}

#[test]
fn shift_click_extends_the_selection() {
    let mut d = desk();
    let page = page_of(&mut d, "<p>Hello world</p>");
    let r = run_rect(&mut d, page, "Hello world");
    click(&mut d, (r.x + 1.0, r.y + r.h / 2.0));
    d.input(Input::Modifiers(Mods { shift: true, ..Mods::default() }));
    click(&mut d, (r.x + r.w - 1.0, r.y + r.h / 2.0));
    d.input(Input::Modifiers(Mods::default()));
    command(&mut d, 'c');
    assert_eq!(d.clipboard.text, "Hello world");
}

#[test]
fn a_drag_that_starts_on_a_link_selects_and_doesnt_follow_it() {
    let mut d = desk();
    let page = page_of(&mut d, r#"<p>Read <a href="https://example.com/a">the news</a> today</p>"#);
    let link = run_rect(&mut d, page, "the news");
    let today = run_rect(&mut d, page, "today");
    let out = drag(&mut d, (link.x + 2.0, link.y + 4.0), (today.x + today.w - 1.0, today.y + 4.0));
    assert!(events(&out).is_empty(), "not followed: {out:?}");
    command(&mut d, 'c');
    assert_eq!(d.clipboard.text, "the news today");
    // A click on it, without moving, still follows it.
    let out = click(&mut d, (link.x + 2.0, link.y + 4.0));
    assert_eq!(events(&out), vec![(3, "link".into(), json!({"href": "https://example.com/a", "index": 0}))]);
}

#[test]
fn a_secondary_click_on_selected_text_offers_copy() {
    let mut d = desk();
    let page = page_of(&mut d, "<p>Hello world</p>");
    let r = run_rect(&mut d, page, "Hello world");
    let mid = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    // Nothing selected: no menu.
    click(&mut d, mid);
    right_click(&mut d, mid);
    assert!(d.menu.is_none());
    command(&mut d, 'a');
    right_click(&mut d, mid);
    assert_eq!(
        d.menu.as_ref().map(|m| m.labels.clone()),
        Some(["Copy", "Select All", "Speak Selection"].map(str::to_owned).to_vec())
    );
    key(&mut d, Key::Enter);
    assert_eq!(d.clipboard.text, "Hello world");
}

#[test]
fn a_selection_drops_when_the_page_is_laid_out_again() {
    let mut d = desk();
    let (w, page) = window_of_page(&mut d, "<p>Hello world</p>");
    let r = run_rect(&mut d, page, "Hello world");
    click(&mut d, (r.x + 2.0, r.y + 2.0));
    command(&mut d, 'a');
    let other = doc("<p>Something else</p><p>entirely, and longer</p>");
    commit(&mut d, 2, w, json!([{"op": "set", "id": 3, "props": {"doc": other}}]));
    d.relayout();
    let laid = d.scene.html_laid(page).unwrap();
    let now = [laid.width as f64, laid.items.len() as f64];
    let p = &d.scene.node(page).unwrap().props;
    assert!(crate::html::selection(p, &now).is_none(), "not drawn over the new page");
    command(&mut d, 'c');
    assert_ne!(d.clipboard.text, "Hello world", "the old selection isn't copied");
}

#[test]
fn over_a_pages_text_the_pointer_is_an_i_beam_and_over_a_link_a_pointing_hand() {
    let mut d = desk();
    let page = page_of(&mut d, r#"<p>Read <a href="https://example.com/a">the news</a></p>"#);
    let text = run_rect(&mut d, page, "Read");
    let link = run_rect(&mut d, page, "the news");
    move_to(&mut d, (text.x + 2.0, text.y + 4.0));
    assert_eq!(d.cursor_shape(), crate::cursor::Shape::Text);
    move_to(&mut d, (link.x + 2.0, link.y + 4.0));
    assert_eq!(d.cursor_shape(), crate::cursor::Shape::Link);
    // A summary is pressed, not followed: the arrow.
    let page = page_of(&mut d, "<details><summary>More</summary><p>Hidden</p></details>");
    let summary = run_rect(&mut d, page, "More");
    move_to(&mut d, (summary.x + 2.0, summary.y + 4.0));
    assert_eq!(d.cursor_shape(), crate::cursor::Shape::Arrow);
}

/// In an app listening for copies (onCopy on the window's content), a page
/// with something selected copies its own text; with nothing selected, the
/// app hears the copy.
#[test]
fn a_selected_page_copies_its_text_before_the_app_hears_copy() {
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 300}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": doc("<p>Hello world</p>")}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "listen", "id": 2, "events": ["copy"]},
        ]),
    );
    d.relayout();
    let page = global(&d, w, 3);
    let hello = run_rect(&mut d, page, "Hello world");
    click(&mut d, (hello.x + 2.0, hello.y + 2.0));
    assert_eq!(d.focus, Some(page));
    let cmd = Mods { logo: true, ..Mods::default() };
    let out = d.input(Input::Key { key: Key::Char('c'), mods: cmd }).1;
    assert!(events(&out).iter().any(|(n, e, _)| *n == 2 && e == "copy"), "nothing selected: the app's");
    command(&mut d, 'a');
    let out = d.input(Input::Key { key: Key::Char('c'), mods: cmd }).1;
    assert!(events(&out).iter().all(|(_, e, _)| e != "copy"));
    assert_eq!(d.clipboard.text, "Hello world");
}

/// Ask page `page`'s window `w` (app node 3) to find `text`, match `at`
/// current; returns the window events that came of it once laid out.
fn find(d: &mut Desktop, w: u64, text: &str, at: usize) -> Vec<(NodeId, String, Value)> {
    let find = json!({"text": text, "at": at});
    let mut out = d.call(request(
        9,
        "commit",
        json!({"window": w, "ops": [{"op": "set", "id": 3, "props": {"find": find}}]}),
        false,
    ));
    d.relayout();
    out.extend(d.take_outs());
    events(&out)
}

/// What page `page` shows as found: each rectangle, and whether it's current.
fn found(d: &Desktop, page: NodeId) -> Vec<(Rect, bool)> {
    prop(d, page, "_found")
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| {
                    let n = |i: usize| r[i].as_f64().unwrap() as f32;
                    (Rect { x: n(0), y: n(1), w: n(2), h: n(3) }, n(4) == 1.0)
                })
                .collect()
        })
        .unwrap_or_default()
}

const FIND_PAGE: &str = r#"<p>The cat sat.</p><div style="height: 2000px"></div>
    <p>Another <b>CAT</b> here, and a category.</p>"#;

#[test]
fn find_in_page_highlights_every_match_and_scrolls_to_the_current_one() {
    let mut d = desk();
    let (w, page) = window_of_page(&mut d, FIND_PAGE);
    let scroll = d.scene.parent(page).unwrap();
    let events = find(&mut d, w, "cat", 0);
    assert_eq!(events, vec![(3, "found".into(), json!({"count": 3, "at": 0}))]);
    let f = found(&d, page);
    assert_eq!(f.len(), 3, "{f:?}");
    assert_eq!(f.iter().filter(|(_, current)| *current).count(), 1);
    // The first is on screen: nothing scrolls.
    assert_eq!(prop(&d, scroll, "_scroll").as_f64().unwrap_or(0.0), 0.0);
    let cat = run_rect(&mut d, page, "The cat sat.");
    let (at, _) = d.scene.screen_rects()[&page];
    assert!(f[0].1 && (at.y + f[0].0.y - cat.y).abs() < 1.0, "{f:?} {cat:?}");
    assert!(f[0].0.w > 0.0 && f[0].0.w < cat.w / 2.0, "only the word: {f:?}");
    // The next one, in another case and in bold, far down: scrolled to.
    let events = find(&mut d, w, "cat", 1);
    assert_eq!(events, vec![(3, "found".into(), json!({"count": 3, "at": 1}))]);
    let (current, _) = found(&d, page)[1];
    assert!(found(&d, page)[1].1);
    d.relayout();
    let rects = d.scene.screen_rects();
    let (at, view) = (rects[&page].0, rects[&scroll].0);
    let y = at.y + current.y;
    assert!(y >= view.y && y + current.h <= view.y + view.h, "in view: {y} in {view:?}");
    // Past the last is the last.
    let events = find(&mut d, w, "cat", 7);
    assert_eq!(events, vec![(3, "found".into(), json!({"count": 3, "at": 2}))]);
}

#[test]
fn find_matches_across_runs_and_lines_and_stops_when_asked() {
    let mut d = desk();
    let (w, page) = window_of_page(&mut d, FIND_PAGE);
    // "another cat" is two runs (plain, bold) with a space between.
    let events = find(&mut d, w, "Another  CAT", 0);
    assert_eq!(events, vec![(3, "found".into(), json!({"count": 1, "at": 0}))]);
    assert!(found(&d, page).len() >= 2, "a rectangle in each run");
    let events = find(&mut d, w, "dog", 0);
    assert_eq!(events, vec![(3, "found".into(), json!({"count": 0, "at": 0}))]);
    assert!(found(&d, page).is_empty());
    find(&mut d, w, "cat", 0);
    let events = find(&mut d, w, "", 0);
    assert_eq!(events, vec![(3, "found".into(), json!({"count": 0, "at": 0}))]);
    assert_eq!(prop(&d, page, "_found"), Value::Null);
}

#[test]
fn a_page_laid_out_again_finds_again() {
    let mut d = desk();
    let (w, page) = window_of_page(&mut d, FIND_PAGE);
    find(&mut d, w, "cat", 0);
    let other = doc("<p>A new page about a cat.</p>");
    let mut out = d.call(request(
        2,
        "commit",
        json!({"window": w, "ops": [{"op": "set", "id": 3, "props": {"doc": other}}]}),
        false,
    ));
    d.relayout();
    out.extend(d.take_outs());
    let events = events(&out);
    assert_eq!(events, vec![(3, "found".into(), json!({"count": 1, "at": 0}))]);
    let laid = d.scene.html_laid(page).unwrap();
    assert_eq!(prop(&d, page, "_found_for"), json!([laid.width as f64, laid.items.len() as f64]));
}

fn shift(d: &mut Desktop, key: Key) {
    key_with(d, key, Mods { shift: true, ..Mods::default() });
}

fn copied(d: &mut Desktop) -> String {
    command(d, 'c');
    d.clipboard.text.clone()
}

#[test]
fn shift_and_the_arrows_select_from_the_caret_a_click_leaves() {
    let mut d = desk();
    let (_, page) = window_of_page(&mut d, "<p>Hello brave world</p><p>Second line here</p>");
    let r = run_rect(&mut d, page, "Hello brave world");
    // At the very start of the line.
    click(&mut d, (r.x + 0.5, r.y + r.h / 2.0));
    for _ in 0..5 {
        shift(&mut d, Key::Right);
    }
    assert_eq!(copied(&mut d), "Hello");
    shift(&mut d, Key::Left);
    assert_eq!(copied(&mut d), "Hell");
    // A word at a time with Alt.
    shift(&mut d, Key::Right);
    key_with(&mut d, Key::Right, Mods { shift: true, alt: true, ..Mods::default() });
    assert_eq!(copied(&mut d), "Hello brave");
    // A line down: into the next paragraph, at about the same place.
    shift(&mut d, Key::Down);
    let text = copied(&mut d);
    assert!(text.starts_with("Hello brave world\nSecond"), "{text:?}");
    // Back up again.
    shift(&mut d, Key::Up);
    assert_eq!(copied(&mut d), "Hello brave");
}

#[test]
fn shift_and_an_arrow_with_nothing_selected_starts_at_the_top_of_the_page() {
    let mut d = desk();
    let (_, page) = window_of_page(&mut d, "<p>First words</p><p>And more</p>");
    let r = run_rect(&mut d, page, "First words");
    // Clicked, then the selection let go of by a click elsewhere in the window.
    click(&mut d, (r.x + 0.5, r.y + r.h / 2.0));
    d.read_sels.clear();
    shift(&mut d, Key::Right);
    shift(&mut d, Key::Right);
    assert_eq!(copied(&mut d), "Fi");
    // Past the end of the page, the end.
    for _ in 0..4 {
        shift(&mut d, Key::Down);
    }
    assert_eq!(copied(&mut d), "First words\nAnd more");
}

/// A page with a closed and an open `<details>` (#708).
const DETAILS: &str = r##"<details><summary>Why is the sky blue?</summary><p>Scattering.</p></details>
    <details open><summary>Read <a href="https://example.com/more">more</a></summary><p>Open already.</p></details>
    <p>After</p>"##;

/// The texts html node `page` draws.
fn drawn_texts(d: &mut Desktop, page: NodeId) -> Vec<String> {
    d.relayout();
    d.scene
        .html_laid(page)
        .unwrap()
        .items
        .iter()
        .filter_map(|i| match i {
            crate::html::Item::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn choosing_a_summary_opens_and_closes_its_details() {
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 300}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": doc(DETAILS)}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
        ]),
    );
    d.relayout();
    let page = global(&d, w, 3);
    assert!(!drawn_texts(&mut d, page).iter().any(|t| t.contains("Scattering")), "closed");
    let height = d.scene.layout_rect(page).unwrap().h;
    // A click anywhere on the summary's row opens it, telling the app nothing.
    let laid = d.scene.html_laid(page).unwrap().clone();
    let summary = laid.links.iter().position(|l| l.link == simplehtml::layout::TOGGLE).unwrap();
    let (at, _) = d.scene.screen_rects()[&page];
    let row = laid.links[summary].rects[0];
    let out = click(&mut d, (at.x + row.x + row.w - 4.0, at.y + row.y + row.h / 2.0));
    assert!(events(&out).is_empty(), "{out:?}");
    assert!(drawn_texts(&mut d, page).iter().any(|t| t.contains("Scattering")), "opened");
    assert!(d.scene.layout_rect(page).unwrap().h > height, "and the page grew");
    // And again closes it.
    let out = click(&mut d, (at.x + row.x + 4.0, at.y + row.y + row.h / 2.0));
    assert!(events(&out).is_empty(), "{out:?}");
    assert!(!drawn_texts(&mut d, page).iter().any(|t| t.contains("Scattering")), "closed again");
    // Tab reaches the summary like a link; Space and Enter open and close it.
    // (Clicking put the keyboard in the page, so take it out first: Shift-Tab
    // there only goes round the page's own links.)
    d.focus = None;
    key(&mut d, Key::Tab);
    assert_eq!((d.focus, prop(&d, page, "_link")), (Some(page), json!(summary)));
    key(&mut d, Key::Char(' '));
    assert!(drawn_texts(&mut d, page).iter().any(|t| t.contains("Scattering")), "Space opened it");
    key(&mut d, Key::Enter);
    assert!(!drawn_texts(&mut d, page).iter().any(|t| t.contains("Scattering")), "Enter closed it");
    // A link in a summary is still a link: it's followed, and doesn't close
    // the open details around it.
    let more = d.scene.html_laid(page).unwrap().links.iter().position(|l| l.link == 0).unwrap();
    let at = link_point(&mut d, page, more);
    let out = click(&mut d, at);
    assert_eq!(
        events(&out),
        vec![(3, "link".into(), json!({"href": "https://example.com/more", "index": more}))]
    );
    assert!(drawn_texts(&mut d, page).iter().any(|t| t.contains("Open already")));
    // A new doc from the app starts from its own tree again.
    commit(&mut d, 9, w, json!([{"op": "set", "id": 3, "props": {"doc": doc(DETAILS)}}]));
    assert!(!drawn_texts(&mut d, page).iter().any(|t| t.contains("Scattering")));
}

/// Invoker buttons (#710): in a help page, a button with a custom command
/// sends it to the app, with the text of what it's for; an untrusted page's
/// buttons are only text.
#[test]
fn a_help_pages_command_button_sends_its_command_and_its_targets_text() {
    const PAGE: &str = "<pre id=ex>osctl db query '{\"type\":\"Note\"}'\n  --fields title</pre>\
        <p><button commandfor=ex command=--copy>Copy</button> \
        <button command=--open-terminal>Open Terminal</button></p>";
    let first_party = serde_json::to_value(simplehtml::normalize_first_party(PAGE)).unwrap();
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 300}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": first_party, "firstParty": true}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
        ]),
    );
    d.relayout();
    let page = global(&d, w, 3);
    let laid = d.scene.html_laid(page).unwrap().clone();
    let buttons: Vec<usize> =
        (0..laid.links.len()).filter(|&i| laid.links[i].link == simplehtml::layout::COMMAND).collect();
    assert_eq!(buttons.len(), 2);
    // A click: the command, what it's for, and its text, indents kept.
    let at = link_point(&mut d, page, buttons[0]);
    let out = click(&mut d, at);
    let text = "osctl db query '{\"type\":\"Note\"}'\n  --fields title";
    assert_eq!(
        events(&out),
        vec![(3, "command".into(), json!({"command": "--copy", "for": "ex", "text": text}))]
    );
    // Tab and Space, as a button: one for nothing in particular.
    d.focus = None;
    key(&mut d, Key::Tab);
    key(&mut d, Key::Tab);
    assert_eq!(prop(&d, page, "_link"), json!(buttons[1]));
    let out = key(&mut d, Key::Char(' '));
    assert_eq!(events(&out), vec![(3, "command".into(), json!({"command": "--open-terminal"}))]);

    // The same page, untrusted: nothing to choose.
    commit(&mut d, 9, w, json!([{"op": "set", "id": 3, "props": {"doc": doc(PAGE), "firstParty": false}}]));
    d.relayout();
    assert!(d.scene.html_laid(page).unwrap().links.is_empty());
}

#[test]
fn a_page_from_outside_the_app_is_on_white_in_a_dark_theme() {
    let mut d = desk();
    d.scene.set_reduce_motion(true);
    let (w, _, page) = page(&mut d);
    let white = |d: &mut Desktop| {
        let at = d.scene.screen_rects()[&page].0;
        let layers = d.draw_list().layers;
        layers.iter().flat_map(|l| &l.quads).any(|q| q.rect == at && q.color.0 == [255; 4])
    };
    assert!(!white(&mut d), "a light theme's window shows through");
    d.scene.set_dark(true);
    d.relayout();
    assert!(white(&mut d), "its text is dark, so it needs the white page it was written for");
    // An app's own page (its help) turns dark instead.
    let help = serde_json::to_value(simplehtml::normalize_first_party(PAGE)).unwrap();
    commit(&mut d, 9, w, json!([{"op": "set", "id": 3, "props": {"doc": help, "firstParty": true}}]));
    d.relayout();
    assert!(!white(&mut d));
    // So does an outside page whose node asks it to follow the theme (a
    // feed's article), its dark text turned light, and it stays untrusted.
    commit(
        &mut d,
        9,
        w,
        json!([{"op": "set", "id": 3, "props": {"doc": doc(PAGE), "firstParty": false, "followTheme": true}}]),
    );
    d.relayout();
    assert!(!white(&mut d), "it follows the theme, so it needs no white page");
    let laid = d.scene.html_laid(page).unwrap().clone();
    assert_ne!(laid.doc.profile, simplehtml::Profile::FirstParty);
    let layers = d.draw_list().layers;
    let words: Vec<_> = layers.iter().flat_map(|l| &l.texts).filter(|t| t.node == page).collect();
    assert!(!words.is_empty());
    let light = |c: [u8; 4]| c[0] as u32 + c[1] as u32 + c[2] as u32 > 3 * 128;
    assert!(words.iter().all(|t| light(t.color.0)), "its text is turned light");
    // And back: without it, white again.
    commit(&mut d, 9, w, json!([{"op": "set", "id": 3, "props": {"followTheme": false}}]));
    d.relayout();
    assert!(white(&mut d), "set back, it's on white again");
}

#[test]
fn a_pages_text_scales_and_its_boxes_dont() {
    let mut d = desk();
    let (w, _, page) = page(&mut d);
    let news = |d: &mut Desktop| {
        d.relayout();
        let laid = d.scene.html_laid(page).unwrap().clone();
        let size = laid
            .items
            .iter()
            .find_map(|i| match i {
                crate::html::Item::Text { text, font, .. } if text == "the news" => Some(font.size),
                _ => None,
            })
            .unwrap();
        (size, laid.height)
    };
    let (size, height) = news(&mut d);
    let set = |d: &mut Desktop, v: Value| {
        commit(d, 9, w, json!([{"op": "set", "id": 3, "props": {"textScale": v}}]));
        news(d)
    };
    let (bigger, taller) = set(&mut d, json!(1.5));
    assert_eq!(bigger, size * 1.5);
    assert!(taller > height && taller < height + 200.0, "the 2000px box stays: {height} to {taller}");
    assert_eq!(set(&mut d, json!(100)).0, size * 3.0, "within limits");
    assert_eq!(set(&mut d, Value::Null), (size, height), "and back");
}

/// A picture whose `width` and `height` fix its box is fetched only once it's
/// within a view of what its scroll view shows; once here, the shape those
/// give, it's drawn without laying the page out again. One sized by itself
/// is fetched at once, and one whose own shape differs lays the page out
/// again (#1045).
#[test]
fn pictures_far_below_the_view_are_fetched_only_as_it_scrolls_near() {
    let mut d = desk();
    let png = |w: u32, h: u32| {
        let mut png = Vec::new();
        let mut enc = png::Encoder::new(&mut png, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![200u8; (w * h * 3) as usize]).unwrap();
        png
    };
    let (near, far, loose, odd) = ("ab".repeat(32), "cd".repeat(32), "ef".repeat(32), "12".repeat(32));
    let page = r#"<body style="margin:0"><img src="cid:near" width="30" height="20"><img src="cid:loose">
        <img src="cid:odd" width="30" height="30">
        <div style="height:3000px"></div><img src="cid:far" width="30" height="20"></body>"#;
    let images = json!({"near": near, "far": far, "loose": loose, "odd": odd});
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 3, "type": "scroll", "props": {"h": 200}},
            {"op": "create", "id": 2, "type": "html", "props": {"doc": doc(page), "images": images}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]),
    );
    d.relayout();
    d.relayout();
    let fetched = |d: &mut Desktop| -> Vec<String> {
        let mut out: Vec<String> = d
            .take_outs()
            .into_iter()
            .filter_map(|o| match o {
                Out::FetchBlob { hash, .. } => Some(hash),
                _ => None,
            })
            .collect();
        out.sort();
        out
    };
    let mut first = fetched(&mut d);
    first.extend(d.fetching.iter().map(|(_, h)| h.clone()));
    first.sort();
    first.dedup();
    assert!(first.contains(&near) && first.contains(&loose) && first.contains(&odd), "{first:?}");
    assert!(!first.contains(&far), "far below the view: not yet");

    // Here and decoded: drawn; the one the shape its attributes give isn't laid
    // out for, the others are.
    let me = Some("org.example.test".to_owned());
    for (hash, (pw, ph)) in [(&near, (30, 20)), (&loose, (30, 20)), (&odd, (30, 20))] {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(png(pw, ph)) });
    }
    assert!(d.finish_decoding(DECODE_WAIT));
    let node = global(&d, w, 2);
    assert_eq!(prop(&d, node, "_sizes"), json!({"loose": [30, 20], "odd": [30, 20]}));
    assert_eq!(prop(&d, node, "_ready"), json!({"near": true, "loose": true, "odd": true}));
    d.relayout();
    let drawn: Vec<String> =
        d.draw_list().layers.iter().flat_map(|l| l.images.iter().map(|i| i.blob.clone())).collect();
    assert!(drawn.contains(&near), "drawn from _ready: {drawn:?}");

    // Scrolled near it: fetched.
    let scroll = global(&d, w, 3);
    d.scroll_by(scroll, 2700.0);
    d.relayout();
    assert!(fetched(&mut d).contains(&far) || d.fetching.iter().any(|(_, h)| *h == far));
}

/// A page whose app passed `onSelect` (`selectEvents`) is told what's
/// selected once the selection settles, and when it's dropped, but not told
/// the same thing twice (#1041).
#[test]
fn a_page_that_asks_is_told_its_selection_once_it_settles() {
    let mut d = desk();
    let (w, page) = window_of_page(&mut d, "<p>Hello world</p><p>Second line</p>");
    commit(&mut d, 2, w, json!([{"op": "set", "id": 3, "props": {"selectEvents": true}}]));
    let selects = |out: &[Out]| -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "select").map(|(_, _, v)| v).collect()
    };
    let first = run_rect(&mut d, page, "Hello world");
    let second = run_rect(&mut d, page, "Second line");
    let out =
        drag(&mut d, (first.x + 1.0, first.y + first.h / 2.0), (first.x + first.w, first.y + first.h / 2.0));
    assert_eq!(selects(&out), [json!({"text": "Hello world"})]);

    // All of it, with the keys.
    let out = d.input(Input::Key { key: Key::Char('a'), mods: Mods { logo: true, ..Mods::default() } }).1;
    assert_eq!(selects(&out), [json!({"text": "Hello world\nSecond line"})]);
    let out = d.input(Input::Key { key: Key::Char('a'), mods: Mods { logo: true, ..Mods::default() } }).1;
    assert!(selects(&out).is_empty(), "the same again: not told");

    // A click drops it.
    let out = click(&mut d, (second.x + 2.0, second.y + 2.0));
    assert_eq!(selects(&out), [Value::Null]);
}

/// A page for a newer embedding API than the compositor has is shown as its
/// text, under a note, rather than laid out with what it may rely on missing.
#[test]
fn a_page_for_a_newer_api_is_shown_as_its_text() {
    let mut d = desk();
    let (w, page) = window_of_page(&mut d, "<p>Hello <b>world</b></p>");
    let shown =
        |d: &Desktop| d.scene.html_doc(page).map(|doc| crate::html::plain_text(doc)).unwrap_or_default();
    assert!(!shown(&d).contains(crate::html::AS_TEXT));
    let newer = crate::html::API + 1;
    commit(
        &mut d,
        2,
        w,
        json!([{"op": "set", "id": 3, "props": {"api": newer, "doc": doc("<p>Hello <b>world</b></p>")}}]),
    );
    let text = shown(&d);
    assert!(text.contains(crate::html::AS_TEXT) && text.contains("Hello world"), "{text:?}");
    commit(
        &mut d,
        3,
        w,
        json!([{"op": "set", "id": 3, "props": {"api": crate::html::API, "doc": doc("<p>Hello <b>world</b></p>")}}]),
    );
    assert!(!shown(&d).contains(crate::html::AS_TEXT), "its own version: laid out as made");
}

/// A first-party page's built-in commands open its dialogs and popovers,
/// with nothing sent to the app; Escape closes them, and a press outside a
/// popover hides it (#1043).
#[test]
fn a_help_pages_dialogs_and_popovers_open_and_close_without_the_app() {
    const PAGE: &str = "<style>body { margin: 0 } p { margin: 0; height: 20px }</style>\
        <p><button id=open command=show-modal commandfor=d>Install</button> \
        <button id=more command=toggle-popover commandfor=menu>More</button></p>\
        <dialog id=d><p>Install it?</p><button command=close commandfor=d>Cancel</button></dialog>\
        <div id=menu popover><p>Share</p></div><div style=\"height: 200px\">After</div>";
    let first_party = serde_json::to_value(simplehtml::normalize_first_party(PAGE)).unwrap();
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 300}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": first_party, "firstParty": true}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
        ]),
    );
    d.relayout();
    let page = global(&d, w, 3);
    let top = |d: &mut Desktop| {
        d.relayout();
        d.scene.html_laid(page).unwrap().top_layer.iter().map(|t| t.modal).collect::<Vec<_>>()
    };
    let buttons = |d: &Desktop| {
        let laid = d.scene.html_laid(page).unwrap();
        (0..laid.links.len())
            .filter(|&i| laid.links[i].link == simplehtml::layout::COMMAND)
            .collect::<Vec<_>>()
    };
    assert!(top(&mut d).is_empty());
    let first = buttons(&d);
    assert_eq!(first.len(), 2, "the closed dialog's button isn't there");

    // Install: a modal, the app told nothing; only its own button is left.
    let at = link_point(&mut d, page, first[0]);
    let out = click(&mut d, at);
    assert!(events(&out).is_empty(), "{out:?}");
    assert_eq!(top(&mut d), [true]);
    assert_eq!(buttons(&d).len(), 1, "under a modal, only its Cancel");
    // Escape closes it.
    let out = key(&mut d, Key::Escape);
    assert!(events(&out).is_empty());
    assert!(top(&mut d).is_empty());

    // More: a popover, which a press elsewhere hides.
    let at = link_point(&mut d, page, first[1]);
    click(&mut d, at);
    assert_eq!(top(&mut d), [false]);
    let (r, _) = d.scene.screen_rects()[&page];
    assert!(r.h > 200.0, "{r:?}");
    click(&mut d, (r.x + 4.0, r.y + r.h - 4.0));
    assert!(top(&mut d).is_empty(), "hidden by a press outside it");

    // Setting the doc again starts from the app's tree.
    let at = link_point(&mut d, page, first[0]);
    click(&mut d, at);
    assert_eq!(top(&mut d), [true]);
    let again = serde_json::to_value(simplehtml::normalize_first_party(PAGE)).unwrap();
    commit(&mut d, 9, w, json!([{"op": "set", "id": 3, "props": {"doc": again}}]));
    assert!(top(&mut d).is_empty());
}

/// An app's widgets in a first-party page's host elements: each child
/// naming a host goes in that host's box, the nth child of a name in the
/// nth host of it, and the page doesn't draw those hosts' fallback (#1042).
/// Wikipedia hides its header's search field on a narrow page, by a media
/// query, so it's still one of the page's hosts but has no box. The widget
/// for it filled the whole page, and sat in the middle of it (found on the
/// Pi). (An element hidden whatever the width isn't in the tree at all.)
#[test]
fn a_widget_whose_host_the_page_hides_takes_no_room_and_keeps_its_place_in_the_count() {
    const PAGE: &str = "<style>body { margin: 0 } @media (max-width: 5000px) { .narrow { display: none } } input { width: 150px }</style>\
        <p>Encyclopedia</p>\
        <form class=narrow action=/w><input type=search name=hidden-one></form>\
        <form action=/w><input type=search name=shown-one></form>";
    let web = serde_json::to_value(simplehtml::normalize_web(
        PAGE,
        Some("https://wiki.example/"),
        &simplehtml::Limits::default(),
    ))
    .unwrap();
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 300}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": web, "webPage": true}},
            {"op": "create", "id": 4, "type": "hstack", "props": {"host": "search"}},
            {"op": "create", "id": 5, "type": "text_field", "props": {"placeholder": "Hidden", "w": "100%"}},
            {"op": "create", "id": 6, "type": "hstack", "props": {"host": "search"}},
            {"op": "create", "id": 7, "type": "text_field", "props": {"placeholder": "Shown", "w": "100%"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 4, "index": 0},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "insert", "parent": 3, "child": 6, "index": 1},
            {"op": "insert", "parent": 6, "child": 7, "index": 0},
        ]),
    );
    let page = global(&d, w, 3);
    let laid = d.scene.html_laid(page).unwrap().clone();
    assert_eq!(laid.doc.hosts.len(), 2, "both are the page's hosts");
    assert_eq!(laid.hosts.len(), 1, "one has a box");
    let shown = laid.hosts[0].rect;
    assert_eq!(shown.w, 150.0);
    // The hidden one's widget, and what's in it, take no room.
    for id in [4, 5] {
        let r = d.scene.layout_rect(global(&d, w, id)).unwrap();
        assert_eq!((r.w, r.h), (0.0, 0.0), "node {id}");
    }
    // The second widget is in the second host's box, not the first one to have a box.
    let r = d.scene.layout_rect(global(&d, w, 6)).unwrap();
    assert_eq!((r.x, r.y, r.w, r.h), (shown.x, shown.y, shown.w, shown.h));
    let field = d.scene.layout_rect(global(&d, w, 7)).unwrap();
    assert_eq!(field.w, 150.0);
}

#[test]
fn an_apps_widgets_go_in_its_pages_host_elements() {
    const PAGE: &str = "<style>body { margin: 0 } div { height: 30px; width: 120px }</style>\
        <p>Weather</p><div data-host=install>Get it</div>\
        <div data-host=rating>Stars one</div><div data-host=rating>Stars two</div>";
    let first_party = serde_json::to_value(simplehtml::normalize_first_party(PAGE)).unwrap();
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "scroll", "props": {"h": 300}},
            {"op": "create", "id": 3, "type": "html", "props": {"doc": first_party, "firstParty": true}},
            {"op": "create", "id": 4, "type": "hstack", "props": {"host": "install"}},
            {"op": "create", "id": 5, "type": "button", "props": {"label": "Install"}},
            {"op": "create", "id": 6, "type": "hstack", "props": {"host": "rating"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 4, "index": 0},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "insert", "parent": 3, "child": 6, "index": 1},
            {"op": "listen", "id": 5, "events": ["click"]},
        ]),
    );
    let page = global(&d, w, 3);
    let texts = drawn_texts(&mut d, page);
    assert!(texts.iter().any(|t| t.contains("Weather")), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("Get")), "the install host's fallback isn't drawn: {texts:?}");
    assert!(!texts.iter().any(|t| t.contains("one")), "nor the first rating's: {texts:?}");
    assert!(texts.iter().any(|t| t.contains("two")), "the second rating has no widget: {texts:?}");

    // Each widget fills its host's box.
    let laid = d.scene.html_laid(page).unwrap().clone();
    let boxes: Vec<_> =
        laid.hosts.iter().map(|b| (laid.doc.host(b.node).unwrap().to_owned(), b.rect)).collect();
    assert_eq!(boxes.len(), 3);
    for (id, nth) in [(4, 0), (6, 1)] {
        let r = d.scene.layout_rect(global(&d, w, id)).unwrap();
        let b = boxes[nth].1;
        assert_eq!((r.x, r.y, r.w, r.h), (b.x, b.y, b.w, b.h), "widget {id}");
    }
    assert_eq!(boxes[0].1.h, 30.0);
    assert!(boxes[0].1.y > 10.0, "below the paragraph: {boxes:?}");
    assert_eq!(boxes[2].1.y - boxes[1].1.y, 30.0, "{boxes:?}");
    // On screen, where the page has the box.
    let rects = d.scene.screen_rects();
    let (on_page, _) = rects[&page];
    for (id, nth) in [(4, 0), (6, 1)] {
        let (r, _) = rects[&global(&d, w, id)];
        let b = boxes[nth].1;
        let off = (r.x - on_page.x - b.x).abs() + (r.y - on_page.y - b.y).abs();
        assert!(off < 0.01, "widget {id} at {r:?}, the page at {on_page:?}, its box {b:?}");
    }
    // The button in it is what a click finds.
    let install = global(&d, w, 5);
    let at = center(&mut d, install);
    let out = click(&mut d, at);
    assert_eq!(events(&out), vec![(5, "click".into(), Value::Null)]);

    // Taking the widget away draws the fallback again.
    commit(&mut d, 9, w, json!([{"op": "remove", "parent": 3, "child": 4}]));
    let texts = drawn_texts(&mut d, page);
    assert!(texts.iter().any(|t| t.contains("Get")), "{texts:?}");
}

#[test]
fn a_pages_copy_carries_its_styles_as_clean_html() {
    let mut d = desk();
    let page = page_of(
        &mut d,
        "<h2>News</h2><p>One <b>bold</b>, <i>slanted</i> and <code>x &lt; y</code> word<br>and a \
         <a href=\"https://example.com/?a=1&amp;b=2\">link</a></p><ul><li>First</li><li>Second</li></ul>\
         <p onclick=\"evil()\" style=\"color:red\">Plain <a href=\"javascript:evil()\">trick</a></p>",
    );
    let title = run_rect(&mut d, page, "News");
    click(&mut d, (title.x + 2.0, title.y + 2.0));
    command(&mut d, 'a');
    command(&mut d, 'c');
    assert_eq!(
        d.clipboard.text,
        "News\nOne bold, slanted and x < y word\nand a link\nFirst\nSecond\nPlain trick"
    );
    assert_eq!(
        d.clipboard.html.as_deref(),
        Some(
            "<h2>News</h2><p>One <b>bold</b>, <i>slanted</i> and <code>x &lt; y</code> word<br>and a \
             <a href=\"https://example.com/?a=1&amp;b=2\">link</a></p><ul><li>First</li><li>Second</li></ul>\
             <p>Plain trick</p>"
        ),
        "only what a target shows; a script link is plain text"
    );
}

#[test]
fn part_of_a_paragraph_copies_as_html_of_just_that_part() {
    let mut d = desk();
    let page = page_of(&mut d, "<p>Hello <b>big</b> world</p>");
    let hello = run_rect(&mut d, page, "Hello");
    let world = run_rect(&mut d, page, "world");
    let out = drag(
        &mut d,
        (hello.x + 1.0, hello.y + hello.h / 2.0),
        (world.x + world.w * 0.4, world.y + world.h / 2.0),
    );
    assert!(events(&out).is_empty());
    command(&mut d, 'c');
    let text = d.clipboard.text.clone();
    assert!(text.starts_with("Hello big w") && !text.ends_with("world"), "{text:?}");
    let html = d.clipboard.html.clone().unwrap();
    assert!(html.starts_with("<p>Hello <b>big</b> w") && !html.contains("world"), "{html}");
}

#[test]
fn a_scroll_views_scrollbar_is_drawn_over_the_page_in_it() {
    let mut d = desk();
    let (_, view, _) = page(&mut d);
    let bar = crate::draw::scroll_thumb(
        d.scene.screen_rects()[&view].0,
        &d.scene.node(view).unwrap().props,
        d.scene.table_metrics(view),
    )
    .expect("the page is taller than the view");
    let list = d.draw_list();
    let (at, layer) = list
        .layers
        .iter()
        .enumerate()
        .find(|(_, l)| l.quads.iter().any(|q| q.rect == bar))
        .expect("the bar is drawn");
    // It starts a part of the layer, so nothing the page draws (a
    // background, a picture, its text) is over it.
    assert_eq!(layer.quads[0].rect, bar);
    let text_after = list.layers[at..].iter().any(|l| l.texts.iter().any(|t| t.text.contains("Read")));
    assert!(!text_after, "the page's text is under it");
}

#[test]
fn a_page_comes_from_the_tree_a_service_holds() {
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 3, "type": "scroll", "props": {"h": 200}},
            {"op": "create", "id": 2, "type": "html", "props": {"doc": null, "webPage": true, "onError": true}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]),
    );
    let node = global(&d, w, 2);
    let me = Some("org.example.test".to_owned());
    let mut n = 10;
    let mut set = |d: &mut Desktop, from: Value| {
        n += 1;
        let ops = json!([{"op": "set", "id": 2, "props": {"docFrom": from}}]);
        d.call(request(n, "commit", json!({"window": w, "ops": ops}), false))
    };
    let asked = |out: &[Out]| -> Vec<(String, String, Option<String>)> {
        out.iter()
            .filter_map(|o| match o {
                Out::FetchTree { service, id, app } => Some((service.clone(), id.clone(), app.clone())),
                _ => None,
            })
            .collect()
    };
    let tree = |html: &str| Box::new(simplehtml::normalize(html));
    let arrive = |d: &mut Desktop, id: &str, result: Result<Box<simplehtml::Doc>, String>| {
        let out = d.call(Call::Tree { service: "weblite".into(), id: id.into(), app: me.clone(), result });
        d.relayout();
        out
    };
    let text = |d: &Desktop| -> String {
        let Some(laid) = d.scene.html_laid(node) else { return String::new() };
        laid.items
            .iter()
            .filter_map(|i| match i {
                crate::html::Item::Text { text, .. } => Some(text.to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    };

    // Named: asked for as the app, once, and nothing's shown until it comes.
    let out = set(&mut d, json!({"service": "weblite", "id": "one"}));
    assert_eq!(asked(&out), [("weblite".to_owned(), "one".to_owned(), me.clone())]);
    assert!(asked(&set(&mut d, json!({"service": "weblite", "id": "one"}))).is_empty(), "already asked for");
    d.relayout();
    assert_eq!(text(&d), "");
    arrive(&mut d, "one", Ok(tree("<p>Tide times</p>")));
    assert!(text(&d).contains("Tide times"), "{:?}", text(&d));
    assert!(
        asked(&set(&mut d, json!({"service": "weblite", "id": "one"}))).is_empty(),
        "it's the page shown"
    );

    // The next page: the one shown stays until it comes.
    let out = set(&mut d, json!({"service": "weblite", "id": "two"}));
    assert_eq!(asked(&out).len(), 1);
    d.relayout();
    assert!(text(&d).contains("Tide times"));
    arrive(&mut d, "two", Ok(tree("<p>Ferry times</p>")));
    assert!(text(&d).contains("Ferry times") && !text(&d).contains("Tide"));

    // One the service doesn't hold any more: the app hears, to ask again.
    set(&mut d, json!({"service": "weblite", "id": "gone"}));
    let out = arrive(&mut d, "gone", Err("gone: that page's tree isn't held any more".into()));
    assert!(events(&out).iter().any(|(n, e, _)| (*n, e.as_str()) == (2, "error")), "{out:?}");
    assert!(text(&d).contains("Ferry times"));

    // Only services that hold pages are asked.
    let out = set(&mut d, json!({"service": "db", "id": "one"}));
    assert!(asked(&out).is_empty());
    assert!(events(&out).iter().any(|(n, e, _)| (*n, e.as_str()) == (2, "error")), "{out:?}");

    // No tree named any more: no page.
    set(&mut d, Value::Null);
    d.relayout();
    assert_eq!(text(&d), "");
}

/// Decoded pictures are kept while a node shows them, however long, and for a
/// minute after none does: then their pixels are dropped.
#[test]
fn pictures_no_node_shows_are_dropped_after_a_minute() {
    use std::time::{Duration, Instant};
    let mut d = desk();
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 30, 20);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[200u8; 30 * 20 * 3]).unwrap();
    }
    let hash = "ef".repeat(32);
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 3, "type": "scroll", "props": {"h": 200}},
            {"op": "create", "id": 2, "type": "html", "props": {"doc": doc(r#"<img src="cid:a">"#), "images": {"a": hash}}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]),
    );
    d.call(Call::Blob { hash: hash.clone(), app: Some("org.example.test".to_owned()), result: Ok(png) });
    assert!(d.finish_decoding(DECODE_WAIT));
    let held = d.decoded_image_bytes();
    assert!(held >= 30 * 20 * 3, "{held}");
    // Shown: kept, an hour on.
    let start = Instant::now();
    d.tick(start);
    d.tick(start + Duration::from_secs(3600));
    assert_eq!(d.decoded_image_bytes(), held);
    // The page lets go of it: kept for a minute from when that's first seen...
    commit(&mut d, 2, w, json!([{"op": "set", "id": 2, "props": {"images": {}}}]));
    let t = start + Duration::from_secs(3700);
    d.tick(t);
    assert_eq!(d.decoded_image_bytes(), held);
    // ... and looked at again by then, with nothing else to wake for.
    assert!(d.next_wake(t) <= t + Duration::from_secs(15));
    d.tick(t + Duration::from_secs(45));
    assert_eq!(d.decoded_image_bytes(), held, "not a minute yet");
    // Shown again in that minute, it starts over.
    commit(&mut d, 3, w, json!([{"op": "set", "id": 2, "props": {"images": {"a": hash}}}]));
    d.tick(t + Duration::from_secs(70));
    commit(&mut d, 4, w, json!([{"op": "set", "id": 2, "props": {"images": {}}}]));
    d.tick(t + Duration::from_secs(90));
    d.tick(t + Duration::from_secs(140));
    assert_eq!(d.decoded_image_bytes(), held, "50 s after it was let go again");
    // Then dropped, and nothing more to wake for.
    d.tick(t + Duration::from_secs(155));
    assert_eq!(d.decoded_image_bytes(), 0);
    // Wanted again, it's fetched and decoded again.
    let ops = json!([{"op": "set", "id": 2, "props": {"images": {"a": hash}}}]);
    let out = d.call(request(5, "commit", json!({"window": w, "ops": ops}), false));
    assert!(out.iter().any(|o| matches!(o, Out::FetchBlob { hash: h, .. } if *h == hash)), "{out:?}");
}
