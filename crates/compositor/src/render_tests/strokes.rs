//! On the GPU when there is one: strokes match a reference built here from
//! the stroke's definition (rectangles along each piece, caps at open ends,
//! joins at corners, as convex shapes), sampled 8 by 8 ways a pixel; and
//! zooming doesn't expand a stroke again.

use std::sync::Arc;

use crate::paths::*;
use crate::scene::{DrawList, Layer, Paint, PathItem, Rect, Rgba};
use crate::transform::Affine;
use kurbo::{Cap, Join};

const W: u32 = 160;
const H: u32 = 160;
type P = (f32, f32);

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}
fn add(a: P, b: P) -> P {
    (a.0 + b.0, a.1 + b.1)
}
fn mul(a: P, k: f32) -> P {
    (a.0 * k, a.1 * k)
}
fn len(a: P) -> f32 {
    a.0.hypot(a.1)
}
fn unit(a: P) -> P {
    mul(a, 1.0 / len(a))
}
fn cross(a: P, b: P) -> f32 {
    a.0 * b.1 - a.1 * b.0
}
/// Left of the direction, in y-down screen terms.
fn normal(d: P) -> P {
    (d.1, -d.0)
}

/// Whether `q` is inside convex polygon `poly` (either winding).
fn in_convex(poly: &[P], q: P) -> bool {
    let mut sign = 0.0f32;
    for i in 0..poly.len() {
        let c = cross(sub(poly[(i + 1) % poly.len()], poly[i]), sub(q, poly[i]));
        if c.abs() < 1e-9 {
            continue;
        }
        if sign == 0.0 {
            sign = c.signum();
        } else if c.signum() != sign {
            return false;
        }
    }
    true
}

/// The convex pieces and discs a stroke of `pts` covers.
#[derive(Default)]
struct Shape {
    polys: Vec<Vec<P>>,
    discs: Vec<(P, f32)>,
}

impl Shape {
    fn contains(&self, q: P) -> bool {
        self.polys.iter().any(|p| in_convex(p, q)) || self.discs.iter().any(|&(c, r)| len(sub(q, c)) <= r)
    }

    /// One polyline, open or closed, stroked `w` wide.
    fn add(&mut self, pts: &[P], closed: bool, w: f32, cap: Cap, join: Join, limit: f32) {
        let h = w / 2.0;
        let n = pts.len();
        let segs = if closed { n } else { n - 1 };
        for i in 0..segs {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            let d = unit(sub(b, a));
            let nn = mul(normal(d), h);
            // Square caps reach out past open ends.
            let ext_a = if !closed && i == 0 && cap == Cap::Square { mul(d, -h) } else { (0.0, 0.0) };
            let ext_b = if !closed && i == segs - 1 && cap == Cap::Square { mul(d, h) } else { (0.0, 0.0) };
            let (a, b) = (add(a, ext_a), add(b, ext_b));
            self.polys.push(vec![add(a, nn), add(b, nn), sub(b, nn), sub(a, nn)]);
        }
        if !closed && cap == Cap::Round {
            self.discs.push((pts[0], h));
            self.discs.push((pts[n - 1], h));
        }
        let corners: Vec<usize> = if closed { (0..n).collect() } else { (1..n - 1).collect() };
        for v in corners {
            let (prev, here, next) = (pts[(v + n - 1) % n], pts[v], pts[(v + 1) % n]);
            let (d1, d2) = (unit(sub(here, prev)), unit(sub(next, here)));
            let turn = cross(d1, d2);
            if turn.abs() < 1e-6 {
                continue;
            }
            // The outer side: left of the way along for a right turn (y down).
            let side = if turn > 0.0 { 1.0 } else { -1.0 };
            let (o1, o2) = (add(here, mul(normal(d1), h * side)), add(here, mul(normal(d2), h * side)));
            match join {
                Join::Round => self.discs.push((here, h)),
                Join::Bevel => self.polys.push(vec![here, o1, o2]),
                Join::Miter => {
                    let cos = d1.0 * d2.0 + d1.1 * d2.1;
                    // Miter length over width: 1 / sin(half the angle between the
                    // sides), the sides' directions `acos(cos)` apart.
                    let ratio = 1.0 / ((1.0 + cos) / 2.0).sqrt().max(1e-6);
                    if ratio <= limit {
                        let bis = unit(add(mul(normal(d1), side), mul(normal(d2), side)));
                        let tip = add(here, mul(bis, h * ratio));
                        self.polys.push(vec![here, o1, tip, o2]);
                    } else {
                        self.polys.push(vec![here, o1, o2]);
                    }
                }
            }
        }
    }
}

