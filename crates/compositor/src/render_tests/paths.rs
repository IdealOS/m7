//! On the GPU when there is one: paths drawn by the curve renderer match a
//! reference worked out here by sampling each pixel 8 by 8 ways for whether
//! it's inside (by winding, or parity), upright, zoomed and turned.

use std::sync::Arc;

use kurbo::{BezPath, Shape as _};

use crate::paths::*;
use crate::scene::{DrawList, Layer, Paint, PathItem, Rect, Rgba};
use crate::transform::Affine;

const W: u32 = 160;
const H: u32 = 160;

/// A square 120 wide with a square hole wound the other way, so either rule
/// leaves it open.
const HOLE_OPPOSITE: &str = "M20 20 H140 V140 H20 Z M60 60 V100 H100 V60 Z";
/// The same with the hole wound the same way: nonzero fills it.
const HOLE_SAME: &str = "M20 20 H140 V140 H20 Z M60 60 H100 V100 H60 Z";
/// A five-pointed star drawn in one stroke, crossing itself: its middle
/// winds twice.
const STAR: &str = "M80 10 L121 136 L14 58 H146 L39 136 Z";
/// Circles by arcs and a cubic blob, for curves.
const ROUND: &str = "M80 20 A60 60 0 1 1 79.9 20 Z M80 50 C110 50 110 110 80 110 C50 110 50 50 80 50 Z";

struct Case {
    d: &'static str,
    even_odd: bool,
    /// Path units to logical px, and the layer's transform.
    view_box: Option<[f32; 4]>,
    transform: Option<Affine>,
}

fn item(c: &Case) -> PathItem {
    let geometry = Arc::new(parse(c.d, MAX_D).unwrap());
    let rect = Rect { x: 0.0, y: 0.0, w: W as f32, h: H as f32 };
    let (scale, origin) = placement(c.view_box, rect);
    let b = geometry.bounds;
    PathItem {
        node: 1,
        geometry,
        origin,
        scale,
        color: Rgba([255, 255, 255, 255]),
        gradient: None,
        paint: Paint::Fill { even_odd: c.even_odd },
        rect: Rect { x: origin.0 + b.x * scale, y: origin.1 + b.y * scale, w: b.w * scale, h: b.h * scale },
        clip: Rect::INFINITE,
    }
}

/// How much of each pixel is inside, 0 to 1, sampled 8 by 8.
fn reference(c: &Case, p: &PathItem) -> Vec<f32> {
    let path = BezPath::from_svg(c.d).unwrap();
    let back = c.transform.map(|t| t.inverse().unwrap());
    let mut out = Vec::with_capacity((W * H) as usize);
    for y in 0..H {
        for x in 0..W {
            let mut inside = 0;
            for sy in 0..8 {
                for sx in 0..8 {
                    let (lx, ly) = (x as f32 + (sx as f32 + 0.5) / 8.0, y as f32 + (sy as f32 + 0.5) / 8.0);
                    let (lx, ly) = back.map_or((lx, ly), |b| b.apply(lx, ly));
                    let at = kurbo::Point::new(
                        f64::from((lx - p.origin.0) / p.scale),
                        f64::from((ly - p.origin.1) / p.scale),
                    );
                    let w = path.winding(at);
                    if if c.even_odd { w % 2 != 0 } else { w != 0 } {
                        inside += 1;
                    }
                }
            }
            out.push(inside as f32 / 64.0);
        }
    }
    out
}

/// Draw the case white on black, and compare with the reference: give the
/// mean difference, and how many pixels the reference has wholly in or out
/// that the GPU drew more than half wrong.
fn compare(c: &Case) -> Option<(f32, usize)> {
    let p = item(c);
    let list = DrawList {
        layers: vec![Layer {
            key: (1, 0),
            paths: vec![p.clone()],
            transform: c.transform,
            ..Layer::default()
        }],
        ..DrawList::default()
    };
    let Ok(shot) = crate::headless::render(&list, W, H, 1.0) else {
        eprintln!("no GPU adapter: skipped");
        return None;
    };
    let want = reference(c, &p);
    let (mut sum, mut wrong) = (0.0, 0);
    for (i, px) in shot.pixels.chunks(4).enumerate() {
        // White over black, blended in sRGB: the red channel is the coverage.
        let got = f32::from(px[0]) / 255.0;
        sum += (got - want[i]).abs();
        if (want[i] == 1.0 && got < 0.5) || (want[i] == 0.0 && got > 0.5) {
            wrong += 1;
        }
    }
    Some((sum / want.len() as f32, wrong))
}

