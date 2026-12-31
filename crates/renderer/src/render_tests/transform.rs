//! Transformed layers as the renderer draws them (see [`crate::transform`]).

use crate::headless::Image;
use crate::scene::Rect;
use crate::scene::{Align, DrawList, Layer, QuadItem, Rgba, TextItem};
use crate::transform::Affine;

const RED: Rgba = Rgba([255, 0, 0, 255]);
const WHITE: Rgba = Rgba([255, 255, 255, 255]);

fn quad(rect: Rect, color: Rgba, clip: Rect) -> QuadItem {
    QuadItem {
        rect,
        color,
        border_color: color,
        border_width: 0.0,
        radius: 0.0,
        clip,
        gradient: None,
        blur: 0.0,
        border_gradient: None,
        square: 0,
        inset: None,
        corners: None,
        dash: crate::scene::Dash::Solid,
    }
}

fn text(s: &str, size: f32, rect: Rect) -> TextItem {
    TextItem {
        node: 1,
        slot: 0,
        text: s.into(),
        font: crate::style::Font { size, ..crate::style::Font::default() },
        color: WHITE,
        align: Align::Left,
        icon: None,
        truncate: false,
        highlight: None,
        runs: None,
        stroke: None,
        effects: None,
        fill: None,
        rect,
        clip: rect,
    }
}

fn draw(layer: Layer, w: u32, h: u32, buffered: bool) -> Option<Image> {
    let list = DrawList { layers: vec![layer], ..DrawList::default() };
    match crate::headless::render_as(&list, w, h, 1.0, buffered) {
        Ok(img) => Some(img),
        Err(e) => {
            eprintln!("no GPU adapter ({e}): skipped");
            None
        }
    }
}

fn red(img: &Image, x: u32, y: u32) -> bool {
    let p = img.pixel(x, y);
    p[0] > 200 && p[1] < 60
}

fn turned(rect: Rect) -> Affine {
    let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    Affine::translate(-cx, -cy).then(&Affine::rotate(90.0)).then(&Affine::translate(cx, cy))
}

#[test]
fn a_turned_quad_draws_turned() {
    // 100 across and 20 down, turned a quarter about its middle: 20 across, 100 down.
    let r = Rect { x: 100.0, y: 100.0, w: 100.0, h: 20.0 };
    let layer =
        Layer { quads: vec![quad(r, RED, Rect::INFINITE)], transform: Some(turned(r)), ..Layer::default() };
    let Some(img) = draw(layer, 300, 300, false) else { return };
    assert!(red(&img, 150, 65) && red(&img, 150, 155), "the ends of the upright bar");
    assert!(!red(&img, 110, 110) && !red(&img, 190, 110), "not where it was");
    assert!(!red(&img, 135, 110) && red(&img, 145, 110), "20 across");
}

#[test]
fn a_clip_inside_a_transform_turns_with_it() {
    // The bar's right half is clipped away before the turn: its bottom half
    // goes once turned.
    let r = Rect { x: 100.0, y: 100.0, w: 100.0, h: 20.0 };
    let clip = Rect { x: 0.0, y: 0.0, w: 150.0, h: 300.0 };
    let layer = Layer { quads: vec![quad(r, RED, clip)], transform: Some(turned(r)), ..Layer::default() };
    let Some(img) = draw(layer, 300, 300, false) else { return };
    assert!(red(&img, 150, 70), "the top half stays");
    assert!(!red(&img, 150, 150), "the bottom half is clipped");
}

