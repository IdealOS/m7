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

use crate::outlines::Outline;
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
    /// The path as given (path units, y down, subpaths left open): what
    /// strokes are expanded from.
    pub path: BezPath,
}

impl Geometry {
    /// Whether filling it, by even-odd or nonzero, covers path point (`x`, `y`).
    pub fn covers(&self, x: f32, y: f32, even_odd: bool) -> bool {
        if !self.bounds.expand(1e-3).contains(x, y) {
            return false;
        }
        // Every subpath closes, as filling closes them.
        let mut closed = BezPath::new();
        for el in self.path.elements() {
            if matches!(el, PathEl::MoveTo(_)) && !closed.elements().is_empty() {
                closed.close_path();
            }
            closed.push(*el);
        }
        if !closed.elements().is_empty() {
            closed.close_path();
        }
        let winding = closed.winding(kurbo::Point::new(x.into(), y.into()));
        if even_odd { winding % 2 != 0 } else { winding != 0 }
    }

    /// Whether path point (`x`, `y`) is within `reach` of the path itself.
    pub fn within(&self, x: f32, y: f32, reach: f32) -> bool {
        use kurbo::ParamCurveNearest;
        let at = kurbo::Point::new(x.into(), y.into());
        let reach2 = f64::from(reach).powi(2);
        self.bounds.expand(reach).contains(x, y)
            && self.path.segments().any(|s| s.nearest(at, 1e-3).distance_sq <= reach2)
    }
}

/// Parse SVG path data, held to [`MAX_CURVES`] (and `max_bytes` of data).
pub fn parse(d: &str, max_bytes: usize) -> Result<Geometry, String> {
    if d.len() > max_bytes {
        return Err(format!("path data is {} bytes; at most {max_bytes}", d.len()));
    }
    let path = BezPath::from_svg(d).map_err(|e| format!("bad path data: {e}"))?;
    filled(path, hash(d))
}

/// `path`'s outline for filling (every subpath closed), kept by `key`.
fn filled(path: BezPath, key: u64) -> Result<Geometry, String> {
    let b = path.bounding_box();
    let unit = b.width().max(b.height());
    let unit = if unit.is_finite() && unit > 0.0 { unit } else { 1.0 };
    // About a unit across from its corner, y flipped, as the outline wants it.
    let curves = quads(&path, TOLERANCE, |v| [((v.x - b.x0) / unit) as f32, (-(v.y - b.y0) / unit) as f32])?;
    let bounds = Rect { x: b.x0 as f32, y: b.y0 as f32, w: b.width() as f32, h: b.height() as f32 };
    if !(bounds.x.is_finite() && bounds.y.is_finite() && bounds.w.is_finite() && bounds.h.is_finite()) {
        return Err("path data has a coordinate out of range".into());
    }
    let outline = crate::outlines::from_curves(curves, MAX_BANDS).map(Arc::new);
    Ok(Geometry { key, outline, bounds, unit: unit as f32, at: (bounds.x, bounds.y), path })
}