fn check(name: &str, c: Case) {
    let Some((mean, wrong)) = compare(&c) else { return };
    assert!(mean < 0.01, "{name}: mean difference {mean}");
    assert_eq!(wrong, 0, "{name}: {wrong} pixels wrong");
}

fn upright(d: &'static str, even_odd: bool) -> Case {
    Case { d, even_odd, view_box: None, transform: None }
}

#[test]
fn a_hole_wound_the_other_way_is_open_by_either_rule() {
    check("nonzero", upright(HOLE_OPPOSITE, false));
    check("even-odd", upright(HOLE_OPPOSITE, true));
}

#[test]
fn a_hole_wound_the_same_way_is_open_only_by_even_odd() {
    check("nonzero", upright(HOLE_SAME, false));
    check("even-odd", upright(HOLE_SAME, true));
    // And the two do differ, in the middle.
    let Some(_) = compare(&upright(HOLE_SAME, false)) else { return };
    let middle = |even_odd| {
        reference(&upright(HOLE_SAME, even_odd), &item(&upright(HOLE_SAME, even_odd)))[(80 * W + 80) as usize]
    };
    assert_eq!((middle(false), middle(true)), (1.0, 0.0));
}

#[test]
fn a_star_crossing_itself_fills_its_middle_by_nonzero_and_not_by_even_odd() {
    check("nonzero", upright(STAR, false));
    check("even-odd", upright(STAR, true));
}

#[test]
fn straight_lines_stay_straight_whatever_the_numbers() {
    // Coordinates in hundredths, shown at 0.4 px a unit: float error in
    // lines made curves once turned roots into streaks.
    let small = Case {
        d: "M200 10 L311.68 353.71 L19.31 141.29 L380.69 141.29 L88.32 353.71 Z",
        even_odd: false,
        view_box: Some([0.0, 0.0, 400.0, 400.0]),
        transform: None,
    };
    check("small", small);
    // Far from the origin, shown through a view box there.
    let far = Case {
        d: "M10020 10020 H10140 V10140 H10020 Z M10060 10060 H10100 V10100 H10060 Z",
        even_odd: true,
        view_box: Some([10000.0, 10000.0, 160.0, 160.0]),
        transform: None,
    };
    check("far", far);
}

#[test]
fn curves_stay_true_zoomed_in_and_turned() {
    // A tenth of the round shape, zoomed 10 times through its view box.
    let zoomed =
        |d, even_odd| Case { d, even_odd, view_box: Some([50.0, 20.0, 16.0, 16.0]), transform: None };
    check("zoomed", zoomed(ROUND, false));
    check("star zoomed", zoomed(STAR, true));
    let turned = |d, even_odd| Case {
        d,
        even_odd,
        view_box: None,
        transform: Some(
            Affine::translate(-80.0, -80.0).then(&Affine::rotate(30.0)).then(&Affine::translate(80.0, 80.0)),
        ),
    };
    check("turned", turned(ROUND, true));
    check("star turned", turned(STAR, false));
    check("hole turned", turned(HOLE_SAME, true));
}

