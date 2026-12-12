//! Layout with a fixed-width stand-in for fonts: every character is half the
//! font size wide, the ascent is 0.8 of it and the descent 0.2.

use simplehtml::layout::{FixedMeasure as Fixed, Layout, Paint, Rect, layout};
use simplehtml::{Doc, NodeId, normalize};

fn lay(html: &str, width: f32) -> (Doc, Layout) {
    let doc = normalize(html);
    let l = layout(&doc, width, &mut Fixed, &|_| None);
    (doc, l)
}

fn texts(l: &Layout) -> Vec<(f32, f32, String)> {
    l.paints
        .iter()
        .filter_map(|p| match p {
            Paint::Text { x, y, text, .. } => Some((*x, *y, text.clone())),
            _ => None,
        })
        .collect()
}

fn text_at(l: &Layout, word: &str) -> (f32, f32) {
    texts(l)
        .into_iter()
        .find(|t| t.2 == word)
        .map(|t| (t.0, t.1))
        .unwrap_or_else(|| panic!("{word} in {:?}", texts(l)))
}

fn node_with_text(doc: &Doc, text: &str) -> NodeId {
    let t = doc
        .nodes
        .iter()
        .position(|n| matches!(&n.kind, simplehtml::Kind::Text(s) if s.trim() == text))
        .unwrap();
    doc.nodes.iter().position(|n| n.children.contains(&(t as NodeId))).unwrap() as NodeId
}

#[test]
fn text_wraps_at_spaces_within_the_width() {
    // 16px text: 8px a character. 100px holds 12 characters.
    let (_, l) = lay("<body style='margin:0'><p style='margin:0'>aaaa bbbb cccc dddd</p></body>", 100.0);
    let t = texts(&l);
    // Two words a line, each line one run of text; lines 19.2px apart
    // (normal line height 1.2).
    assert_eq!(t.iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["aaaa bbbb", "cccc dddd"]);
    assert!((text_at(&l, "cccc dddd").1 - text_at(&l, "aaaa bbbb").1 - 19.2).abs() < 0.01);
    assert!((l.height - 38.4).abs() < 0.01);
}

#[test]
fn a_change_of_style_starts_a_new_run() {
    let (_, l) = lay("<body style='margin:0'>aaaa <b>bbbb</b> cccc <span>dddd</span></body>", 400.0);
    let t = texts(&l);
    assert_eq!(t.iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["aaaa", "bbbb", "cccc dddd"]);
    assert_eq!(text_at(&l, "bbbb").0, 40.0, "after 'aaaa' and a space");
    // Justified lines keep their words apart, as their spaces stretch.
    let (_, l) = lay(
        "<body style='margin:0'><p style='text-align:justify;margin:0'>aa bb cc dd ee ff gg hh</p></body>",
        100.0,
    );
    assert!(texts(&l).iter().any(|t| t.2 == "aa"), "{:?}", texts(&l));
}

#[test]
fn a_word_longer_than_the_line_breaks_between_letters() {
    let (_, l) = lay("<body style='margin:0'>https://example.com/a/very/long/path</body>", 80.0);
    let t = texts(&l);
    assert!(t.len() > 1);
    assert!(t.iter().all(|t| t.2.chars().count() <= 10), "{t:?}");
}

/// UAX 14 (#803): a line breaks inside a word where a browser would, as much
/// of the word as fits ending the line.
#[test]
fn lines_break_inside_words_where_unicode_allows() {
    let lines = |html: &str, width: f32| {
        let (_, l) = lay(&format!("<body style='margin:0'><p style='margin:0'>{html}</p></body>"), width);
        texts(&l).into_iter().map(|t| t.2).collect::<Vec<_>>()
    };
    // 8 px a character. After a hyphen: "aa self-" fits 80 px.
    assert_eq!(lines("aa self-contained bb", 80.0), ["aa self-", "contained", "bb"]);
    // Only where it fits: "aaaa self-" doesn't fit 72 px, so the line ends
    // before the word, and the word breaks on the next.
    assert_eq!(lines("aaaa self-contained", 72.0), ["aaaa", "self-", "contained"]);
    // A soft hyphen shows only where the line breaks at it, as a hyphen.
    assert_eq!(lines("aa hy&shy;phen&shy;ation", 64.0), ["aa hy-", "phen-", "ation"]);
    assert_eq!(lines("aa hy&shy;phen&shy;ation", 400.0), ["aa hy\u{ad}phen\u{ad}ation"]);
    // CJK breaks between characters.
    assert_eq!(lines("日本語のテキストです", 40.0), ["日本語のテ", "キストです"]);
    // But never before closing punctuation (UAX 14's CL): す stays with 。.
    assert_eq!(lines("日本語です。", 40.0), ["日本語で", "す。"]);
    // A word with no place to break still breaks between letters, longer
    // than the line (overflow-wrap is break-word by default).
    assert_eq!(lines("aaaaaaaaaaaa", 64.0), ["aaaaaaaa", "aaaa"]);
    // nowrap keeps it all on one line.
    let (_, l) = lay(
        "<body style='margin:0'><p style='white-space:nowrap;margin:0'>aa self-contained</p></body>",
        64.0,
    );
    assert_eq!(texts(&l).into_iter().map(|t| t.2).collect::<Vec<_>>(), ["aa self-contained"]);
}

#[test]
fn nowrap_and_pre_keep_their_lines() {
    let (_, l) = lay(
        "<body style='margin:0'><p style='white-space:nowrap;margin:0'>aaaa bbbb cccc</p><pre style='margin:0'>x  y\nz</pre></body>",
        50.0,
    );
    text_at(&l, "aaaa bbbb cccc");
    // Each of pre's spaces is kept, moving the pen.
    assert_eq!(text_at(&l, "y").0 - text_at(&l, "x").0, 24.0);
    assert!(text_at(&l, "z").1 > text_at(&l, "x").1);
}

#[test]
fn vertical_margins_collapse_between_siblings_and_through_parents() {
    let (doc, l) = lay(
        "<body style='margin:0'><div><p style='margin:20px 0'>a</p></div><p style='margin:30px 0'>b</p></body>",
        200.0,
    );
    let a = l.boxes[&node_with_text(&doc, "a")];
    let b = l.boxes[&node_with_text(&doc, "b")];
    assert_eq!(a.y, 20.0, "the div's child's margin shows outside the div");
    assert!((b.y - (a.y + a.h) - 30.0).abs() < 0.01, "20 and 30 collapse to 30");
}

#[test]
fn the_bodys_margin_collapses_with_its_first_and_last_childs() {
    // #534: the body's 8px margin and a first child's 20px collapse to 20px,
    // as in a browser, instead of adding up to 28px.
    let (doc, l) = lay("<body><p style='margin:20px 0'>a</p><p style='margin:30px 0'>b</p></body>", 200.0);
    let a = l.boxes[&node_with_text(&doc, "a")];
    let b = l.boxes[&node_with_text(&doc, "b")];
    assert_eq!(a.y, 20.0);
    assert!((l.height - (b.y + b.h) - 30.0).abs() < 0.01, "30 and the body's 8 collapse to 30");
    // A border on the body keeps them apart.
    let (doc, l) = lay("<body style='border-top:1px solid'><p style='margin:20px 0'>a</p></body>", 200.0);
    assert_eq!(l.boxes[&node_with_text(&doc, "a")].y, 29.0);
}

#[test]
fn tables_share_width_by_content_and_fixed_widths() {
    let (doc, l) = lay(
        "<body style='margin:0'><table cellspacing='0' cellpadding='0' width='400'><tr>\
         <td width='100'>a</td><td>bbbbbbbbbb</td><td>c</td></tr></table></body>",
        800.0,
    );
    let a = l.boxes[&node_with_text(&doc, "a")];
    let b = l.boxes[&node_with_text(&doc, "bbbbbbbbbb")];
    let c = l.boxes[&node_with_text(&doc, "c")];
    assert_eq!(a.w, 100.0);
    assert!((a.w + b.w + c.w - 400.0).abs() < 0.01);
    assert!(b.w > c.w * 5.0, "the wider content gets more: {b:?} {c:?}");
}