/// `path` as quadratic curves, every subpath closed, each point placed by `p`:
/// lines as curves, cubics split to within `tolerance` (in `path`'s units). At
/// most [`MAX_CURVES`].
pub fn quads(
    path: &BezPath,
    tolerance: f64,
    p: impl Fn(kurbo::Point) -> [f32; 2],
) -> Result<Vec<[f32; 6]>, String> {
    let mut curves: Vec<[f32; 6]> = Vec::new();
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
                for (_, _, q) in kurbo::CubicBez::new(at, c1, c2, v).to_quads(tolerance) {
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
    Ok(curves)
}

/// `path` stroked `width` wide in `style`, as a path to fill (nonzero), at
/// `tolerance`. Dashes past [`MAX_DASH_COUNT`] are left out: drawn solid.
pub fn stroke_path(path: &BezPath, style: &Stroke, width: f64, tolerance: f64) -> BezPath {
    let mut dash: Vec<f64> = style.dash.iter().map(|&d| f64::from(d)).collect();
    if !dash.is_empty() {
        let length: f64 = path.segments().map(|s| kurbo::ParamCurveArclen::arclen(&s, tolerance)).sum();
        if length / dash.iter().sum::<f64>() > MAX_DASH_COUNT {
            log::warn!("a stroke's dashes would be more than {MAX_DASH_COUNT}: drawn solid");
            dash.clear();
        }
    }
    let kstyle = kurbo::Stroke::new(width)
        .with_caps(style.cap)
        .with_join(style.join)
        .with_miter_limit(f64::from(style.miter_limit.max(1.0)))
        .with_dashes(f64::from(style.dash_offset), dash);
    kurbo::stroke(path.iter(), &kstyle, &kurbo::StrokeOpts::default(), tolerance)
}

/// `path` grown `by` all round, as a path to fill (nonzero): its shape and a
/// stroke `by * 2` wide with round joins along it, so it reaches `by` out and
/// keeps its corners round. Filled by `even_odd` or nonzero, as the path is. A
/// hole narrower than `by * 2` fills in.
pub fn spread_path(path: &BezPath, even_odd: bool, by: f64, tolerance: f64) -> BezPath {
    let mut shape = wound_out(path, even_odd);
    if by > 0.0 {
        let round = Stroke { join: kurbo::Join::Round, cap: kurbo::Cap::Round, ..Stroke::default() };
        shape.extend(stroke_path(&shape, &round, by * 2.0, tolerance));
    }
    shape
}

/// Most subpaths [`wound_out`] looks at one by one; past it, the whole path
/// is wound by its biggest.
const MAX_WOUND: usize = 256;

/// `path`'s subpaths, closed and wound so that what it fills winds +1 (or
/// more) and its holes 0: then a stroke along it, which kurbo always winds +1,
/// adds to its fill and never cancels it. A shape on its own winds +1, and
/// what's inside it keeps its winding relative to it; by even-odd, nested
/// shapes take turns, +1 then -1.
fn wound_out(path: &BezPath, even_odd: bool) -> BezPath {
    let mut subpaths: Vec<BezPath> = Vec::new();
    for el in path.elements() {
        if matches!(el, PathEl::MoveTo(_)) || subpaths.is_empty() {
            if let Some(last) = subpaths.last_mut() {
                last.close_path();
            }
            subpaths.push(BezPath::new());
        }
        if !matches!(el, PathEl::ClosePath) {
            subpaths.last_mut().expect("pushed").push(*el);
        }
    }
    if let Some(last) = subpaths.last_mut() {
        last.close_path();
    }
    let areas: Vec<f64> = subpaths.iter().map(Shape::area).collect();
    let flips: Vec<bool> = if subpaths.len() > MAX_WOUND {
        let biggest = areas.iter().copied().fold(0.0, |a: f64, b| if b.abs() > a.abs() { b } else { a });
        vec![biggest < 0.0; subpaths.len()]
    } else {
        // Which others each is inside, by a point on it.
        let start = |p: &BezPath| match p.elements().first() {
            Some(PathEl::MoveTo(v)) => *v,
            _ => kurbo::Point::ZERO,
        };
        let inside: Vec<Vec<usize>> = subpaths
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let at = start(a);
                (0..subpaths.len())
                    .filter(|&j| j != i && areas[j].abs() > areas[i].abs() && subpaths[j].winding(at) != 0)
                    .collect()
            })
            .collect();
        (0..subpaths.len())
            .map(|i| {
                if even_odd {
                    // Even depth winds +1, odd -1.
                    (areas[i] < 0.0) == inside[i].len().is_multiple_of(2)
                } else {
                    // As the outermost shape round it is flipped.
                    let top = inside[i].iter().copied().find(|&j| inside[j].is_empty()).unwrap_or(i);
                    areas[top] < 0.0
                }
            })
            .collect()
    };
    let mut out = BezPath::new();
    for (p, flip) in subpaths.iter().zip(flips) {
        let p = if flip { p.reverse_subpaths() } else { p.clone() };
        out.extend(p.iter());
    }
    out
}

/// `g` grown `by` path units all round (see [`spread_path`]), as an outline
/// to fill: kept, as strokes are. `g` itself when `by` is 0.
pub fn spread(g: &Arc<Geometry>, even_odd: bool, by: f32) -> Option<Arc<Geometry>> {
    if by == 0.0 {
        return Some(g.clone());
    }
    let key = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("spread", g.key, even_odd, by.to_bits()).hash(&mut h);
        h.finish()
    };
    let mut cache = STROKED.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(found) = cache.get(&key) {
        return found.clone();
    }
    if cache.len() >= KEEP {
        cache.clear();
    }
    EXPANDED.with(|n| n.set(n.get() + 1));
    let made = if by.is_finite() && by > 0.0 {
        let tolerance = TOLERANCE.min(f64::from(by) * 0.05).max(1e-6);
        match filled(spread_path(&g.path, even_odd, f64::from(by), tolerance), key) {
            Ok(made) => made.outline.is_some().then(|| Arc::new(made)),
            Err(e) => {
                log::warn!("an outline couldn't be drawn: {e}");
                None
            }
        }
    } else {
        None
    };
    cache.insert(key, made.clone());
    made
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

/// How a path is stroked: its `stroke_*` props.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    /// Path units; 0 for a hairline, a device pixel wide at any zoom.
    pub width: f32,
    pub cap: kurbo::Cap,
    pub join: kurbo::Join,
    pub miter_limit: f32,
    /// On and off lengths, path units; empty for a solid line.
    pub dash: Vec<f32>,
    pub dash_offset: f32,
}

