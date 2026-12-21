//! Path nodes: vector shapes from SVG path data, inline or in a blob.

use super::*;
use crate::scene::{Paint, PathItem, Rgba};

fn paths(d: &mut Desktop) -> Vec<PathItem> {
    d.draw_list().layers.into_iter().flat_map(|l| l.paths).collect()
}

#[test]
fn a_path_draws_its_shape_placed_in_its_view_box_in_its_fill() {
    let mut d = desk();
    let ops = json!([
        {"op": "create", "id": 2, "type": "path", "props": {
            "d": "M0 0 H24 V24 Z", "view_box": [0, 0, 24, 24], "w": 96, "h": 48,
            "fill": "#ff0000", "fill_rule": "evenodd"}},
        {"op": "create", "id": 3, "type": "path", "props": {"d": "M10 10 h30 v20 z"}},
        {"op": "create", "id": 9, "type": "vstack", "props": {"align": "start"}},
        {"op": "insert", "parent": 1, "child": 9, "index": 0},
        {"op": "insert", "parent": 9, "child": 2, "index": 0},
        {"op": "insert", "parent": 9, "child": 3, "index": 1}
    ]);
    let w = open(&mut d, 7, ops);
    d.relayout();
    let (a, b) = (global(&d, w, 2), global(&d, w, 3));
    let at = d.scene.screen_rects()[&a].0;
    let drawn = paths(&mut d);
    let [p, q] = &drawn[..] else { panic!("{drawn:?}") };
    assert_eq!((p.node, q.node), (a, b));
    // 24 units square into 96 by 48: 2 px a unit, centred across.
    assert_eq!(p.scale, 2.0);
    assert_eq!(p.origin, (at.x + 24.0, at.y));
    assert_eq!(p.rect, Rect { x: at.x + 24.0, y: at.y, w: 48.0, h: 48.0 });
    assert_eq!((p.color, &p.paint), (Rgba([255, 0, 0, 255]), &Paint::Fill { even_odd: true }));
    // Unsized and without a view box: a px a unit, as big as the path from (0, 0).
    let bt = d.scene.screen_rects()[&b].0;
    assert_eq!((bt.w, bt.h), (40.0, 30.0));
    assert_eq!((q.scale, q.origin, &q.paint), (1.0, (bt.x, bt.y), &Paint::Fill { even_odd: false }));
}