#[test]
fn colspan_and_rowspan_cover_their_cells() {
    let (doc, l) = lay(
        "<body style='margin:0'><table cellspacing='0' cellpadding='0' width='300'>\
         <tr><td colspan='2'>top</td><td rowspan='2'>side</td></tr>\
         <tr><td>l</td><td>r</td></tr></table></body>",
        800.0,
    );
    let top = l.boxes[&node_with_text(&doc, "top")];
    let side = l.boxes[&node_with_text(&doc, "side")];
    let lft = l.boxes[&node_with_text(&doc, "l")];
    let r = l.boxes[&node_with_text(&doc, "r")];
    assert!((top.w - (lft.w + r.w)).abs() < 0.01);
    assert!((side.h - (top.h + lft.h)).abs() < 0.01);
    assert_eq!(side.x, r.x + r.w);
}

#[test]
fn align_center_centres_a_table_but_not_the_text_in_it() {
    // #534: `align="center"` (Blink's `-webkit-center`) centres the table in
    // the cell, but a table resets it, so the text in its cells starts at
    // the left, as in Chrome. `<center>` is the same.
    for outer in ["<td align='center'>", "<td><center>"] {
        let html = format!(
            "<body style='margin:0'><table width='400' cellspacing='0' cellpadding='0'><tr>{outer}\
             <table width='200' cellspacing='0' cellpadding='0'><tr><td>word</td></tr></table>\
             </td></tr></table></body>"
        );
        let (_, l) = lay(&html, 400.0);
        assert_eq!(text_at(&l, "word").0, 100.0, "{outer}");
    }
    // CSS's own `text-align: center` is inherited into the table.
    let (_, l) = lay(
        "<body style='margin:0'><div style='text-align:center'>\
         <table width='200' style='margin:0 auto' cellspacing='0' cellpadding='0'><tr><td>word</td></tr></table>\
         </div></body>",
        400.0,
    );
    assert_eq!(text_at(&l, "word").0, 100.0 + (200.0 - 32.0) / 2.0);
}

#[test]
fn a_cells_height_is_its_border_box_and_never_less_than_its_content() {
    // CSS 2.1 17.5.3: a cell's height is a minimum for the row, with its padding
    // and borders on top, and its content is centred in the row by valign.
    let (doc, l) = lay(
        "<body style='margin:0'><table cellspacing='0' cellpadding='0'><tr>\
         <td style='height:40px;padding:10px;border:2px solid' valign='middle'>a</td>\
         <td>b</td></tr></table></body>",
        800.0,
    );
    let a = l.boxes[&node_with_text(&doc, "a")];
    let b = l.boxes[&node_with_text(&doc, "b")];
    assert_eq!(a.h, 64.0, "40 high, 10 padding and 2 border on each side: {a:?}");
    assert_eq!(b.h, a.h, "cells in a row share its height");
    let (_, y) = text_at(&l, "a");
    // The 19.2 line is centred in the 40 of content; its baseline is 1.6 + 12.8 down it.
    let baseline = a.y + 12.0 + (40.0 - 19.2) / 2.0 + 1.6 + 12.8;
    assert!((y - baseline).abs() < 0.5, "a is centred: {y} in {a:?}");

    let (doc, l) = lay(
        "<body style='margin:0'><table cellspacing='0' cellpadding='0'><tr>\
         <td style='height:10px'>b<br>c<br>d<br>e<br>f<br>g</td></tr></table></body>",
        800.0,
    );
    let b = l.boxes[&node_with_text(&doc, "b")];
    assert!(b.h > 100.0, "six lines don't fit 10px, so the cell grows: {b:?}");
}

#[test]
fn centred_tables_and_auto_margins() {
    let (doc, l) = lay(
        "<body style='margin:0'><table width='100%'><tr><td align='center'>\
         <table width='200' id='inner'><tr><td>x</td></tr></table></td></tr></table>\
         <div style='width:100px;margin:0 auto'>y</div></body>",
        600.0,
    );
    let inner = doc.nodes.iter().position(|n| n.anchor.as_deref() == Some("inner")).unwrap() as NodeId;
    let r = l.boxes[&inner];
    assert!((r.x + r.w / 2.0 - 300.0).abs() < 3.0, "{r:?}");
    let y = l.boxes[&node_with_text(&doc, "y")];
    assert_eq!(y.x, 250.0);
}

#[test]
fn responsive_cells_stack_in_the_narrow_band() {
    let html = "<style>@media (max-width: 480px) { .col { display: block !important; width: 100% !important } }</style>\
                <body style='margin:0'><table width='100%' cellspacing='0' cellpadding='0'><tr>\
                <td class='col' width='50%'>left</td><td class='col' width='50%'>right</td></tr></table></body>";
    let (doc, wide) = lay(html, 600.0);
    let (_, narrow) = lay(html, 320.0);
    let (l, r) = (node_with_text(&doc, "left"), node_with_text(&doc, "right"));
    assert_eq!(wide.boxes[&l].y, wide.boxes[&r].y, "side by side");
    assert!(narrow.boxes[&r].y > narrow.boxes[&l].y, "stacked");
    assert_eq!(narrow.boxes[&l].w, 320.0);
}

#[test]
fn links_have_boxes_in_document_order() {
    let (doc, l) = lay(
        "<body style='margin:0'><p>See <a href='https://a.example'>the first link</a> and \
         <a href='#end'>another</a>.</p><a href='https://b.example'><div style='height:50px'>block link</div></a>\
         <h2 id='end'>End</h2></body>",
        800.0,
    );
    assert_eq!(l.links.len(), 3);
    assert_eq!(doc.links[l.links[0].link as usize], "https://a.example");
    let (x, y) = text_at(&l, "the first link");
    assert_eq!(l.link_at(x + 1.0, y - 5.0).map(|a| a.link), Some(l.links[0].link));
    assert_eq!(l.link_at(1.0, 1.0), None);
    assert!(l.links[2].rects[0].h >= 50.0, "a block in a link is all link");
    assert!(l.anchor("end").unwrap() > 50.0);
}

#[test]
fn list_items_get_markers() {
    let (_, l) = lay("<ol><li>one</li><li>two</li></ol><ul><li>dot</li></ul>", 400.0);
    let t: Vec<String> = texts(&l).into_iter().map(|t| t.2).collect();
    assert!(
        t.contains(&"1.".to_string()) && t.contains(&"2.".to_string()) && t.contains(&"•".to_string()),
        "{t:?}"
    );
    assert!(text_at(&l, "1.").0 < text_at(&l, "one").0);
    assert_eq!(text_at(&l, "1.").1, text_at(&l, "one").1, "on the first line's baseline");
}

#[test]
fn right_to_left_lists_indent_and_mark_on_the_right() {
    // #526: a list's indent is at its start, the right in right-to-left
    // text, and the markers go there too.
    for html in [
        "<body dir='rtl' style='margin:0'><ul><li>dot</li></ul></body>",
        "<body style='margin:0'><ul dir='rtl'><li>dot</li></ul></body>",
    ] {
        let (doc, l) = lay(html, 400.0);
        let li = l.boxes[&node_with_text(&doc, "dot")];
        assert_eq!((li.x, li.w), (0.0, 360.0), "{html}");
        assert!(text_at(&l, "•").0 > li.x + li.w, "{html}");
    }
    let (doc, l) = lay("<body style='margin:0'><ul><li>dot</li></ul></body>", 400.0);
    let li = l.boxes[&node_with_text(&doc, "dot")];
    assert_eq!((li.x, li.w), (40.0, 360.0));
    assert!(text_at(&l, "•").0 < li.x);
}

