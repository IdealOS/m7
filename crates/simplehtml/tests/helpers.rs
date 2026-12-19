//! What an embedder needs beside layout: links, anchors, text scale, a
//! page's text, and a light page turned dark.

use simplehtml::layout::{FixedMeasure, LinkArea, Paint, Rect, anchor_in, layout, link_index_at};

#[test]
fn the_innermost_link_under_a_point_is_the_one_found() {
    let r = |x, y, w, h| Rect { x, y, w, h };
    // A summary's row, and a link inside it that comes later.
    let links = vec![
        LinkArea { node: 1, link: simplehtml::layout::TOGGLE, rects: vec![r(0.0, 0.0, 300.0, 20.0)] },
        LinkArea { node: 2, link: 0, rects: vec![r(10.0, 2.0, 40.0, 16.0), r(0.0, 22.0, 30.0, 16.0)] },
    ];
    assert_eq!(link_index_at(&links, 20.0, 10.0), Some(1), "the link, not the row");
    assert_eq!(link_index_at(&links, 200.0, 10.0), Some(0), "the row elsewhere");
    assert_eq!(link_index_at(&links, 200.0, 30.0), None);
    assert_eq!(links[1].bounds(), Some(r(0.0, 2.0, 50.0, 36.0)), "round both of its lines");
    assert_eq!(LinkArea { node: 3, link: 1, rects: vec![] }.bounds(), None);
}

#[test]
fn a_links_address_and_an_anchor_are_found_by_name() {
    let doc = simplehtml::normalize(
        "<p><a href='https://example.com/'>one</a></p><div style='height:500px'></div><h2 id=end>End</h2>",
    );
    let laid = layout(&doc, 600.0, &mut FixedMeasure, &|_| None);
    let r = laid.links[0].rects[0];
    let i = laid.link_at(r.x + 1.0, r.y + 1.0).unwrap();
    assert_eq!(doc.href(i.link), Some("https://example.com/"));
    assert_eq!(doc.href(simplehtml::layout::TOGGLE), None);
    let end = anchor_in(&laid.anchors, "end").unwrap();
    assert!(end > 500.0 && laid.anchor("end") == Some(end));
    assert_eq!(anchor_in(&laid.anchors, "nowhere"), None);
}

#[test]
fn text_scale_grows_text_and_leaves_boxes() {
    let doc = simplehtml::normalize(
        "<p style='font-size:10px;line-height:20px'>words</p><div style='width:100px;height:40px'></div>",
    );
    let big = doc.with_text_scale(2.0);
    let sizes = |d: &simplehtml::Doc| d.styles.iter().map(|s| s.font_size).fold(0.0, f32::max);
    assert_eq!(sizes(&big), 2.0 * sizes(&doc));
    let line = |d: &simplehtml::Doc| {
        d.styles.iter().find_map(|s| match s.line_height {
            simplehtml::style::LineHeight::Px(h) => Some(h),
            _ => None,
        })
    };
    assert_eq!(line(&big), Some(40.0));
    assert_eq!(big.nodes, doc.nodes, "the same tree");
}

#[test]
fn a_dark_paint_keeps_pictures_and_turns_fills_and_text() {
    use simplehtml::Rgba;
    use simplehtml::theme::{dark_fill, dark_paint, dark_text};
    let white = Rgba([255, 255, 255, 255]);
    let ink = Rgba([34, 34, 34, 255]);
    let doc =
        simplehtml::normalize("<body style='background:#fff;color:#222'><p style='background:#fff'>hi</p>");
    let laid = layout(&doc, 300.0, &mut FixedMeasure, &|_| None);
    for p in &laid.paints {
        match (p, dark_paint(p)) {
            (Paint::Fill { color, .. }, Paint::Fill { color: dark, .. }) => {
                assert_eq!(dark, dark_fill(*color))
            }
            (Paint::Text { color, .. }, Paint::Text { color: dark, .. }) => {
                assert_eq!(dark, dark_text(*color))
            }
            (p, dark) => assert_eq!(*p, dark),
        }
    }
    assert!(laid.paints.iter().any(|p| matches!(p, Paint::Text { color, .. } if *color == ink)));
    assert_eq!(dark_fill(white), Rgba([26, 26, 26, 255]));
}

/// Help pages (#741): written for a light theme, turned dark in a dark one.
#[test]
fn dark_colours_for_a_dark_theme_keep_their_hue() {
    use simplehtml::Rgba;
    use simplehtml::theme::{dark_fill, dark_text, is_light};
    let white = Rgba([255, 255, 255, 255]);
    assert_eq!(dark_fill(white), Rgba([26, 26, 26, 255]), "a white background is near black");
    assert_eq!(dark_text(Rgba([34, 34, 34, 128])), Rgba([202, 202, 202, 128]), "dark text is light");
    // A link stays blue, and light enough to read.
    let link = dark_text(Rgba([0, 0, 238, 255]));
    assert!(link.0[2] > link.0[0] && is_light(link), "{link:?}");
    // A button's: its blue and its white text stay as they are.
    let button = Rgba([59, 111, 216, 255]);
    assert_eq!((dark_fill(button), dark_text(white)), (button, white));
    // A light callout turns dark, still blue.
    let callout = dark_fill(Rgba([238, 244, 255, 255]));
    assert!(!is_light(callout) && callout.0[2] > callout.0[0], "{callout:?}");
    assert!(is_light(white) && !is_light(Rgba([34, 34, 34, 255])));
}

#[test]
fn a_pages_text_has_its_blocks_on_lines_of_their_own() {
    let doc = simplehtml::normalize(
        "<h1>Sale</h1><p>Everything <b>must</b> go.<br>Today only.</p>\
         <table><tr><td>Shoes</td><td>$5</td></tr></table><p style='display: none'>hidden</p>",
    );
    assert_eq!(simplehtml::text::plain_text(&doc), "Sale\n\nEverything must go.\nToday only.\n\nShoes $5");
    // A tree that isn't sound gives what it can, without panicking.
    let mut bad = doc.clone();
    bad.nodes[0].children.extend([0, 9999]);
    assert!(simplehtml::text::plain_text(&bad).starts_with("Sale"));
}
