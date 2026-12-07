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