#[test]
fn inline_blocks_keep_to_their_max_and_min_widths() {
    // #527: the fluid-hybrid email's columns, `width:100%; max-width:...`,
    // sit side by side where there's room, instead of each taking the line.
    let (doc, l) = lay(
        "<body style='margin:0'><div style='font-size:0'>\
         <div style='display:inline-block;width:100%;max-width:150px;font-size:16px'>left</div>\
         <div style='display:inline-block;width:100%;max-width:150px;font-size:16px'>right</div></div>\
         <div style='display:inline-block;width:10px;min-width:50px'>min</div></body>",
        400.0,
    );
    let (left, right) = (l.boxes[&node_with_text(&doc, "left")], l.boxes[&node_with_text(&doc, "right")]);
    assert_eq!((left.x, left.w, right.x, right.w), (0.0, 150.0, 150.0, 150.0));
    assert_eq!(left.y, right.y, "on one line");
    assert_eq!(l.boxes[&node_with_text(&doc, "min")].w, 50.0);
}

#[test]
fn inline_blocks_and_images_sit_on_the_line() {
    let (doc, l) = lay(
        "<body style='margin:0'><a href='https://x' style='display:inline-block;padding:10px 20px;background:#e63946'>Go</a>\
         <img src='cid:a' width='100' height='50' alt='pic'></body>",
        800.0,
    );
    let button = l.boxes[&node_with_text(&doc, "Go")];
    assert_eq!(button.w, 56.0, "16px of text and 40px of padding");
    assert!(l.paints.iter().any(|p| matches!(p, Paint::Fill { rect, .. } if *rect == button)));
    let img = l
        .paints
        .iter()
        .find_map(|p| if let Paint::Image { rect, .. } = p { Some(*rect) } else { None })
        .unwrap();
    assert_eq!((img.w, img.h), (100.0, 50.0));
    assert!(img.x >= button.x + button.w);
}

#[test]
fn boxes_aligned_to_the_top_or_bottom_fit_the_line_not_its_baseline() {
    // #534: `vertical-align: top` and `bottom` were laid out as `baseline`,
    // which made the line deeper than a browser's.
    let line = |align: &str| {
        let (doc, l) = lay(
            &format!(
                "<body style='margin:0'><div style='line-height:20px'>x <span style='display:inline-block;\
                 width:10px;height:60px;vertical-align:{align}'>b</span></div></body>"
            ),
            400.0,
        );
        (l.height, l.boxes[&node_with_text(&doc, "b")].y, text_at(&l, "x").1)
    };
    let (_, plain) = lay("<body style='margin:0'><div style='line-height:20px'>x</div></body>", 400.0);
    let x_alone = text_at(&plain, "x").1;
    // At the top: the line is the box's height, and the text stays where it
    // would be on its own.
    assert_eq!(line("top"), (60.0, 0.0, x_alone));
    // At the bottom: the text moves down to the line's bottom.
    assert_eq!(line("bottom"), (60.0, 0.0, x_alone + 40.0));
}

#[test]
fn images_keep_their_shape_and_fit_max_width() {
    let doc = normalize(
        "<body style='margin:0'><img src='https://x/a.png' style='width:100%;max-width:300px'></body>",
    );
    let l = layout(&doc, 600.0, &mut Fixed, &|_| Some((600.0, 200.0)));
    let img = l
        .paints
        .iter()
        .find_map(|p| if let Paint::Image { rect, .. } = p { Some(*rect) } else { None })
        .unwrap();
    assert_eq!((img.w, img.h), (300.0, 100.0));
}

#[test]
fn closed_details_show_only_their_summary() {
    let (_, l) = lay(
        "<details><summary>More</summary><p>hidden</p></details><details open><summary>Open</summary><p>shown</p></details>",
        400.0,
    );
    let t: Vec<String> = texts(&l).into_iter().map(|t| t.2).collect();
    assert!(t.contains(&"▸ More".to_string()), "{t:?}");
    assert!(!t.contains(&"hidden".to_string()));
    assert!(t.contains(&"shown".to_string()) && t.contains(&"▾ Open".to_string()));
}

#[test]
fn backgrounds_and_borders_are_painted_under_content() {
    let (_, l) = lay(
        "<body style='margin:0'><div style='background:#eee;border:2px solid red;padding:5px'>x</div></body>",
        100.0,
    );
    let fill = l.paints.iter().position(|p| matches!(p, Paint::Fill { .. })).unwrap();
    let border = l.paints.iter().position(|p| matches!(p, Paint::Border { .. })).unwrap();
    let text = l.paints.iter().position(|p| matches!(p, Paint::Text { .. })).unwrap();
    assert!(fill < border && border < text);
    assert_eq!(text_at(&l, "x").0, 7.0);
    if let Paint::Fill { rect, .. } = &l.paints[fill] {
        assert_eq!(*rect, Rect { x: 0.0, y: 0.0, w: 100.0, h: 19.2 + 14.0 });
    }
}

#[test]
fn hostile_layouts_finish_and_stay_finite() {
    let cells = format!(
        "<table>{}</table>",
        "<tr><td colspan='100'>x</td><td rowspan='100'>y</td></tr>".repeat(2000)
    );
    let nested = format!("{}x{}", "<table><tr><td>".repeat(30), "</td></tr></table>".repeat(30));
    let blocks =
        format!("{}x{}", "<span style='display:inline-block;padding:1px'>".repeat(60), "</span>".repeat(60));
    for html in [cells, nested, blocks, "<p style='width:99999px;margin-left:-99999px'>w</p>".into()] {
        let start = std::time::Instant::now();
        let (_, l) = lay(&html, 600.0);
        assert!(start.elapsed().as_secs() < 5);
        assert!(l.height.is_finite() && l.width.is_finite());
        for p in &l.paints {
            if let Paint::Text { x, y, .. } = p {
                assert!(x.is_finite() && y.is_finite());
            }
        }
    }
}

#[test]
fn a_centred_table_wider_than_the_page_starts_at_its_left_edge() {
    for html in [
        "<body style='margin:0'><table width='560' align='center'><tr><td>a</td></tr></table></body>",
        "<body style='margin:0'><table width='560' style='margin:0 auto'><tr><td>a</td></tr></table></body>",
        "<body style='margin:0'><center><table width='560'><tr><td>a</td></tr></table></center></body>",
    ] {
        let (_, l) = lay(html, 500.0);
        assert!(text_at(&l, "a").0 >= 0.0, "{html}: {:?}", texts(&l));
        let (_, l) = lay(html, 800.0);
        assert!(text_at(&l, "a").0 >= 120.0, "{html} still centres where it fits: {:?}", texts(&l));
    }
}

/// GitHub's Actions notifications put each job's annotation count in a
/// `<span style="display: table-cell">` inside a link: a cell that isn't a
/// `<td>`. It used to wrap itself in an anonymous cell, whose content made the
/// same anonymous table again, until the stack overflowed and took the
/// compositor with it.
#[test]
fn an_element_shown_as_a_cell_lays_out_as_a_cell() {
    for html in [
        "<table><tr><td style='white-space: nowrap'><a href='x'><img src='r.png' width='16' height='16'>\
         <span style='display: table-cell; vertical-align: middle'> 1 </span></a></td></tr></table>",
        "<div><span style='display: table-cell'>1</span><span style='display: table-cell'>2</span></div>",
        "<div style='display: table-row'><span style='display: table-cell'>1</span>\
         <span style='display: table-cell'>2</span></div>",
        "<div style='display: table'><div style='display: table-row-group'>\
         <span style='display: table-cell'>1</span><b style='display: table-cell'>2</b></div></div>",
    ] {
        let (_, l) = lay(html, 600.0);
        let (x1, y1) = text_at(&l, "1");
        if html.contains("2</") {
            let (x2, y2) = text_at(&l, "2");
            assert!(x2 > x1 && (y2 - y1).abs() < 0.5, "{html}: cells side by side: {:?}", texts(&l));
        }
    }
}