impl Default for Stroke {
    fn default() -> Self {
        Stroke {
            width: 1.0,
            cap: kurbo::Cap::Butt,
            join: kurbo::Join::Miter,
            miter_limit: 4.0,
            dash: Vec::new(),
            dash_offset: 0.0,
        }
    }
}

/// Most numbers in a dash pattern.
pub const MAX_DASHES: usize = 16;
/// Most dashes a stroke is cut into; past it, it's drawn solid.
pub const MAX_DASH_COUNT: f64 = 20_000.0;

impl Stroke {
    /// A dash pattern as SVG reads one: an odd list goes round twice; one with a
    /// negative or non-finite number, or adding up to nothing, is solid.
    pub fn pattern(list: &[f32]) -> Vec<f32> {
        let bad = list.iter().any(|v| !v.is_finite() || *v < 0.0) || list.iter().sum::<f32>() <= 0.0;
        if bad || list.len() > MAX_DASHES {
            return Vec::new();
        }
        if list.len() % 2 == 1 { list.iter().chain(list).copied().collect() } else { list.to_vec() }
    }

    /// How far it reaches past the path, at most, in path units: half its width,
    /// more at a miter or a square cap's corner.
    pub fn reach(&self) -> f32 {
        let corner = match self.join {
            kurbo::Join::Miter => self.miter_limit.max(1.0),
            _ => 1.0,
        };
        let cap = if self.cap == kurbo::Cap::Square { std::f32::consts::SQRT_2 } else { 1.0 };
        self.width / 2.0 * corner.max(cap)
    }

    /// What `path` stroked `width` wide in this style is kept by.
    pub fn key(&self, path: u64, width: f32) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (path, width.to_bits(), self.miter_limit.to_bits(), self.dash_offset.to_bits()).hash(&mut h);
        (self.cap as u8, self.join as u8).hash(&mut h);
        self.dash.iter().for_each(|d| d.to_bits().hash(&mut h));
        h.finish()
    }
}

/// The width a hairline is expanded at, in path units, drawn at `px` device
/// pixels a path unit: a device pixel, give or take 9%, so it's expanded again
/// only when the zoom crosses a quarter of an octave, not at every step.
pub fn hairline(px: f32) -> f32 {
    let step = (px.max(1e-6).log2() * 4.0).round();
    (2f32).powf(-step / 4.0)
}

