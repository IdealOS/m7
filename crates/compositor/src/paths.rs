//! Path nodes' geometry: SVG path data turned into the curve renderer's
//! outlines (see `curves.rs`), checked against limits and cached.
//!
//! A `path` node gives its geometry as SVG path data, inline in `d` or in a
//! blob named by `blob` (its SHA-256), for artwork too big to send with every
//! update. Either way it's parsed here, inside the compositor, so it's held to
//! limits: [`MAX_D`] bytes inline, [`MAX_BLOB`] in a blob, and [`MAX_CURVES`]
//! quadratic curves once cubics and arcs are split. What breaks one is refused
//! with an error the app hears, and draws nothing.
//!
//! Lines become quadratic curves, cubics are split into quadratics to within
//! [`TOLERANCE`] path units, and arcs become cubics first (kurbo does both). Every
//! subpath is closed, as filling closes them. The y axis flips: path data runs
//! down the screen, the curve renderer's outlines up, as fonts' do.
//!
//! Parsed geometry is kept by a hash of its data, so a path drawn every frame is
//! parsed once, and the renderer keeps its outline on the GPU by the same key.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use kurbo::{BezPath, PathEl, Shape};

use crate::curves::Outline;
use crate::scene::Rect;

/// Most bytes of path data a `d` prop takes.
pub const MAX_D: usize = 256 * 1024;
/// Most bytes of path data a blob holds.
pub const MAX_BLOB: usize = 4 * 1024 * 1024;
/// Most quadratic curves a path becomes.
pub const MAX_CURVES: usize = 50_000;
/// How far a quadratic piece of a cubic may stray from it, in path units: a
/// hundredth of a logical pixel at zoom 1, still under a pixel zoomed 32 times.
pub const TOLERANCE: f64 = 0.01;
/// Bands each way, at most, for a path: big artwork has many curves, and more
/// bands keep the curves each pixel looks at few.
const MAX_BANDS: usize = 64;
/// Most parsed paths kept; past it, all are let go and parsed again as drawn.
const KEEP: usize = 4096;

/// A path's geometry, parsed.
#[derive(Debug)]
pub struct Geometry {
    /// What the renderer keeps its outline by.
    pub key: u64,
    /// `None` for a path that encloses nothing.
    pub outline: Option<Arc<Outline>>,
    /// Its box in path units, y down.
    pub bounds: Rect,
    /// The outline's units: path units per outline unit, and the path point at
    /// the outline's (0, 0). Outlines are made about a unit across, as glyphs'
    /// are, so the shader's float maths keeps its precision for any path's
    /// numbers (a straight line's curve stays straight).
    pub unit: f32,
    pub at: (f32, f32),
}

/// Parse SVG path data, held to [`MAX_CURVES`] (and `max_bytes` of data).
pub fn parse(d: &str, max_bytes: usize) -> Result<Geometry, String> {
    if d.len() > max_bytes {
        return Err(format!("path data is {} bytes; at most {max_bytes}", d.len()));
    }
    let path = BezPath::from_svg(d).map_err(|e| format!("bad path data: {e}"))?;
    let b = path.bounding_box();
    let unit = b.width().max(b.height());
    let unit = if unit.is_finite() && unit > 0.0 { unit } else { 1.0 };
    let mut curves: Vec<[f32; 6]> = Vec::new();
    // About a unit across from its corner, y flipped, as the outline wants it.
    let p = |v: kurbo::Point| [((v.x - b.x0) / unit) as f32, (-(v.y - b.y0) / unit) as f32];
    let line = |curves: &mut Vec<[f32; 6]>, a: [f32; 2], b: [f32; 2]| {
        if a != b {
            curves.push([a[0], a[1], (a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, b[0], b[1]]);
        }
    };
    let (mut start, mut at) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(v) => {
                line(&mut curves, p(at), p(start));
                (start, at) = (v, v);
            }
            PathEl::LineTo(v) => {
                line(&mut curves, p(at), p(v));
                at = v;
            }
            PathEl::QuadTo(c, v) => {
                curves.push([p(at)[0], p(at)[1], p(c)[0], p(c)[1], p(v)[0], p(v)[1]]);
                at = v;
            }
            PathEl::CurveTo(c1, c2, v) => {
                for (_, _, q) in kurbo::CubicBez::new(at, c1, c2, v).to_quads(TOLERANCE) {
                    curves.push([p(q.p0)[0], p(q.p0)[1], p(q.p1)[0], p(q.p1)[1], p(q.p2)[0], p(q.p2)[1]]);
                    if curves.len() > MAX_CURVES {
                        break;
                    }
                }
                at = v;
            }
            PathEl::ClosePath => {
                line(&mut curves, p(at), p(start));
                at = start;
            }
        }
        if curves.len() > MAX_CURVES {
            return Err(format!("path has more than {MAX_CURVES} curves"));
        }
    }
    line(&mut curves, p(at), p(start));
    if curves.iter().flatten().any(|v| !v.is_finite()) {
        return Err("path data has a coordinate out of range".into());
    }
    let bounds = Rect { x: b.x0 as f32, y: b.y0 as f32, w: b.width() as f32, h: b.height() as f32 };
    if !(bounds.x.is_finite() && bounds.y.is_finite() && bounds.w.is_finite() && bounds.h.is_finite()) {
        return Err("path data has a coordinate out of range".into());
    }
    let outline = crate::curves::from_curves(curves, MAX_BANDS).map(Arc::new);
    Ok(Geometry { key: hash(d), outline, bounds, unit: unit as f32, at: (bounds.x, bounds.y) })
}