/// A tree far deeper than `normalize` makes, built by hand: a block holding
/// an orphan row holding an orphan cell holding the next block, 20,000 times
/// over, so every level opens another anonymous table. Without a depth limit
/// its layout recursed until the stack overflowed, as PR 437's loop did; with
/// one it stops at `MAX_DEPTH`, lays out what's above, and says it cut.
#[test]
fn layout_stops_at_a_depth_limit_instead_of_overflowing_the_stack() {
    use simplehtml::layout::{MAX_DEPTH, fitting_width};
    use simplehtml::{Kind, Node};
    let seed = normalize(
        "<div><span style='display: table-row'><span style='display: table-cell'>a</span></span></div>",
    );
    assert_eq!(MAX_DEPTH as usize, 3 * simplehtml::Limits::default().depth);
    let chain = |text: &str| {
        let t = seed.nodes.iter().position(|n| matches!(&n.kind, Kind::Text(s) if s == text)).unwrap();
        let cell = seed.nodes.iter().position(|n| n.children.contains(&(t as NodeId))).unwrap();
        let row = seed.nodes.iter().position(|n| n.children.contains(&(cell as NodeId))).unwrap();
        let div = seed.nodes.iter().position(|n| n.children.contains(&(row as NodeId))).unwrap();
        (seed.nodes[div].clone(), seed.nodes[row].clone(), seed.nodes[cell].clone(), seed.nodes[t].clone())
    };
    let (div, row, cell, text) = chain("a");
    let mut doc = seed.clone();
    doc.nodes.truncate(1);
    doc.nodes[0].children = vec![1];
    let levels = 20_000;
    for _ in 0..levels {
        let at = doc.nodes.len() as NodeId;
        doc.nodes.push(Node { children: vec![at + 1], ..div.clone() });
        doc.nodes.push(Node { children: vec![at + 2], ..row.clone() });
        doc.nodes.push(Node { children: vec![at + 3], ..cell.clone() });
    }
    doc.nodes.push(text);
    // On a thread with a small stack, so an overflow shows up even where the
    // test harness's threads are given more.
    let l = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let width = fitting_width(&doc, 600.0, &mut Fixed, &|_| None, &mut Default::default());
            layout(&doc, width, &mut Fixed, &|_| None)
        })
        .unwrap()
        .join()
        .expect("laid out without overflowing the stack");
    assert!(l.cut_offs > 0, "the limit was reached");
    assert!(l.height.is_finite());
    // A tree within the limits is never cut.
    let (_, l) = lay("<div><span style='display: table-cell'>1</span></div>", 600.0);
    assert_eq!(l.cut_offs, 0);
}

/// A runaway layout, made by hand: a tree whose nodes share their children (a
/// shape `Doc::validate` refuses), each div listing the next one twice, so 41
/// nodes lay out as 2^40 boxes. Without fuel it would never finish; with it,
/// layout stops within its budget, returns the page as far as it got, and
/// says it's truncated.
#[test]
fn layout_that_runs_away_stops_when_its_fuel_runs_out() {
    use simplehtml::layout::fuel_budget;
    let mut doc = normalize("<div>a</div>");
    let div = doc
        .nodes
        .iter()
        .position(|n| {
            n.children.len() == 1 && doc.nodes[n.children[0] as usize].kind != simplehtml::Kind::Element
        })
        .unwrap();
    let (div, text) = (doc.nodes[div].clone(), doc.nodes[div + 1].clone());
    doc.nodes.truncate(1);
    doc.nodes[0].children = vec![1];
    let levels = 40;
    for i in 1..=levels {
        let next = i as NodeId + 1;
        doc.nodes.push(simplehtml::Node { children: vec![next, next], ..div.clone() });
    }
    doc.nodes.push(text);
    let start = std::time::Instant::now();
    let l = layout(&doc, 600.0, &mut Fixed, &|_| None);
    assert!(l.truncated, "ran out of fuel");
    assert!(l.fuel_used <= fuel_budget(&doc));
    assert!(!texts(&l).is_empty(), "the page as far as it got: {:?}", l.dump());
    assert!(start.elapsed().as_secs() < 5, "stopped promptly: {:?}", start.elapsed());
    // An ordinary page doesn't.
    let (doc, l) = lay("<p>a <b>b</b></p><table><tr><td>c</td></tr></table>", 600.0);
    assert!(!l.truncated);
    assert!(l.fuel_used > 0 && l.fuel_used < fuel_budget(&doc));
}

/// The work counters, which CI can compare where timings are noise: the same
/// page at the same width counts the same, and a resize that keeps intrinsic
/// widths finds them instead of working them out.
#[test]
fn layout_counts_its_work() {
    use simplehtml::layout::{Intrinsics, layout_keeping};
    let doc =
        normalize("<p>aaaa bbbb</p><table><tr><td>cc</td><td><img width=10 height=10></td></tr></table>");
    let l = layout(&doc, 600.0, &mut Fixed, &|_| None);
    let s = l.stats;
    assert_eq!(s, layout(&doc, 600.0, &mut Fixed, &|_| None).stats, "deterministic");
    // The root, the paragraph, the table, its two cells, the image.
    assert_eq!(s.boxes, 6, "{s:?}");
    // The paragraph's text, and the cell's twice: for the table's column
    // widths, then laid out.
    assert_eq!(s.text_runs, 3, "{s:?}");
    assert_eq!(s.lines, 3, "{s:?}");
    // Its columns measured once (kept for its width and its columns'), then
    // laid out: two passes, as the roadmap wants.
    assert_eq!(s.table_passes, 2, "{s:?}");
    assert_eq!(s.most_table_passes, 2, "{s:?}");
    assert_eq!(s.paints, l.paints.len() as u64);
    assert!(s.words >= 3 && s.intrinsic_misses > 0, "{s:?}");
    let mut kept = Intrinsics::default();
    layout_keeping(&doc, 600.0, &mut Fixed, &|_| None, &mut kept);
    let again = layout_keeping(&doc, 590.0, &mut Fixed, &|_| None, &mut kept).stats;
    assert!(again.intrinsic_hits > 0 && again.intrinsic_misses == 0, "{again:?}");
}

#[test]
fn intrinsic_widths_kept_between_widths_lay_out_as_a_fresh_layout_does() {
    // Every corpus page, resized narrower step by step through the newsletter's
    // 480px media query (which changes its styles) and back: laid out keeping
    // intrinsic widths from the layout before, as a resized window does, each
    // is laid out just as it is from nothing.
    for name in [
        "mail/newsletter",
        "mail/receipt",
        "mail/hybrid",
        "mail/thread",
        "mail/reply",
        "mail/rtl",
        "help/sample",
    ] {
        let path = format!("{}/tests/corpus/{name}.html", env!("CARGO_MANIFEST_DIR"));
        let doc = normalize(&std::fs::read_to_string(path).unwrap());
        let mut kept = simplehtml::layout::Intrinsics::default();
        for width in (300..=700).rev().step_by(37).chain((300..=700).step_by(41)) {
            let width = width as f32;
            let keeping = simplehtml::layout::layout_keeping(&doc, width, &mut Fixed, &|_| None, &mut kept);
            let fresh = layout(&doc, width, &mut Fixed, &|_| None);
            assert_eq!(keeping.dump(), fresh.dump(), "{name} at {width}");
        }
    }
}