#[test]
fn bad_path_data_is_refused_with_why_and_changes_nothing() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "path", "props": {"d": "M0 0 H10 V10 Z"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    let refused = |d: &mut Desktop, id, ops: Value| {
        let out = d.call(request(id, "commit", json!({"window": w, "ops": ops}), false));
        out.iter()
            .find_map(|o| match o {
                Out::Respond { result: Err(e), .. } => Some(e.message.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("accepted: {out:?}"))
    };
    let e = refused(&mut d, 8, json!([{"op": "set", "id": 2, "props": {"d": "M0 0 L10"}}]));
    assert!(e.contains("bad path data"), "{e}");
    let e = refused(&mut d, 9, json!([{"op": "create", "id": 3, "type": "path", "props": {"d": 5}}]));
    assert!(e.contains("string"), "{e}");
    let huge = format!("M0 0 {}", "L1 1 ".repeat(60_000));
    let e = refused(&mut d, 10, json!([{"op": "set", "id": 2, "props": {"d": huge}}]));
    assert!(e.contains("at most"), "{e}");
    // The first shape still draws.
    let drawn = paths(&mut d);
    assert_eq!(drawn.len(), 1);
    assert_eq!(drawn[0].geometry.bounds.w, 10.0);
}

#[test]
fn a_path_is_filled_and_stroked_with_gradients_and_a_bad_one_is_refused() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "path", "props": {
                "d": "M0 0 H10 V10 Z", "fill": "linear-gradient(45deg, var(--accent), #0000ff)",
                "stroke": "radial-gradient(circle, white, black)", "stroke_width": 2}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    d.relayout();
    let drawn = paths(&mut d);
    let [fill, stroke] = &drawn[..] else { panic!("{drawn:?}") };
    let g = fill.gradient.as_deref().expect("a gradient fill");
    assert_eq!(fill.color, Rgba::TRANSPARENT, "nothing over the gradient");
    assert_eq!(g.colors().nth(1), Some(Rgba([0, 0, 255, 255])));
    assert_ne!(g.colors().next(), Some(Rgba([255, 0, 255, 255])), "the theme's accent");
    assert!(matches!(stroke.paint, Paint::Stroke(_)) && stroke.gradient.is_some());
    // One that can't be read says why, and which prop; the old one stays.
    for (id, prop) in [(8, "fill"), (9, "stroke")] {
        let ops = json!([{"op": "set", "id": 2, "props": {prop: "linear-gradient(red)"}}]);
        let out = d.call(request(id, "commit", json!({"window": w, "ops": ops}), false));
        let why = out.iter().find_map(|o| match o {
            Out::Respond { result: Err(e), .. } => Some(e.message.clone()),
            _ => None,
        });
        let why = why.unwrap_or_else(|| panic!("accepted: {out:?}"));
        assert!(why.contains(prop) && why.contains("two colour stops"), "{why}");
    }
    assert_eq!(paths(&mut d), drawn);
    // A colour takes the gradient's place.
    commit(&mut d, 10, w, json!([{"op": "set", "id": 2, "props": {"fill": "#00ff00"}}]));
    let fill = &paths(&mut d)[0];
    assert_eq!((fill.color, fill.gradient.is_none()), (Rgba([0, 255, 0, 255]), true));
}

#[test]
fn a_path_in_a_blob_draws_once_it_arrives_and_a_bad_one_says_why() {
    let mut d = desk();
    let (good, bad) = ("ab".repeat(32), "cd".repeat(32));
    let out = d.call(request(7, "open_window", json!({"title": "Art"}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "path", "props": {"blob": good}},
        {"op": "create", "id": 3, "type": "path", "props": {"blob": bad}},
        {"op": "create", "id": 9, "type": "vstack", "props": {"align": "start"}},
        {"op": "insert", "parent": 1, "child": 9, "index": 0},
        {"op": "insert", "parent": 9, "child": 2, "index": 0},
        {"op": "insert", "parent": 9, "child": 3, "index": 1}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let me = Some("org.example.test".to_owned());
    for hash in [&good, &bad] {
        assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: me.clone() }), "{out:?}");
    }
    assert!(paths(&mut d).is_empty(), "nothing until it arrives");
    d.call(Call::Blob { hash: good.clone(), app: me.clone(), result: Ok(b"M0 0 H50 V20 H0 Z".to_vec()) });
    let out = d.call(Call::Blob { hash: bad.clone(), app: me.clone(), result: Ok(b"M0 0 Q".to_vec()) });
    d.relayout();
    let drawn = paths(&mut d);
    let [p] = &drawn[..] else { panic!("{drawn:?}") };
    assert_eq!(p.node, global(&d, window, 2));
    let at = d.scene.screen_rects()[&p.node].0;
    assert_eq!((at.w, at.h), (50.0, 20.0), "laid out at its size once it's here");
    let errors: Vec<_> = events(&out).into_iter().filter(|(_, e, _)| e == "error").collect();
    let [(node, _, v)] = &errors[..] else { panic!("{out:?}") };
    assert_eq!(*node, 3);
    assert!(v["message"].as_str().unwrap().contains("bad path data"), "{v}");
    // Only the app that fetched it may draw it without fetching it again.
    assert!(d.blob_ok.contains(&(me, good)));
}

#[test]
fn a_path_over_text_or_a_rect_over_a_path_keeps_the_order_it_was_drawn_in() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "label", "props": {"text": "Under"}},
            {"op": "create", "id": 3, "type": "path", "props": {"d": "M0 0 H10 V10 Z"}},
            {"op": "create", "id": 4, "type": "rect", "props": {"w": 10, "h": 10, "color": "#00ff00"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "insert", "parent": 1, "child": 4, "index": 2}
        ]),
    );
    d.relayout();
    let (label, path) = (global(&d, w, 2), global(&d, w, 3));
    let list = d.draw_list();
    let part = |f: &dyn Fn(&crate::scene::Layer) -> bool| list.layers.iter().position(f).unwrap();
    let text_at = part(&|l| l.texts.iter().any(|t| t.node == label));
    let path_at = part(&|l| l.paths.iter().any(|p| p.node == path));
    let rect_at = part(&|l| l.quads.iter().any(|q| q.rect.w == 10.0 && q.color == Rgba([0, 255, 0, 255])));
    assert!(text_at < path_at && path_at < rect_at, "{text_at} {path_at} {rect_at}");
    // Each part keeps its window's place on screen: the same frame key.
    assert_eq!(list.layers[text_at].key.0, list.layers[rect_at].key.0);
}