/// `pts` (open) cut into dashes `on, off, ...` from its start.
fn dashed(pts: &[P], pattern: &[f32]) -> Vec<Vec<P>> {
    let mut out = Vec::new();
    let mut cur: Vec<P> = Vec::new();
    let (mut k, mut left, mut on) = (0usize, pattern[0], true);
    if on {
        cur.push(pts[0]);
    }
    for s in 0..pts.len() - 1 {
        let (mut a, b) = (pts[s], pts[s + 1]);
        let mut seg = len(sub(b, a));
        while seg > 0.0 {
            let step = seg.min(left);
            let d = unit(sub(b, a));
            let at = add(a, mul(d, step));
            if on {
                cur.push(at);
            }
            seg -= step;
            left -= step;
            a = at;
            if left <= 1e-6 {
                if on {
                    out.push(std::mem::take(&mut cur));
                }
                on = !on;
                k = (k + 1) % pattern.len();
                left = pattern[k];
                if on {
                    cur.push(a);
                }
            }
        }
    }
    if on && cur.len() > 1 {
        out.push(cur);
    }
    out
}

fn coverage(shape: &Shape, back: Option<Affine>) -> Vec<f32> {
    let mut out = Vec::with_capacity((W * H) as usize);
    for y in 0..H {
        for x in 0..W {
            let mut inside = 0;
            for sy in 0..8 {
                for sx in 0..8 {
                    let q = (x as f32 + (sx as f32 + 0.5) / 8.0, y as f32 + (sy as f32 + 0.5) / 8.0);
                    let q = back.map_or(q, |b| b.apply(q.0, q.1));
                    inside += usize::from(shape.contains(q));
                }
            }
            out.push(inside as f32 / 64.0);
        }
    }
    out
}

fn data(pts: &[P], closed: bool) -> String {
    let mut d: String = pts
        .iter()
        .enumerate()
        .map(|(i, p)| format!("{}{} {} ", if i == 0 { "M" } else { "L" }, p.0, p.1))
        .collect();
    if closed {
        d.push('Z');
    }
    d
}

fn render(d: &str, style: Stroke, transform: Option<Affine>) -> Option<Vec<f32>> {
    let geometry = Arc::new(parse(d, MAX_D).unwrap());
    let b = geometry.bounds;
    let reach = style.reach();
    let item = PathItem {
        node: 1,
        geometry,
        origin: (0.0, 0.0),
        scale: 1.0,
        color: Rgba([255, 255, 255, 255]),
        gradient: None,
        paint: Paint::Stroke(Arc::new(style)),
        rect: Rect {
            x: b.x - reach - 2.0,
            y: b.y - reach - 2.0,
            w: b.w + reach * 2.0 + 4.0,
            h: b.h + reach * 2.0 + 4.0,
        },
        clip: Rect::INFINITE,
    };
    let list = DrawList {
        layers: vec![Layer { key: (1, 0), paths: vec![item], transform, ..Layer::default() }],
        ..DrawList::default()
    };
    let Ok(shot) = crate::headless::render(&list, W, H, 1.0) else {
        eprintln!("no GPU adapter: skipped");
        return None;
    };
    Some(shot.pixels.chunks(4).map(|p| f32::from(p[0]) / 255.0).collect())
}

fn check(name: &str, got: &[f32], want: &[f32]) {
    let mean = got.iter().zip(want).map(|(g, w)| (g - w).abs()).sum::<f32>() / want.len() as f32;
    let wrong =
        got.iter().zip(want).filter(|&(&g, &w)| (w == 1.0 && g < 0.5) || (w == 0.0 && g > 0.5)).count();
    assert!(mean < 0.01, "{name}: mean difference {mean}");
    assert_eq!(wrong, 0, "{name}: {wrong} pixels wrong");
}

const ZIGZAG: [P; 4] = [(25.0, 120.0), (60.0, 40.0), (100.0, 120.0), (135.0, 40.0)];

#[test]
fn every_cap_and_join_matches_its_definition() {
    for cap in [Cap::Butt, Cap::Round, Cap::Square] {
        for (join, limit) in [(Join::Miter, 4.0), (Join::Miter, 2.0), (Join::Round, 4.0), (Join::Bevel, 4.0)]
        {
            let style = Stroke { width: 14.0, cap, join, miter_limit: limit, ..Stroke::default() };
            let Some(got) = render(&data(&ZIGZAG, false), style, None) else { return };
            let mut want = Shape::default();
            want.add(&ZIGZAG, false, 14.0, cap, join, limit);
            check(&format!("{cap:?} {join:?} {limit}"), &got, &coverage(&want, None));
        }
    }
}