#[test]
fn a_page_that_cant_be_narrower_fits_at_its_min_content_width() {
    let html = "<body style='margin:8px'><p>Having trouble reading this email? View it in your browser.</p>\
                <table width='600' cellpadding='0' cellspacing='0'><tr><td>A fixed-width table</td></tr></table></body>";
    let doc = normalize(html);
    let mut kept = simplehtml::layout::Intrinsics::default();
    let fit = |w: f32, kept: &mut _| simplehtml::layout::fitting_width(&doc, w, &mut Fixed, &|_| None, kept);
    // The table and the body's margins: no narrower than that.
    assert_eq!(fit(400.0, &mut kept), 616.0);
    assert_eq!(fit(300.0, &mut kept), 616.0, "the same at any narrower view");
    // Wider views take their own width.
    assert_eq!(fit(800.0, &mut kept), 800.0);
    // A page that can wrap to anything fits any view.
    let fluid = normalize("<p>Words that wrap anywhere at all.</p>");
    let mut kept = simplehtml::layout::Intrinsics::default();
    assert_eq!(simplehtml::layout::fitting_width(&fluid, 300.0, &mut Fixed, &|_| None, &mut kept), 300.0);
}

#[test]
fn media_queries_follow_the_view_not_the_width_laid_out_at() {
    // Laid out 600 wide for a 400px view, a page has the 400px view's styles.
    let doc = normalize("<style>@media (max-width:480px){.t{font-size:30px}}</style><p class=t>Hi</p>");
    let lay = |view: f32| {
        let mut kept = simplehtml::layout::Intrinsics::default();
        simplehtml::layout::layout_in_view(&doc, 600.0, view, &mut Fixed, &|_| None, &mut kept)
    };
    let size = |l: &Layout| {
        l.paints.iter().find_map(|p| match p {
            Paint::Text { font, .. } => Some(font.size),
            _ => None,
        })
    };
    assert_eq!(size(&lay(400.0)), Some(30.0));
    assert_eq!(size(&lay(600.0)), Some(16.0));
}

/// Found by fuzzing (the `normalize` target): a table row with no cells, so
/// no columns, was laid out minus one border-spacing wide.
#[test]
fn a_row_without_cells_is_no_width_not_less() {
    for width in [1.0, 600.0] {
        let (doc, l) = lay("<table><tr>  <t", width);
        l.check(&doc).unwrap_or_else(|e| panic!("at {width}px: {e}"));
    }
}

/// Found by fuzzing (the `css` target): an image's margins took no room in
/// its line and were taken off its box instead, which came out negative
/// when the margins were wider than the image.
#[test]
fn an_images_margins_take_room_beside_it() {
    let (doc, l) = lay("<p>a<img src='cid:x' width=20 style='margin: 0 16px'>b</p>", 600.0);
    l.check(&doc).unwrap();
    let image = l
        .paints
        .iter()
        .find_map(|p| match p {
            Paint::Image { rect, .. } => Some(*rect),
            _ => None,
        })
        .unwrap();
    assert_eq!(image.w, 20.0);
    let (ax, _) = text_at(&l, "a");
    let (bx, _) = text_at(&l, "b");
    // "a" is 8px wide; the image sits 16px past it, and "b" 16px past that.
    assert_eq!(image.x, ax + 8.0 + 16.0);
    assert_eq!(bx, image.x + 20.0 + 16.0);
    let (doc, narrow) = lay("<img src='cid:x' width=20 style='margin: 16px'>", 1.0);
    narrow.check(&doc).unwrap();
}

/// Found by fuzzing (the `email` target): negative margins on an empty body
/// made the page's height negative.
#[test]
fn a_page_is_never_less_than_empty() {
    let (doc, l) = lay("<body style='margin: -20px'></body>", 300.0);
    l.check(&doc).unwrap();
    assert_eq!(l.height, 0.0);
}

/// Found by fuzzing (the `normalize` target): a percentage width in a
/// percentage width multiplies, so tables nested 953% in 953% grew past any
/// limit. Resolved lengths stay within `MAX_LENGTH`, as declared ones do.
#[test]
fn percentages_of_percentages_stay_within_the_longest_length() {
    let mut html = String::new();
    for _ in 0..12 {
        html.push_str("<table width='953%'><tr><td>x");
    }
    let doc = normalize(&html);
    for width in [1.0, 916.0] {
        let l = layout(&doc, width, &mut Fixed, &|_| None);
        l.check(&doc).unwrap_or_else(|e| panic!("at {width}px: {e}"));
    }
}

/// Found by fuzzing (the `layout_doc` target): inline-blocks nested as deep
/// as the limits allow were cut off at `MAX_DEPTH`, as each one takes two
/// levels of layout's recursion (its box, then its line). Every kind of box
/// nested to the limit lays out whole, here on a test thread's small stack
/// in a debug build.
#[test]
fn boxes_nested_as_deep_as_the_limits_allow_are_never_cut_off() {
    let depth = simplehtml::Limits::default().depth;
    let nests: [(&str, &str); 6] = [
        ("<span style='display:inline-block'>", "</span>"),
        ("<span>", "</span>"),
        ("<div>", "</div>"),
        ("<table><tr><td>", "</td></tr></table>"),
        ("<ul><li>", "</li></ul>"),
        ("<div style='display:inline-block'><table><tr><td>", "</td></tr></table></div>"),
    ];
    for (open, close) in nests {
        let html = format!("{}x{}", open.repeat(depth), close.repeat(depth));
        let doc = normalize(&html);
        for width in [1.0, 600.0] {
            let l = layout(&doc, width, &mut Fixed, &|_| None);
            assert_eq!(l.cut_offs, 0, "{open} nested {depth} deep ({} nodes), at {width}px", doc.nodes.len());
            l.check(&doc).unwrap();
        }
    }
    // Normalizing keeps elements a level above the limit, for their text; a
    // tree from another process can have an inline-block there too.
    let html = format!("{}x{}", nests[0].0.repeat(depth), nests[0].1.repeat(depth));
    let mut doc = normalize(&html);
    let text = doc.nodes.iter().position(|n| matches!(n.kind, simplehtml::Kind::Text(_))).unwrap();
    doc.nodes[text].kind = simplehtml::Kind::Element;
    doc.nodes[text].style = doc.nodes[text - 1].style;
    doc.validate(&simplehtml::Limits::default()).unwrap();
    for width in [1.0, 600.0] {
        assert_eq!(
            layout(&doc, width, &mut Fixed, &|_| None).cut_offs,
            0,
            "{depth} inline-blocks, at {width}px"
        );
    }
}

/// Found by fuzzing (the `email` target): a child's negative margins made
/// its parent's content, and so the parent's box, less than nothing tall.
#[test]
fn a_box_is_never_less_than_empty() {
    for html in [
        "<ul><li style='margin:-20px'></li><li></li></ul>",
        "<div style='margin:-20px;border:1px solid'></div>",
    ] {
        let (doc, l) = lay(html, 300.0);
        l.check(&doc).unwrap_or_else(|e| panic!("{html}: {e}"));
    }
}

/// Found by fuzzing (the `layout_doc` target, then through HTML): negative
/// sizes were kept, and `overflow: hidden` with `height: -50px` clipped to a
/// box less than nothing tall. CSS has no negative sizes: they're ignored.
#[test]
fn negative_sizes_are_ignored() {
    let (doc, l) = lay(
        "<div style='overflow:hidden; height:-50px; width:-50px; min-width:-5%; max-width:-1px'>x</div>",
        300.0,
    );
    l.check(&doc).unwrap();
    let s = doc.style(1, 0);
    let auto = simplehtml::style::Length::Auto;
    assert_eq!([s.width, s.height, s.min_width, s.max_width], [auto; 4]);
}

/// Found by fuzzing (the `email` target): negative letter-spacing draws text
/// back over itself, past where its inline box began, and the box came out
/// less than no width.
#[test]
fn an_inline_box_is_never_less_than_no_width() {
    let (doc, l) = lay("<p><span style='letter-spacing: -20px'>Hello</span></p>", 300.0);
    l.check(&doc).unwrap();
}