/// Draw case `c` filled (or stroked, `width` wide) with CSS gradient
/// `css`, and compare each pixel wholly inside with the gradient worked out
/// here: how far along it the pixel is, in path units across the shape's
/// bounds, blended between its stops as CSS does.
fn check_gradient(name: &str, css: &str, c: Case, width: Option<f32>) {
    use crate::scene::{Geometry as Laid, mix_premultiplied};
    let style = crate::style::Scope::system(Arc::new(crate::style::Sheet::default()), false).root(None);
    let g = style.resolve_gradient(css).unwrap_or_else(|| panic!("{name}: {css}"));
    let mut p = PathItem { color: Rgba::TRANSPARENT, gradient: Some(Arc::new(g.clone())), ..item(&c) };
    if let Some(width) = width {
        p.paint = Paint::Stroke(Arc::new(Stroke { width, ..Stroke::default() }));
        p.rect = p.rect.expand(width * p.scale);
    }
    let b = p.geometry.bounds;
    let list = DrawList {
        layers: vec![Layer {
            key: (1, 0),
            paths: vec![p.clone()],
            transform: c.transform,
            ..Layer::default()
        }],
        ..DrawList::default()
    };
    let Ok(shot) = crate::headless::render(&list, W, H, 1.0) else {
        return eprintln!("no GPU adapter: skipped");
    };
    // The same in white: which pixels are wholly inside.
    let mut white = list.clone();
    white.layers[0].paths[0] = PathItem { color: Rgba([255; 4]), gradient: None, ..p.clone() };
    let mask = crate::headless::render(&white, W, H, 1.0).unwrap();
    let laid = g.geometry(b.w, b.h);
    let stops = g.stops(laid.len());
    let back = c.transform.map(|t| t.inverse().unwrap());
    let mut seen = 0;
    for (i, (px, m)) in shot.pixels.chunks(4).zip(mask.pixels.chunks(4)).enumerate() {
        if m[0] < 255 {
            continue;
        }
        seen += 1;
        let at = ((i as u32 % W) as f32 + 0.5, (i as u32 / W) as f32 + 0.5);
        let (x, y) = back.map_or(at, |t| t.apply(at.0, at.1));
        let (x, y) = ((x - p.origin.0) / p.scale - b.x, (y - p.origin.1) / p.scale - b.y);
        let t = match laid {
            Laid::Line { dir, len } => ((x - b.w / 2.0) * dir[0] + (y - b.h / 2.0) * dir[1]) / len + 0.5,
            Laid::Ellipse { center, radii } => ((x - center[0]) / radii[0]).hypot((y - center[1]) / radii[1]),
            Laid::Conic { .. } => unreachable!("not tested here"),
        };
        let k = stops.iter().rposition(|s| s.at <= t).unwrap_or(0).min(stops.len() - 2);
        let (s, e) = (stops[k], stops[k + 1]);
        let k = ((t - s.at) / (e.at - s.at).max(1e-6)).clamp(0.0, 1.0);
        // Over black: the frame blends in linear light.
        let want = mix_premultiplied(s.color, e.color, k);
        let srgb = |v: f32| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        for ch in 0..3 {
            let want = srgb(want[ch] * want[3]) * 255.0;
            let got = f32::from(px[ch]);
            assert!((got - want).abs() < 4.0, "{name}: pixel {at:?} channel {ch}: {got}, not {want}");
        }
    }
    assert!(seen > 500, "{name}: only {seen} pixels inside");
}

#[test]
fn gradients_fill_and_stroke_a_shape_across_its_bounds_at_any_zoom_and_turn() {
    let turned =
        Affine::translate(-80.0, -80.0).then(&Affine::rotate(30.0)).then(&Affine::translate(80.0, 80.0));
    let zoomed = Some([50.0, 20.0, 40.0, 40.0]);
    for (name, css) in [
        ("down", "linear-gradient(red, blue)"),
        ("three stops, slanted", "linear-gradient(30deg, red, lime 40%, blue)"),
        // Lengths are path units, so they zoom with the shape.
        ("lengths", "linear-gradient(90deg, red 20px, blue 80px)"),
        ("faded", "linear-gradient(to right, white, transparent)"),
        ("ellipse", "radial-gradient(red, blue)"),
        ("circle off centre", "radial-gradient(circle 70px at 30% 40%, white, red 50%, navy)"),
    ] {
        check_gradient(name, css, upright(STAR, false), None);
        let c = Case { view_box: zoomed, ..upright(ROUND, false) };
        check_gradient(&format!("{name}, zoomed"), css, c, None);
        let c = Case { transform: Some(turned), ..upright(HOLE_SAME, true) };
        check_gradient(&format!("{name}, turned"), css, c, None);
        check_gradient(&format!("{name}, stroked"), css, upright(ROUND, false), Some(12.0));
    }
}