fn hash(d: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    d.hash(&mut h);
    h.finish()
}

thread_local! {
    /// Parsed paths by their data's hash, and blobs' by their SHA-256.
    static CACHE: RefCell<HashMap<u64, Result<Arc<Geometry>, String>>> = RefCell::new(HashMap::new());
    static BLOBS: RefCell<HashMap<String, Result<Arc<Geometry>, String>>> = RefCell::new(HashMap::new());
}

/// Inline path data `d`, parsed (once while it's kept).
pub fn inline(d: &str) -> Result<Arc<Geometry>, String> {
    let key = hash(d);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(found) = c.get(&key) {
            return found.clone();
        }
        if c.len() >= KEEP {
            c.clear();
        }
        let parsed = parse(d, MAX_D).map(Arc::new);
        c.insert(key, parsed.clone());
        parsed
    })
}

/// Blob `sha`'s path data arrived: parse and keep it, and say whether it's good.
pub fn blob_arrived(sha: &str, bytes: &[u8]) -> Result<(), String> {
    let parsed = if bytes.len() > MAX_BLOB {
        Err(format!("path blob is {} bytes; at most {MAX_BLOB}", bytes.len()))
    } else {
        std::str::from_utf8(bytes)
            .map_err(|_| "path blob isn't UTF-8 path data".to_owned())
            .and_then(|d| parse(d, MAX_BLOB))
    }
    .map(Arc::new);
    let result = parsed.as_ref().map(|_| ()).map_err(Clone::clone);
    BLOBS.with(|b| {
        let mut b = b.borrow_mut();
        if b.len() >= KEEP {
            b.clear();
        }
        b.insert(sha.to_owned(), parsed);
    });
    result
}

/// Blob `sha`'s geometry, if it's arrived and parsed.
pub fn blob(sha: &str) -> Option<Arc<Geometry>> {
    BLOBS.with(|b| b.borrow().get(sha).and_then(|r| r.as_ref().ok().cloned()))
}

/// Why blob `sha`'s path data was refused, if it was.
pub fn blob_error(sha: &str) -> Option<String> {
    BLOBS.with(|b| b.borrow().get(sha).and_then(|r| r.as_ref().err().cloned()))
}

/// Whether blob `sha` has arrived (parsed or refused).
pub fn has_blob(sha: &str) -> bool {
    BLOBS.with(|b| b.borrow().contains_key(sha))
}