static STROKED: std::sync::Mutex<Option<HashMap<u64, Option<Arc<Geometry>>>>> = std::sync::Mutex::new(None);
thread_local! {
    /// Strokes this thread has expanded.
    static EXPANDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `g` stroked `width` path units wide in `style`, as an outline to fill: kept
/// by the path and the style, so it's expanded once however it's moved or
/// zoomed. `None` if it draws nothing, or would be too big.
pub fn stroked(g: &Geometry, style: &Stroke, width: f32) -> Option<Arc<Geometry>> {
    let key = style.key(g.key, width);
    let mut cache = STROKED.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(found) = cache.get(&key) {
        return found.clone();
    }
    if cache.len() >= KEEP {
        cache.clear();
    }
    EXPANDED.with(|n| n.set(n.get() + 1));
    let made = expand(g, style, width, key);
    cache.insert(key, made.clone());
    made
}

/// How many strokes this thread has expanded (for tests: zooming shouldn't).
pub fn expansions() -> usize {
    EXPANDED.with(std::cell::Cell::get)
}

fn expand(g: &Geometry, style: &Stroke, width: f32, key: u64) -> Option<Arc<Geometry>> {
    if !(width.is_finite() && width > 0.0) {
        return None;
    }
    let w = f64::from(width);
    // Finer than the curve splitting for thin lines, so a hairline stays even.
    let tolerance = TOLERANCE.min(w * 0.05).max(1e-6);
    match filled(stroke_path(&g.path, style, w, tolerance), key) {
        Ok(made) => made.outline.is_some().then(|| Arc::new(made)),
        Err(e) => {
            log::warn!("a stroke couldn't be drawn: {e}");
            None
        }
    }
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
    fn a_point_is_in_a_fill_by_its_rule_and_on_a_stroke_by_its_distance() {
        // A square with a square in it wound the same way, neither closed.
        let g = parse("M0 0 H100 V100 H0 M30 30 H70 V70 H30", MAX_D).unwrap();
        assert!(g.covers(10.0, 50.0, false) && g.covers(10.0, 50.0, true));
        assert!(g.covers(50.0, 50.0, false) && !g.covers(50.0, 50.0, true), "a hole by even-odd only");
        assert!(!g.covers(110.0, 50.0, false));
        // A circle's corner is in its box, not in it.
        let c = parse("M0 50 A50 50 0 1 1 100 50 A50 50 0 1 1 0 50 Z", MAX_D).unwrap();
        assert!(c.covers(50.0, 1.0, false) && !c.covers(5.0, 5.0, false));
        assert!(c.within(50.0, 2.0, 3.0) && !c.within(50.0, 50.0, 3.0));
        assert!(c.within(-2.0, 50.0, 3.0), "from outside too");
        // An open line isn't closed for its stroke.
        assert!(!g.within(0.0, 50.0, 5.0));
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

    /// Whether `p` filled nonzero covers `(x, y)`.
    fn covers(p: &BezPath, x: f64, y: f64) -> bool {
        p.winding(kurbo::Point::new(x, y)) != 0
    }

    #[test]
    fn a_shape_grows_round_by_its_spread_whichever_way_it_winds() {
        for d in ["M0 0 H100 V100 H0 Z", "M0 0 V100 H100 V0 Z"] {
            let p = spread_path(&BezPath::from_svg(d).unwrap(), false, 10.0, 0.01);
            for (x, y) in [(50.0, 50.0), (5.0, 50.0), (-9.0, 50.0), (50.0, 109.0), (-6.0, -6.0)] {
                assert!(covers(&p, x, y), "{d}: ({x}, {y}) in");
            }
            // Round corners: a corner's diagonal reaches 10 out, not 14.
            for (x, y) in [(-11.0, 50.0), (-8.0, -8.0), (111.0, 111.0)] {
                assert!(!covers(&p, x, y), "{d}: ({x}, {y}) out");
            }
        }
    }

    #[test]
    fn a_hole_shrinks_by_the_spread_and_fills_in_once_it_is_narrower() {
        // A square with a hole 40 across, wound the other way.
        let d = "M0 0 H100 V100 H0 Z M30 30 V70 H70 V30 Z";
        let path = BezPath::from_svg(d).unwrap();
        let p = spread_path(&path, false, 10.0, 0.01);
        assert!(covers(&p, 35.0, 50.0) && !covers(&p, 50.0, 50.0), "shrunk by 10 each side");
        assert!(covers(&spread_path(&path, false, 25.0, 0.01), 50.0, 50.0), "filled in");
        // Wound the same way it's a hole only by even-odd, and grows round as one.
        let same = BezPath::from_svg("M0 0 H100 V100 H0 Z M30 30 H70 V70 H30 Z").unwrap();
        let p = spread_path(&same, true, 10.0, 0.01);
        assert!(covers(&p, 35.0, 50.0) && !covers(&p, 50.0, 50.0), "by even-odd");
        assert!(covers(&spread_path(&same, false, 10.0, 0.01), 50.0, 50.0), "by nonzero, filled");
        // Two shapes side by side wound opposite ways both grow.
        let two = BezPath::from_svg("M0 0 H40 V40 H0 Z M60 0 V40 H100 V0 Z").unwrap();
        let p = spread_path(&two, false, 5.0, 0.01);
        assert!(
            covers(&p, -3.0, 20.0)
                && covers(&p, 103.0, 20.0)
                && covers(&p, 43.0, 20.0)
                && covers(&p, 57.0, 20.0)
        );
        assert!(!covers(&p, 50.0, 20.0), "the gap between stays open");
    }

    #[test]
    fn a_spread_is_made_once_and_kept() {
        let g = inline("M0 0 H10 V10 Z").unwrap();
        assert!(Arc::ptr_eq(&spread(&g, false, 0.0).unwrap(), &g), "no spread is the shape");
        let made = expansions();
        let a = spread(&g, false, 2.0).unwrap();
        let b = spread(&g, false, 2.0).unwrap();
        assert!(Arc::ptr_eq(&a, &b) && expansions() == made + 1);
        assert!(a.bounds.x <= -1.9 && a.bounds.w >= 13.9, "{:?}", a.bounds);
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
    use crate::scene::{DrawList, Layer, Paint, PathItem, Rgba};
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
                Laid::Ellipse { center, radii } => {
                    ((x - center[0]) / radii[0]).hypot((y - center[1]) / radii[1])
                }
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
}

/// On the GPU when there is one: strokes match a reference built here from
/// the stroke's definition (rectangles along each piece, caps at open ends,
/// joins at corners, as convex shapes), sampled 8 by 8 ways a pixel; and
/// zooming doesn't expand a stroke again.
#[cfg(test)]
mod stroke_tests {
    use super::*;
    use crate::scene::{DrawList, Layer, Paint, PathItem, Rgba};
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
                let ext_b =
                    if !closed && i == segs - 1 && cap == Cap::Square { mul(d, h) } else { (0.0, 0.0) };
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
            for (join, limit) in
                [(Join::Miter, 4.0), (Join::Miter, 2.0), (Join::Round, 4.0), (Join::Bevel, 4.0)]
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
            let t = Affine::translate(-80.0, -80.0)
                .then(&Affine::scale(k, k))
                .then(&Affine::translate(80.0, 80.0));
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
}