/// Found by fuzzing in CI: a link (underlined) whose letters overlap by more
/// than their width was a word narrower than nothing, and its underline was
/// drawn minus that wide. It has none; a wider word keeps its underline.
#[test]
fn a_word_narrower_than_nothing_has_no_underline() {
    let (doc, l) = lay("<p style='letter-spacing: -20px'><a href='x'>n</a></p>", 300.0);
    l.check(&doc).unwrap();
    let lines = |l: &Layout| l.paints.iter().filter(|p| matches!(p, Paint::Fill { .. })).count();
    assert_eq!(lines(&l), 0);
    let (_, wide) = lay("<p><a href='x'>link</a></p>", 300.0);
    assert_eq!(lines(&wide), 1, "the underline of a word with width");
}

/// One underline for each line of a link, under its spaces too, as Chrome
/// draws it: not one for each word and space, which each frame draws.
#[test]
fn a_links_underline_is_one_line_for_each_line_it_spans() {
    let fills = |l: &Layout| -> Vec<(f32, f32, f32)> {
        l.paints
            .iter()
            .filter_map(|p| match p {
                Paint::Fill { rect, .. } => Some((rect.x, rect.y, rect.w)),
                _ => None,
            })
            .collect()
    };
    let (doc, l) = lay("<p><a href='x'>three short words</a> and <a href='y'>two more</a></p>", 600.0);
    l.check(&doc).unwrap();
    let one_line = fills(&l);
    assert_eq!(one_line.len(), 2, "one for each link: {one_line:?}");
    // Under all of "three short words" (8 px a letter here), spaces too.
    let words = texts(&l);
    assert_eq!((one_line[0].0, one_line[0].2), (words[0].0, 17.0 * 8.0), "{words:?}");
    // Wrapped onto two lines, a line under each.
    let (_, narrow) = lay("<p><a href='x'>three short words</a></p>", 60.0);
    let lines = fills(&narrow);
    assert!(lines.len() >= 2 && lines.windows(2).all(|w| w[0].1 != w[1].1), "{lines:?}");
}

#[test]
fn a_block_level_picture_is_as_high_as_its_picture() {
    // A Nintendo email's pictures were all `display: block` in links in cells:
    // laid out as empty blocks, they were 0 high and never drawn.
    let picture = |doc: &Doc| {
        doc.nodes.iter().position(|n| matches!(n.kind, simplehtml::Kind::Image(_))).unwrap() as NodeId
    };
    let sized = |html: &str, size: Option<(f32, f32)>| {
        let doc = normalize(html);
        let l = layout(&doc, 700.0, &mut Fixed, &|_| size);
        let painted = l.paints.iter().any(|p| matches!(p, Paint::Image { .. }));
        (l.boxes[&picture(&doc)], painted)
    };
    let hero = "<body style='margin:0'><table><tr><td><a href='https://a.example/'>\
                <img style='display:block;max-width:100%' width='680' src='https://a.example/x.png' alt='Mario'>\
                </a></td></tr></table></body>";
    // Its width, and its picture's shape for its height.
    let (b, painted) = sized(hero, Some((1360.0, 896.0)));
    assert_eq!((b.w, b.h), (680.0, 448.0));
    assert!(painted);
    // As wide as its picture, not its container, without a width.
    let (b, _) = sized(
        "<body style='margin:0'><img style='display:block' src='https://a.example/x.png'></body>",
        Some((300.0, 100.0)),
    );
    assert_eq!((b.w, b.h), (300.0, 100.0));
    // Narrowed by max-width, the height it gives shrinks with it.
    let (b, _) = sized(
        "<body style='margin:0'><div style='width:340px'><img style='display:block;max-width:100%' width='680' height='100' src='https://a.example/x.png'></div></body>",
        None,
    );
    assert_eq!((b.w, b.h), (340.0, 50.0));
    // No picture yet and no height: a line for its alt text, as in a browser.
    let (b, _) = sized(hero, None);
    assert_eq!((b.w, b.h), (680.0, 19.2));
    // `<td align="center">` centres it, as it does a table.
    let (b, _) = sized(
        "<body style='margin:0'><table width='700' cellspacing='0' cellpadding='0'><tr><td align='center'>\
         <img style='display:block;margin:0' width='100' height='30' src='https://a.example/x.png'></td></tr></table></body>",
        None,
    );
    assert_eq!((b.x, b.w), (300.0, 100.0));
}

// ---- Flexbox, in first-party pages ----

fn lay_first_party(html: &str, width: f32) -> (Doc, Layout) {
    let doc = simplehtml::normalize_first_party(html);
    let l = layout(&doc, width, &mut Fixed, &|_| None);
    (doc, l)
}

fn box_of(doc: &Doc, l: &Layout, id: &str) -> Rect {
    let n = doc.nodes.iter().position(|n| n.anchor.as_deref() == Some(id)).unwrap_or_else(|| panic!("#{id}"));
    l.boxes[&(n as NodeId)]
}

#[test]
fn flex_items_sit_in_a_row_and_grow_into_the_room_left() {
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div style='display:flex'>\
         <div id=a style='width:100px'>a</div><div id=b style='flex:1'>b</div>\
         <div id=c style='width:50px'>c</div></div></body>",
        600.0,
    );
    let (a, b, c) = (box_of(&doc, &l, "a"), box_of(&doc, &l, "b"), box_of(&doc, &l, "c"));
    assert_eq!((a.x, a.w), (0.0, 100.0));
    assert_eq!((b.x, b.w), (100.0, 450.0));
    assert_eq!((c.x, c.w), (550.0, 50.0));
    assert_eq!((a.y, b.y, c.y), (0.0, 0.0, 0.0));
}

#[test]
fn flex_grow_shares_room_by_factor_and_respects_max_width() {
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div style='display:flex'>\
         <div id=a style='flex:1'>a</div><div id=b style='flex:2'>b</div>\
         <div id=c style='flex:1;max-width:50px'>c</div></div></body>",
        650.0,
    );
    // c stops at 50; a and b share the other 600 one to two.
    assert_eq!(box_of(&doc, &l, "c").w, 50.0);
    assert_eq!(box_of(&doc, &l, "a").w, 200.0);
    assert_eq!(box_of(&doc, &l, "b").w, 400.0);
}

#[test]
fn flex_items_shrink_but_not_below_their_longest_word() {
    // Each item wants 30 characters (240 px) and has a 10-character word.
    let words = "aaaaaaaaaa b c d e f g h i j";
    let (doc, l) = lay_first_party(
        &format!(
            "<body style='margin:0'><div style='display:flex'>\
             <div id=a>{words}</div><div id=b>{words}</div></div></body>"
        ),
        300.0,
    );
    let (a, b) = (box_of(&doc, &l, "a"), box_of(&doc, &l, "b"));
    assert_eq!((a.w, b.w), (150.0, 150.0));
    let (doc, l) = lay_first_party(
        &format!(
            "<body style='margin:0'><div style='display:flex'>\
             <div id=a>{words}</div><div id=b>{words}</div></div></body>"
        ),
        100.0,
    );
    // Too narrow: each keeps its 80 px word and the row overflows.
    assert_eq!(box_of(&doc, &l, "a").w, 80.0);
    assert_eq!(box_of(&doc, &l, "b").x, 80.0);
}

#[test]
fn justify_content_and_align_items_place_items() {
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div style='display:flex;justify-content:space-between;align-items:center'>\
         <div id=a style='width:100px;height:40px'></div><div id=b style='width:100px;height:20px'></div>\
         <div id=c style='width:100px;height:10px'></div></div></body>",
        500.0,
    );
    let (a, b, c) = (box_of(&doc, &l, "a"), box_of(&doc, &l, "b"), box_of(&doc, &l, "c"));
    assert_eq!((a.x, b.x, c.x), (0.0, 200.0, 400.0));
    assert_eq!((a.y, b.y, c.y), (0.0, 10.0, 15.0));
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div style='display:flex;justify-content:center'>\
         <div id=a style='width:100px'>a</div><div id=b style='width:100px'>b</div></div></body>",
        500.0,
    );
    assert_eq!((box_of(&doc, &l, "a").x, box_of(&doc, &l, "b").x), (150.0, 250.0));
}