#[test]
fn a_closed_path_joins_where_it_closes_and_has_no_caps() {
    let square = [(40.0, 40.0), (120.0, 40.0), (120.0, 120.0), (40.0, 120.0)];
    for join in [Join::Miter, Join::Round, Join::Bevel] {
        let style = Stroke { width: 12.0, cap: Cap::Round, join, ..Stroke::default() };
        let Some(got) = render(&data(&square, true), style, None) else { return };
        let mut want = Shape::default();
        want.add(&square, true, 12.0, Cap::Round, join, 4.0);
        check(&format!("closed {join:?}"), &got, &coverage(&want, None));
    }
}

#[test]
fn dashes_are_cut_along_the_path_each_with_its_caps() {
    let bend = [(20.0, 40.0), (130.0, 40.0), (130.0, 140.0)];
    for cap in [Cap::Butt, Cap::Round] {
        let pattern = [24.0, 10.0, 6.0, 10.0];
        let style =
            Stroke { width: 8.0, cap, join: Join::Miter, dash: pattern.to_vec(), ..Stroke::default() };
        let Some(got) = render(&data(&bend, false), style, None) else { return };
        let mut want = Shape::default();
        for piece in dashed(&bend, &pattern) {
            want.add(&piece, false, 8.0, cap, Join::Miter, 4.0);
        }
        check(&format!("dashed {cap:?}"), &got, &coverage(&want, None));
    }
    // An odd list goes round twice, and a bad one is solid.
    assert_eq!(Stroke::pattern(&[3.0]), vec![3.0, 3.0]);
    assert!(Stroke::pattern(&[3.0, -1.0]).is_empty() && Stroke::pattern(&[0.0, 0.0]).is_empty());
}

#[test]
fn a_stroke_turned_matches_and_zooming_never_expands_it_again() {
    let style = || Stroke { width: 10.0, cap: Cap::Round, join: Join::Round, ..Stroke::default() };
    let d = data(&ZIGZAG, false);
    let about = |deg: f32, k: f32| {
        Affine::translate(-80.0, -80.0)
            .then(&Affine::scale(k, k))
            .then(&Affine::rotate(deg))
            .then(&Affine::translate(80.0, 80.0))
    };
    let Some(_) = render(&d, style(), None) else { return };
    let before = expansions();
    for (deg, k) in [(30.0, 1.0), (0.0, 0.5), (-20.0, 0.8), (90.0, 1.1)] {
        let t = about(deg, k);
        let got = render(&d, style(), Some(t)).unwrap();
        let mut want = Shape::default();
        want.add(&ZIGZAG, false, 10.0, Cap::Round, Join::Round, 4.0);
        check(&format!("turned {deg} at {k}"), &got, &coverage(&want, t.inverse()));
    }
    assert_eq!(expansions(), before, "expanded once, drawn through every transform");
}

#[test]
fn a_hairline_stays_a_device_pixel_wide_zoomed_and_expands_only_per_quarter_octave() {
    let style = || Stroke { width: 0.0, ..Stroke::default() };
    // A horizontal line; each column's coverage adds up to its width.
    let d = "M10 80 H150";
    let width_at = |k: f32| {
        let t =
            Affine::translate(-80.0, -80.0).then(&Affine::scale(k, k)).then(&Affine::translate(80.0, 80.0));
        let got = render(d, style(), Some(t))?;
        // Edge pixels blend in linear light: undo sRGB to add up coverage.
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        Some((0..H).map(|y| linear(got[(y * W + 80) as usize])).sum::<f32>())
    };
    let Some(one) = width_at(1.0) else { return };
    assert!((one - 1.0).abs() < 0.1, "{one}");
    let before = expansions();
    for k in [1.04, 1.07, 0.93] {
        let w = width_at(k).unwrap();
        assert!((w - 1.0).abs() < 0.15, "at {k}: {w}");
    }
    assert_eq!(expansions(), before, "small zoom steps reuse the expansion");
    for k in [4.0, 0.5] {
        let w = width_at(k).unwrap();
        assert!((w - 1.0).abs() < 0.15, "at {k}: {w}");
    }
    assert_eq!(hairline(1.0), 1.0);
    assert!((hairline(4.0) - 0.25).abs() < 1e-6 && (hairline(1.04) - 1.0).abs() < 1e-6);
}
