//! The magnifier: a window kept over the others, showing what's under it enlarged
//! (see [`crate::lens`]).

use super::*;
use crate::headless::{Image, render};

const SCREEN: (u32, u32) = (1280, 800);

/// Open a window kept on top at (`x`, `y`), all of it a magnifier of `zoom`.
fn open_magnifier(d: &mut Desktop, request_id: u64, (x, y): (f32, f32), zoom: u32) -> (u64, NodeId) {
    let params = json!({"title": "Magnifier", "width": 240, "height": 160, "on_top": true});
    let out = d.call(request(request_id, "open_window", params, true));
    let Some(Out::Part { data, .. }) = out.first() else { panic!("{out:?}") };
    let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else { panic!() };
    commit(
        d,
        request_id + 1,
        window,
        json!([
            {"op": "create", "id": 2, "type": "magnifier", "props": {"zoom": zoom, "w": 240, "h": 160}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
        ]),
    );
    let frame = d.apps.frame_of(window).unwrap();
    d.scene.end_window_animation(frame);
    d.set(frame, json!({"x": x, "y": y}));
    settle(d);
    (window, frame)
}

fn picture(d: &mut Desktop, scale: f32) -> Option<Image> {
    let (w, h) = ((SCREEN.0 as f32 * scale) as u32, (SCREEN.1 as f32 * scale) as u32);
    match render(&d.draw_list(), w, h, scale) {
        Ok(i) => Some(i),
        Err(e) if e.starts_with("no GPU adapter") => {
            eprintln!("skipping: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

/// Each pixel under it is a square of its own colour, `zoom` a side, about the
/// middle, on ordinary and high-density displays.
#[test]
fn a_magnifier_shows_the_pixels_under_it_as_hard_edged_squares() {
    for (scale, zoom) in [(1.0, 8), (1.0, 3), (2.0, 8)] {
        let mut d = desk();
        d.set_pixel_scale(scale);
        let window = open(&mut d, 1, widgets());
        let frame = d.apps.frame_of(window).unwrap();
        d.scene.end_window_animation(frame);
        d.set(frame, json!({"x": 300, "y": 300}));
        settle(&mut d);

        // Its middle over the window's top left corner: the desktop, the shadow,
        // the edge and the title bar.
        let (window, magnifier) = open_magnifier(&mut d, 10, (185.0, 195.0), zoom);
        let node = global(&d, window, 2);
        let Some(shown) = picture(&mut d, scale) else { return };
        let lens = d.scene.screen_rects()[&node].0;
        // The same moment without it.
        d.set(magnifier, json!({"hidden": true}));
        let plain = picture(&mut d, scale).unwrap();
        let px = |v: f32| (v * scale).round() as i64;
        let (x, y, w, h) = (px(lens.x), px(lens.y), px(lens.w), px(lens.h));
        let middle = (x + w / 2, y + h / 2);
        let z = i64::from(zoom);
        let mut colours = std::collections::HashSet::new();
        let mut wrong = Vec::new();
        for py in y..y + h {
            for px in x..x + w {
                let from =
                    (middle.0 + (px - middle.0).div_euclid(z), middle.1 + (py - middle.1).div_euclid(z));
                let want = plain.pixel(from.0 as u32, from.1 as u32);
                let got = shown.pixel(px as u32, py as u32);
                // Drawn through 8 bits once more, a colour may round the other way.
                let near = want.iter().zip(&got).all(|(a, b)| a.abs_diff(*b) <= 2);
                if !near {
                    wrong.push(((px, py), got, from, want));
                }
                colours.insert(want);
            }
        }
        let n = wrong.len();
        assert!(n == 0, "scale {scale} zoom {zoom}: {n} wrong, as {:?}", &wrong[..n.min(5)]);
        assert!(colours.len() > 3, "there's something to magnify: {colours:?}");
    }
}

/// What changes under it changes in it; what's elsewhere doesn't touch it.
#[test]
fn a_magnifier_is_damaged_by_what_it_shows() {
    let mut d = desk();
    let window = open(&mut d, 1, widgets());
    let frame = d.apps.frame_of(window).unwrap();
    d.scene.end_window_animation(frame);
    place(&mut d, frame, 100.0, 100.0, 500.0);
    let (window, _) = open_magnifier(&mut d, 10, (700.0, 300.0), 8);
    let node = global(&d, window, 2);
    let lens = |d: &mut Desktop| {
        let list = d.draw_list();
        let found = list.layers.iter().flat_map(|l| &l.images).find(|i| i.node == node).cloned();
        found.expect("a lens")
    };
    let before = lens(&mut d);
    d.set(frame, json!({"x": 110}));
    assert!(crate::damage::same_image(&before, &lens(&mut d)), "the window isn't under it");
    d.set(frame, json!({"x": 700, "y": 300}));
    assert!(!crate::damage::same_image(&before, &lens(&mut d)), "now it is");
}

/// It stays over a window opened or raised after it, and never is the active one.
#[test]
fn a_window_on_top_stays_there_and_leaves_the_keyboard_alone() {
    let mut d = desk();
    let first = open(&mut d, 1, widgets());
    let first = d.apps.frame_of(first).unwrap();
    let (_, magnifier) = open_magnifier(&mut d, 10, (300.0, 300.0), 8);
    assert_eq!(d.top_window(), Some(first), "the window under it is still the active one");
    let second = open(&mut d, 20, widgets());
    let second = d.apps.frame_of(second).unwrap();
    assert_eq!(d.top_window(), Some(second));
    let above = |d: &Desktop, f: NodeId| {
        let order = d.scene.top_level();
        order.iter().position(|&i| i == magnifier) > order.iter().position(|&i| i == f)
    };
    assert!(above(&d, first) && above(&d, second));
    // The switcher goes between the others.
    d.wm.raise_next(&mut d.scene);
    d.restack();
    assert_eq!(d.top_window(), Some(first));
    assert!(above(&d, first) && above(&d, second));
}