#[test]
fn flex_items_stretch_to_their_line() {
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div style='display:flex'>\
         <div id=a style='height:60px;width:50px'></div>\
         <div id=b style='background:red;width:50px'>b</div>\
         <div id=c style='align-self:flex-start;width:50px'>c</div></div></body>",
        500.0,
    );
    assert_eq!(box_of(&doc, &l, "b").h, 60.0);
    assert!(box_of(&doc, &l, "c").h < 60.0);
    // Its background is drawn as high as it is.
    let fill = l.paints.iter().find_map(|p| match p {
        Paint::Fill { rect, .. } => Some(*rect),
        _ => None,
    });
    assert_eq!(fill.map(|r| r.h), Some(60.0));
}

#[test]
fn flex_wrap_and_gap() {
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div style='display:flex;flex-wrap:wrap;gap:10px 20px'>\
         <div id=a style='width:250px;height:30px'></div><div id=b style='width:250px;height:30px'></div>\
         <div id=c style='width:250px;height:30px'></div></div></body>",
        600.0,
    );
    let (a, b, c) = (box_of(&doc, &l, "a"), box_of(&doc, &l, "b"), box_of(&doc, &l, "c"));
    assert_eq!((a.x, a.y), (0.0, 0.0));
    assert_eq!((b.x, b.y), (270.0, 0.0));
    assert_eq!((c.x, c.y), (0.0, 40.0));
}

#[test]
fn an_auto_margin_pushes_flex_items_apart() {
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div style='display:flex'>\
         <div id=a style='width:100px'>a</div><div id=b style='width:100px;margin-left:auto'>b</div></div></body>",
        500.0,
    );
    assert_eq!(box_of(&doc, &l, "b").x, 400.0);
}

#[test]
fn flex_columns_grow_into_a_given_height() {
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div id=col style='display:flex;flex-direction:column;height:300px'>\
         <div id=a style='height:50px'></div><div id=b style='flex:1'></div>\
         <div id=c style='height:50px'></div></div></body>",
        500.0,
    );
    let (a, b, c) = (box_of(&doc, &l, "a"), box_of(&doc, &l, "b"), box_of(&doc, &l, "c"));
    assert_eq!((b.y, b.h, b.w), (50.0, 200.0, 500.0));
    assert_eq!(c.y, 250.0);
    assert_eq!(a.w, 500.0);
    assert_eq!(box_of(&doc, &l, "col").h, 300.0);
}

#[test]
fn text_beside_elements_in_a_flex_row_is_an_item_of_its_own() {
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div style='display:flex'>hello <b id=b>bold</b> world</div></body>",
        500.0,
    );
    // "hello" (5 characters, 40 px), then the bold item, then "world".
    assert_eq!(box_of(&doc, &l, "b").x, 40.0);
    assert_eq!(text_at(&l, "world").0, 72.0);
}

#[test]
fn flex_is_a_block_in_untrusted_documents_and_parts() {
    let page = "<body style='margin:0'><div style='display:flex'>\
                <div id=a>a</div><div id=b>b</div></div></body>";
    let (doc, l) = lay(page, 500.0);
    assert!(box_of(&doc, &l, "b").y > 0.0, "stacked as blocks");
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><div data-untrusted><div style='display:flex'>\
         <div id=a>a</div><div id=b>b</div></div></div></body>",
        500.0,
    );
    assert!(box_of(&doc, &l, "b").y > 0.0, "stacked inside untrusted content too");
    let (doc, l) = lay_first_party(page, 500.0);
    assert_eq!(box_of(&doc, &l, "b").y, 0.0);
}

#[test]
fn a_flex_rows_intrinsic_width_is_its_items_side_by_side() {
    // A flex row in a shrink-to-fit table cell: as wide as both items.
    let (doc, l) = lay_first_party(
        "<body style='margin:0'><table cellspacing=0 cellpadding=0><tr><td>\
         <div id=row style='display:flex;gap:10px'><span>aaaa</span><span>bbbb</span></div>\
         </td></tr></table></body>",
        500.0,
    );
    assert_eq!(box_of(&doc, &l, "row").w, 74.0);
}

#[test]
fn a_text_indent_past_the_edge_keeps_inline_padding_a_share_of_the_block() {
    // An inline box's percentage padding is of the block's width, not of
    // what's left of the first line after its indent: fuzzing found an
    // indent wider than the block made that less than nothing, and the box's
    // height with it (#729).
    let page = |indent: &str| {
        format!(
            "<body style='margin:0'><div style='text-indent:{indent}'>\
             <span style='padding:10% 0'>word</span></div>"
        )
    };
    let (doc, plain) = lay(&page("0"), 200.0);
    let (_, pushed) = lay(&page("300px"), 200.0);
    let span = node_with_text(&doc, "word");
    assert_eq!(pushed.boxes[&span].h, plain.boxes[&span].h);
    assert!(plain.boxes[&span].h >= 40.0, "{:?}", plain.boxes[&span]);
}

#[test]
fn a_word_broken_anywhere_is_no_narrower_than_its_widest_letter() {
    // Accented and CJK letters take more than one byte each: the narrowest
    // a cell can go is still one letter (8 px at 16 px), not less.
    for word in ["ééééé", "漢字漢字漢", "abcde"] {
        let html = format!(
            "<table style='border-spacing:0'><tr><td style='width:1px;padding:0;overflow-wrap:anywhere'>{word}</td></tr></table>"
        );
        let (doc, l) = lay(&html, 300.0);
        let cell = l.boxes[&node_with_text(&doc, word)];
        assert!(cell.w >= 8.0, "{word}: a cell {} wide", cell.w);
        assert_eq!(texts(&l).len(), 5, "{word}: a letter a line: {:?}", texts(&l));
    }
}

#[test]
fn a_background_picture_is_placed_in_its_box_by_size_and_position() {
    // A 200x100 picture in a 400x200 cell (no padding, no border).
    let html = |style: &str| {
        format!(
            "<table style='border-spacing:0'><tr><td style='width:400px;height:200px;padding:0;\
             background:url(https://x/a.png) {style}'>x</td></tr></table>"
        )
    };
    let placed = |style: &str, known: bool| {
        let doc = normalize(&html(style));
        let size = |_| known.then_some((200.0, 100.0));
        let l = layout(&doc, 600.0, &mut Fixed, &size);
        let found = l.paints.iter().find_map(|p| match p {
            Paint::Background { clip, rect, repeat, node, .. } => Some((*clip, *rect, *repeat, *node)),
            _ => None,
        });
        let (clip, rect, repeat, node) = found.expect("a background");
        assert!(matches!(&doc.nodes[node as usize].kind, simplehtml::Kind::Image(i) if i.background));
        assert_eq!((clip.w, clip.h), (400.0, 200.0), "{style}: cut to the cell");
        ((rect.x - clip.x, rect.y - clip.y, rect.w, rect.h), repeat)
    };
    assert_eq!(
        placed("", true),
        ((0.0, 0.0, 200.0, 100.0), [true, true]),
        "its own size, top left, repeated"
    );
    assert_eq!(placed("no-repeat center", true), ((100.0, 50.0, 200.0, 100.0), [false, false]));
    assert_eq!(placed("no-repeat right bottom", true).0, (200.0, 100.0, 200.0, 100.0));
    assert_eq!(placed("no-repeat 10px 20px", true).0, (10.0, 20.0, 200.0, 100.0));
    assert_eq!(placed("center / cover", true).0, (0.0, 0.0, 400.0, 200.0), "as small as covers it");
    assert_eq!(placed("0 0 / contain", true).0, (0.0, 0.0, 400.0, 200.0), "as large as fits");
    assert_eq!(placed("0 0 / 100px", true).0, (0.0, 0.0, 100.0, 50.0), "a width keeps its proportions");
    assert_eq!(placed("repeat-x", true).1, [true, false]);
    assert_eq!(placed("center", false).0.2, 0.0, "nowhere until its size is known");
}