/// Where a path in a `view_box` of `[x, y, w, h]` path units lands in `rect`:
/// scaled to fit, keeping its shape, and centred (SVG's default). Gives the
/// logical px per path unit and where path (0, 0) goes. Without one, a path
/// unit is a logical px from the rect's corner.
pub fn placement(view_box: Option<[f32; 4]>, rect: Rect) -> (f32, (f32, f32)) {
    match view_box.filter(|v| v[2] > 0.0 && v[3] > 0.0) {
        Some([x, y, w, h]) => {
            let s = (rect.w / w).min(rect.h / h);
            let (ox, oy) = (rect.x + (rect.w - w * s) / 2.0, rect.y + (rect.h - h * s) / 2.0);
            (s, (ox - x * s, oy - y * s))
        }
        None => (1.0, (rect.x, rect.y)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_data_becomes_closed_quadratic_curves_y_up() {
        let g = parse("M0 0 H10 V10 H0", MAX_D).unwrap();
        let o = g.outline.unwrap();
        // Four sides, the last closing it though the data didn't.
        assert_eq!(o.curves.len(), 4);
        // A unit across from its corner, y up.
        assert_eq!(o.bbox, [0.0, -1.0, 1.0, 0.0]);
        assert_eq!((g.unit, g.at), (10.0, (0.0, 0.0)));
        assert_eq!(g.bounds, Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0 });
        let first = o.curves[0];
        let last = o.curves[3];
        assert_eq!([last[4], last[5]], [first[0], first[1]], "closed");
    }

    #[test]
    fn cubics_and_arcs_split_finely_enough_and_everything_relative_works() {
        let g = parse("m10 10 c0 -20 40 -20 40 0 a20 20 0 0 1 -40 0 z", MAX_D).unwrap();
        let o = g.outline.unwrap();
        assert!(o.curves.len() > 4, "{} curves", o.curves.len());
        // Every quadratic piece of the cubic's arch stays near it: none rises above
        // the cubic's top (y = 10 - 15 = -5 down, 5 up).
        let top = o.curves.iter().flat_map(|c| [c[1], c[5]]).fold(f32::MIN, f32::max);
        let top = g.at.1 - top * g.unit;
        assert!((top + 5.0).abs() < 0.05, "{top}");
    }

    #[test]
    fn bad_or_oversized_path_data_is_refused_with_why() {
        assert!(parse("M0 0 L10 Q", MAX_D).unwrap_err().contains("bad path data"));
        assert!(parse("M0 0 L1 1", 4).unwrap_err().contains("at most 4"));
        let many: String = (0..MAX_CURVES + 10).map(|i| format!("L{i} {}", i % 2)).collect();
        assert!(parse(&format!("M0 0 {many}"), usize::MAX).unwrap_err().contains("more than"));
        assert!(blob_arrived("x", &[0xff, 0xfe]).unwrap_err().contains("UTF-8"));
        assert!(has_blob("x") && blob("x").is_none());
    }

    #[test]
    fn a_line_alone_encloses_nothing() {
        let g = parse("M0 0 L10 10", MAX_D).unwrap();
        // There and back: two curves, no area, but harmless to draw.
        assert!(g.outline.is_some());
        assert!(parse("", MAX_D).unwrap().outline.is_none());
    }

    #[test]
    fn a_view_box_fits_and_centres() {
        let rect = Rect { x: 10.0, y: 20.0, w: 200.0, h: 100.0 };
        // 24 square into 200 by 100: 100 / 24 a unit, centred across.
        let (s, (ox, oy)) = placement(Some([0.0, 0.0, 24.0, 24.0]), rect);
        assert!((s - 100.0 / 24.0).abs() < 1e-5);
        assert_eq!((ox, oy), (60.0, 20.0));
        assert_eq!(placement(None, rect), (1.0, (10.0, 20.0)));
    }
}

/// On the GPU when there is one: paths drawn by the curve renderer match a
/// reference worked out here by sampling each pixel 8 by 8 ways for whether
/// it's inside (by winding, or parity), upright, zoomed and turned.
#[cfg(test)]
mod gpu_tests {
    use super::*;
    use crate::scene::{DrawList, Layer, PathItem, Rgba};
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
            even_odd: c.even_odd,
            rect: Rect {
                x: origin.0 + b.x * scale,
                y: origin.1 + b.y * scale,
                w: b.w * scale,
                h: b.h * scale,
            },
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
                        let (lx, ly) =
                            (x as f32 + (sx as f32 + 0.5) / 8.0, y as f32 + (sy as f32 + 0.5) / 8.0);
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
            reference(&upright(HOLE_SAME, even_odd), &item(&upright(HOLE_SAME, even_odd)))
                [(80 * W + 80) as usize]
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
                Affine::translate(-80.0, -80.0)
                    .then(&Affine::rotate(30.0))
                    .then(&Affine::translate(80.0, 80.0)),
            ),
        };
        check("turned", turned(ROUND, true));
        check("star turned", turned(STAR, false));
        check("hole turned", turned(HOLE_SAME, true));
    }
}