#[test]
fn scaled_text_draws_from_curves_as_large_text_would() {
    // 16 px text (under the curve threshold) scaled up 4 times is drawn from its
    // curves, with about the ink of 64 px text.
    let small = Rect { x: 0.0, y: 0.0, w: 200.0, h: 24.0 };
    let layer = Layer {
        texts: vec![text("Ag", 16.0, small)],
        transform: Some(Affine::scale(4.0, 4.0).then(&Affine::translate(10.0, 10.0))),
        ..Layer::default()
    };
    let Some(scaled) = draw(layer, 400, 140, false) else { return };
    let big = Layer {
        texts: vec![text("Ag", 64.0, Rect { x: 10.0, y: 10.0, w: 800.0, h: 96.0 })],
        ..Layer::default()
    };
    let plain = draw(big, 400, 140, false).unwrap();
    let ink = |img: &Image| img.pixels.chunks(4).map(|p| f64::from(p[0])).sum::<f64>() / 255.0;
    let (a, b) = (ink(&scaled), ink(&plain));
    assert!(b > 1000.0, "{b}");
    assert!((a / b - 1.0).abs() < 0.03, "{a:.0} scaled, {b:.0} at 64 px");
}

/// A turned title drawn at 1x against the same drawn at 4x and scaled down
/// (a 4x4 box filter): no gaps or dropouts along its edges, and coverage
/// that matches to within antialiasing.
#[test]
fn a_turned_title_matches_a_4x_reference_with_no_dropouts() {
    let r = Rect { x: 20.0, y: 60.0, w: 360.0, h: 80.0 };
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let m = Affine::translate(-cx, -cy).then(&Affine::rotate(30.0)).then(&Affine::translate(cx, cy));
    let layer = Layer { texts: vec![text("Curves", 64.0, r)], transform: Some(m), ..Layer::default() };
    let list = DrawList { layers: vec![layer], ..DrawList::default() };
    let (w, h) = (400u32, 220u32);
    let Ok(direct) = crate::headless::render(&list, w, h, 1.0) else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let big = crate::headless::render(&list, w * 4, h * 4, 4.0).unwrap();
    // Coverage, 0 to 1, from the red channel (white text on black), in sRGB
    // as both are stored: close enough for a comparison of edges.
    let cover = |img: &Image, x: u32, y: u32| f32::from(img.pixel(x, y)[0]) / 255.0;
    let reference = |x: u32, y: u32| {
        let mut sum = 0.0;
        for dy in 0..4 {
            for dx in 0..4 {
                sum += cover(&big, x * 4 + dx, y * 4 + dy);
            }
        }
        sum / 16.0
    };
    let (mut inked, mut dropouts, mut spills, mut diff) = (0, 0, 0, 0.0f64);
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (cover(&direct, x, y), reference(x, y));
            inked += usize::from(b > 0.5);
            // Solid in the reference but missing here, or the other way round.
            dropouts += usize::from(b > 0.95 && a < 0.5);
            spills += usize::from(b < 0.05 && a > 0.5);
            diff += f64::from((a - b).abs());
        }
    }
    assert!(inked > 2000, "the title is drawn: {inked} pixels");
    assert_eq!((dropouts, spills), (0, 0), "{dropouts} dropouts, {spills} spills");
    let mean = diff / f64::from(w * h);
    assert!(mean < 0.02, "mean coverage differs by {mean:.4}");
}

#[test]
fn a_transformed_layer_looks_the_same_buffered() {
    let r = Rect { x: 60.0, y: 40.0, w: 120.0, h: 40.0 };
    let m = Affine::translate(-120.0, -60.0)
        .then(&Affine::rotate(30.0))
        .then(&Affine::skew(10.0, 0.0))
        .then(&Affine::translate(150.0, 110.0));
    let layer = Layer {
        quads: vec![quad(r, RED, Rect::INFINITE)],
        texts: vec![text("Turn", 20.0, r)],
        transform: Some(m),
        ..Layer::default()
    };
    let Some(direct) = draw(layer.clone(), 300, 220, false) else { return };
    let buffered = draw(layer, 300, 220, true).unwrap();
    let off = direct.pixels.iter().zip(&buffered.pixels).filter(|(a, b)| a.abs_diff(**b) > 3).count();
    assert!(off < 20, "{off} channels differ");
    assert!(direct.pixels.chunks(4).any(|p| p[0] > 200 && p[1] < 60), "it drew");
}