#[test]
fn decoration_lines_take_their_own_colour_and_style() {
    // Fixed measure: 16 px text, 8 px letters; lines 1 px thick (16 / 14,
    // at least 1 → 1.14).
    let lines = |style: &str| {
        let (_, l) =
            lay(&format!("<body style='margin:0;color:#000'><span style='{style}'>ab cd</span>"), 300.0);
        l.paints
            .iter()
            .filter_map(|p| match p {
                Paint::Fill { rect, color, .. } => Some((rect.y, rect.w, color.0, 0.0)),
                Paint::Line { rect, color, dash } => Some((rect.y, rect.w, color.0, *dash)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let plain = lines("text-decoration:underline");
    assert_eq!(plain.len(), 1, "one line under both words and the space: {plain:?}");
    let (y, w, color, dash) = plain[0];
    assert_eq!((w, color, dash), (40.0, [0, 0, 0, 255], 0.0));

    let red = lines("text-decoration:underline;text-decoration-color:red");
    assert_eq!(red, [(y, w, [255, 0, 0, 255], 0.0)]);
    assert_eq!(lines("text-decoration:underline red"), red, "the shorthand's colour");
    assert_eq!(lines("text-decoration:underline red;text-decoration-color:currentcolor"), plain);

    let thick = 16.0_f32 / 14.0;
    assert_eq!(lines("text-decoration:underline dotted"), [(y, w, [0, 0, 0, 255], thick)]);
    assert_eq!(
        lines("text-decoration:underline;text-decoration-style:dashed"),
        [(y, w, [0, 0, 0, 255], thick * 3.0)]
    );
    let double = lines("text-decoration:underline double");
    assert_eq!(
        double.iter().map(|l| l.0).collect::<Vec<_>>(),
        [y, y + thick * 2.0],
        "the second below the first"
    );
    assert_eq!(lines("text-decoration:underline wavy"), plain, "wavy is drawn solid");
    // A later shorthand without a colour or style puts them back.
    assert_eq!(lines("text-decoration:underline red dotted;text-decoration:underline"), plain);
    // Carried down to inline boxes inside, with the lines.
    let (_, l) =
        lay("<body style='margin:0'><p style='text-decoration:underline dashed blue'><b>bold</b></p>", 300.0);
    assert!(l.paints.iter().any(|p| matches!(p, Paint::Line { color, .. } if color.0 == [0, 0, 255, 255])));
}

/// `text-align: justify` (#804): lines spread to the width, but not a
/// block's last line, nor one a <br> ends.
#[test]
fn justified_lines_spread_but_the_last_stays_at_the_start() {
    let (_, l) = lay(
        "<body style='margin:0'><p style='text-align:justify;margin:0'>aa bb cc dd ee ff gg</p>\
         <p style='text-align:justify;margin:0'>one<br>two three four five six</p></body>",
        100.0,
    );
    // 8 px a character, 100 px: "aa bb cc dd" is 88 px, its 3 spaces 4 px
    // wider each; the last line, "ee ff gg", keeps its plain spaces.
    assert_eq!(text_at(&l, "dd").0, 84.0);
    assert_eq!(text_at(&l, "ee ff gg").0, 0.0);
    // Ending in a <br>, "one" is alone; "two three" before "four" spreads.
    assert_eq!(text_at(&l, "one").0, 0.0);
    assert_eq!(text_at(&l, "three").0, 60.0);
    assert_eq!(text_at(&l, "six").0, 0.0);
}

/// `text-overflow: ellipsis` (#804): a line too wide for a box that clips
/// its overflow ends with "…" where it fits.
#[test]
fn text_overflow_ellipsis_ends_a_clipped_line_with_an_ellipsis() {
    let line = |style: &str| {
        let (_, l) = lay(
            &format!(
                "<body style='margin:0'><p style='margin:0;width:100px;{style}'>aaaa bbbb <b>cccc</b> dddd</p></body>"
            ),
            400.0,
        );
        texts(&l).into_iter().map(|t| t.2).collect::<Vec<_>>()
    };
    let clipped = "white-space:nowrap;overflow:hidden";
    // 100 px less the ellipsis's 8 leaves 92: "aaaa bbbb " is 80, then one
    // more letter of "cccc", bold, then "…" in the paragraph's font.
    assert_eq!(line(&format!("{clipped};text-overflow:ellipsis")), ["aaaa bbbb", "c", "\u{2026}"]);
    // Clip (the initial value) cuts nothing from the line.
    assert_eq!(line(clipped), ["aaaa bbbb", "cccc", "dddd"]);
    // Without overflow hidden, nothing is cut.
    assert_eq!(line("white-space:nowrap;text-overflow:ellipsis"), ["aaaa bbbb", "cccc", "dddd"]);
    // A line that fits is left alone.
    let (_, l) = lay(
        "<body style='margin:0'><p style='margin:0;width:100px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis'>aaaa</p></body>",
        400.0,
    );
    assert_eq!(texts(&l).into_iter().map(|t| t.2).collect::<Vec<_>>(), ["aaaa"]);
}

/// Right-to-left text (#805): a line's words are put in the order they're
/// seen by UAX 9, a right-to-left word drawn alone, and an inline box covers
/// its words wherever they went.
#[test]
fn right_to_left_words_are_put_in_the_order_they_are_read() {
    // In a left-to-right paragraph, the Hebrew pair sits between the
    // English words as one run, kept in the order it's read for the shaper
    // to turn around: 8 px a letter, "abc " is 32.
    let (_, l) = lay("<body style='margin:0'><p style='margin:0'>abc שלום עולם def</p></body>", 400.0);
    assert_eq!(text_at(&l, "abc").0, 0.0);
    assert_eq!(text_at(&l, "שלום עולם").0, 32.0);
    assert_eq!(text_at(&l, "def").0, 112.0);
    // With the pair in other fonts, each word is placed by itself: "עולם",
    // read second, comes first from the left.
    let (_, l) =
        lay("<body style='margin:0'><p style='margin:0'>abc <i>שלום</i> <b>עולם</b> def</p></body>", 400.0);
    assert_eq!(text_at(&l, "עולם").0, 32.0);
    assert_eq!(text_at(&l, "שלום").0, 72.0);

    // A right-to-left paragraph, 140 px of 200 with the bold box's padding,
    // starts 60 px in. Its English
    // pair keeps its own order but comes first from the left, read last.
    let (doc, l) = lay(
        "<body style='margin:0'><p dir='rtl' style='margin:0;width:200px'>שלום <b id='b' style='padding:0 2px'>עולם</b> abc def</p></body>",
        400.0,
    );
    assert_eq!(text_at(&l, "abc def").0, 60.0);
    assert_eq!(text_at(&l, "עולם").0, 126.0);
    assert_eq!(text_at(&l, "שלום").0, 168.0);
    let b = box_of(&doc, &l, "b");
    assert_eq!((b.x, b.w), (124.0, 36.0), "the bold box is around its word");

    // Left-to-right lines with nothing right-to-left are as they were.
    let (_, l) = lay("<body style='margin:0'><p style='margin:0'>abc <b>def</b> ghi</p></body>", 400.0);
    assert_eq!(
        texts(&l).into_iter().map(|t| (t.0, t.2)).collect::<Vec<_>>(),
        [(0.0, "abc".into()), (32.0, "def".into()), (64.0, "ghi".into())]
    );
}