#[test]
fn a_stroked_path_draws_its_fill_then_its_stroke_and_only_its_stroke_unless_filled() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "path", "props": {
                "x": 0, "y": 0, "w": 100, "h": 100, "d": "M10 10 H90 V90 Z", "fill": "#0000ff",
                "stroke": "#ff0000", "stroke_width": 4, "stroke_join": "round", "stroke_cap": "square",
                "stroke_dash": [5], "stroke_miter": 0.5}},
            {"op": "create", "id": 3, "type": "path", "props": {
                "x": 0, "y": 120, "w": 100, "h": 100, "d": "M10 10 H90", "stroke": "$accent", "stroke_width": 0}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1}
        ]),
    );
    d.relayout();
    let (a, b) = (global(&d, w, 2), global(&d, w, 3));
    let drawn = paths(&mut d);
    let mine: Vec<_> = drawn.iter().filter(|p| p.node == a).collect();
    let [fill, stroke] = &mine[..] else { panic!("{mine:?}") };
    assert_eq!(fill.paint, Paint::Fill { even_odd: false });
    let Paint::Stroke(s) = &stroke.paint else { panic!("{stroke:?}") };
    assert_eq!((s.width, s.cap, s.join), (4.0, kurbo::Cap::Square, kurbo::Join::Round));
    assert_eq!(s.dash, vec![5.0, 5.0], "an odd list goes round twice");
    assert_eq!(s.miter_limit, 4.0, "under 1 takes the default");
    // Its box reaches out as far as the stroke can (square caps: half the width
    // times the square root of 2).
    assert!(stroke.rect.x < fill.rect.x - 2.0 && stroke.rect.w > fill.rect.w + 4.0);
    assert_eq!(stroke.color, Rgba([255, 0, 0, 255]));
    // Stroked only, a hairline, in a theme colour.
    let only: Vec<_> = drawn.iter().filter(|p| p.node == b).collect();
    let [hair] = &only[..] else { panic!("{only:?}") };
    assert!(matches!(&hair.paint, Paint::Stroke(s) if s.width == 0.0));
    // `fill: "none"` with no stroke draws nothing.
    commit(&mut d, 9, w, json!([{"op": "set", "id": 3, "props": {"stroke": "none", "fill": "none"}}]));
    assert!(paths(&mut d).iter().all(|p| p.node != b));
}

#[test]
fn outlines_and_a_shadow_go_under_a_path_outermost_first_and_on_a_label() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 2, "type": "path", "props": {
                "x": 0, "y": 0, "w": 100, "h": 100, "d": "M10 10 H90 V90 Z", "fill": "#0000ff",
                "outlines": [{"width": 4, "color": "#ff0000"}, {"width": 0, "color": "#00ff00"},
                             {"width": 6, "color": "#ffffff"}, {"width": 3}],
                "shadow": {"dx": 5, "dy": 7, "blur": 2}}},
            {"op": "create", "id": 3, "type": "label", "props": {
                "x": 0, "y": 120, "w": 300, "h": 60, "text": "Poster", "size": 40,
                "outlines": [{"width": 2, "color": "#000000"}], "shadow": {"dx": 1, "dy": 1, "color": "$accent"}}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1}
        ]),
    );
    d.relayout();
    let (a, b) = (global(&d, w, 2), global(&d, w, 3));
    let drawn = paths(&mut d);
    let mine: Vec<_> = drawn.iter().filter(|p| p.node == a).collect();
    // The shadow, then the outlines outermost first (a band without a colour or
    // a width is left out), then the fill.
    let [shadow, white, red, fill] = &mine[..] else { panic!("{mine:?}") };
    let spread = |p: &PathItem| match p.paint {
        Paint::Spread { by, blur, .. } => (by, blur),
        _ => panic!("{p:?}"),
    };
    assert_eq!((spread(shadow), shadow.color), ((10.0, 2.0), Rgba([0, 0, 0, 128])));
    assert_eq!((spread(white), white.color), ((10.0, 0.0), Rgba([255, 255, 255, 255])));
    assert_eq!((spread(red), red.color), ((4.0, 0.0), Rgba([255, 0, 0, 255])));
    assert_eq!(fill.paint, Paint::Fill { even_odd: false });
    // Moved by its offset, and its box reaching its spread and blur round that.
    assert_eq!(shadow.origin, (fill.origin.0 + 5.0, fill.origin.1 + 7.0));
    assert_eq!(shadow.rect.x, fill.rect.x + 5.0 - 12.0);
    assert_eq!(white.rect.w, fill.rect.w + 20.0);
    // A label keeps its effects, to draw from its curves.
    let list = d.draw_list();
    let text = list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node == b).expect("the label");
    let fx = text.effects.as_deref().expect("its effects");
    assert_eq!(fx.outlines, vec![(Rgba([0, 0, 0, 255]), 2.0)]);
    let [h] = fx.shadows[..] else { panic!("its shadow: {fx:?}") };
    assert_eq!((h.dx, h.dy, h.blur), (1.0, 1.0, 0.0));
    assert_ne!(h.color, Rgba([0, 0, 0, 128]), "a theme colour");
    assert_eq!(text.reach(), 3.0);
}
