//! Glyphs and shapes as outlines: quadratic Bézier curves in em units, sorted
//! into bands, as [`crate::curves`] uploads them for the GPU to fill. Making
//! one needs only the fonts, so vector paths and exported drawings use them
//! without the renderer.

use glyphon::FontSystem;
use glyphon::cosmic_text::fontdb;
use swash::scale::ScaleContext;
use swash::zeno::{Command, PathData};

/// How far past its edges, in em, a band takes in curves: half a pixel at 64
/// px, so at that size and above the shader can tell from a pixel's band
/// alone whether any curve is near it. `SLACK` in curves.wgsl.
const BAND_SLACK: f32 = 1.0 / 128.0;

/// Bands each way, at most: more bands means fewer curves per pixel but more
/// texels a glyph.
pub(crate) const MAX_BANDS: usize = 64;

/// Bands each way per square root of an outline's curve count. On a Pi 4, 4
/// draws large text 15-20% quicker than 1, for a few KB more a glyph; past it
/// there's little more to gain (docs/pi4-curve-text-bench.md).
pub const DENSITY: f32 = 4.0;

/// A glyph as drawn: which font (and weight, for variable fonts) and glyph, and
/// whether it is slanted because the font has no italic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub font: fontdb::ID,
    pub glyph: u16,
    pub weight: u16,
    pub fake_italic: bool,
}

/// What the cache holds an outline for: a glyph, or a path by its geometry's
/// hash (see `paths.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CurveKey {
    Glyph(GlyphKey),
    Path(u64),
}

/// A glyph's outline as quadratic curves in em units (y up), with its box and
/// bands, ready to copy into the textures.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    /// `[p1x, p1y, p2x, p2y, p3x, p3y]` each.
    pub curves: Vec<[f32; 6]>,
    /// min x, min y, max x, max y.
    pub bbox: [f32; 4],
    /// Bands each way.
    pub n: usize,
    /// Each band's curves (indices into `curves`): `n` horizontal bands, bottom
    /// up, sorted by their right end, rightmost first; then `n` vertical ones,
    /// left to right, sorted by their top, highest first.
    pub bands: Vec<Vec<u32>>,
}

/// Turn path commands (in any units; `unit` of them to the em) into an outline.
/// Lines become curves with their middle as control point; cubic curves are
/// split into quadratic ones. `None` for a glyph with no outline (a space).
pub fn outline(commands: impl IntoIterator<Item = Command>, unit: f32) -> Option<Outline> {
    let mut curves: Vec<[f32; 6]> = Vec::new();
    let p = |v: swash::zeno::Vector| [v.x / unit, v.y / unit];
    let (mut start, mut at) = ([0.0f32; 2], [0.0f32; 2]);
    let line = |curves: &mut Vec<[f32; 6]>, a: [f32; 2], b: [f32; 2]| {
        if a != b {
            let m = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
            curves.push([a[0], a[1], m[0], m[1], b[0], b[1]]);
        }
    };
    for c in commands {
        match c {
            Command::MoveTo(v) => {
                line(&mut curves, at, start);
                start = p(v);
                at = start;
            }
            Command::LineTo(v) => {
                let b = p(v);
                line(&mut curves, at, b);
                at = b;
            }
            Command::QuadTo(c, v) => {
                let (c, b) = (p(c), p(v));
                curves.push([at[0], at[1], c[0], c[1], b[0], b[1]]);
                at = b;
            }
            Command::CurveTo(c1, c2, v) => {
                let b = p(v);
                cubic(&mut curves, at, p(c1), p(c2), b);
                at = b;
            }
            Command::Close => {
                line(&mut curves, at, start);
                at = start;
            }
        }
    }
    line(&mut curves, at, start);
    let density = f32::from_bits(GLYPH_DENSITY.load(std::sync::atomic::Ordering::Relaxed));
    from_curves_dense(curves, MAX_BANDS, density)
}

/// Bands each way per square root of a glyph's curve count: [`DENSITY`]
/// unless a profile run changes it ([`Curves::set_probe`]). As f32 bits.
pub(crate) static GLYPH_DENSITY: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(DENSITY.to_bits());

/// An outline from quadratic `curves` (`[p1x, p1y, p2x, p2y, p3x, p3y]`, y up,
/// closed loops), with its box and up to `max_bands` bands each way. `None` if
/// there are none.
pub fn from_curves(curves: Vec<[f32; 6]>, max_bands: usize) -> Option<Outline> {
    from_curves_dense(curves, max_bands, DENSITY)
}

/// [`from_curves`], with `density` times the usual bands each way (the square
/// root of the curve count), up to `max_bands`.
pub fn from_curves_dense(curves: Vec<[f32; 6]>, max_bands: usize, density: f32) -> Option<Outline> {
    if curves.is_empty() {
        return None;
    }
    let mut bbox = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for c in &curves {
        for k in 0..3 {
            bbox[0] = bbox[0].min(c[k * 2]);
            bbox[1] = bbox[1].min(c[k * 2 + 1]);
            bbox[2] = bbox[2].max(c[k * 2]);
            bbox[3] = bbox[3].max(c[k * 2 + 1]);
        }
    }
    let n = ((curves.len() as f32).sqrt() * density).ceil().max(1.0) as usize;
    let n = n.clamp(1, max_bands.max(1));
    let span = |lo: f32, hi: f32| (hi - lo).max(1e-6);
    let (w, h) = (span(bbox[0], bbox[2]), span(bbox[1], bbox[3]));
    // A curve belongs to every band its control points' range touches, with
    // some slack, so a pixel near a band's edge sees the curves just over it
    // (the shader's `SLACK`, which counts on it).
    let slack = BAND_SLACK;
    let range = |c: &[f32; 6], axis: usize| {
        let v = [c[axis], c[axis + 2], c[axis + 4]];
        (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]))
    };
    let mut bands = Vec::with_capacity(n * 2);
    for (axis, lo, size) in [(1, bbox[1], h), (0, bbox[0], w)] {
        for b in 0..n {
            let (from, to) =
                (lo + size * b as f32 / n as f32 - slack, lo + size * (b + 1) as f32 / n as f32 + slack);
            let mut list: Vec<u32> = (0..curves.len() as u32)
                .filter(|&i| {
                    let (a, z) = range(&curves[i as usize], axis);
                    z >= from && a <= to
                })
                .collect();
            // Along the ray: the other axis.
            let along = 1 - axis;
            list.sort_by(|&a, &b| {
                range(&curves[b as usize], along).1.total_cmp(&range(&curves[a as usize], along).1)
            });
            bands.push(list);
        }
    }
    Some(Outline { curves, bbox, n, bands })
}

/// A cubic curve as four quadratic ones: close enough at any size text is drawn.
fn cubic(curves: &mut Vec<[f32; 6]>, p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]) {
    const PIECES: usize = 4;
    let at = |t: f32| {
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        [a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0], a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1]]
    };
    let slope = |t: f32| {
        let u = 1.0 - t;
        let (a, b, c) = (3.0 * u * u, 6.0 * u * t, 3.0 * t * t);
        [
            a * (p1[0] - p0[0]) + b * (p2[0] - p1[0]) + c * (p3[0] - p2[0]),
            a * (p1[1] - p0[1]) + b * (p2[1] - p1[1]) + c * (p3[1] - p2[1]),
        ]
    };
    for i in 0..PIECES {
        let (t0, t1) = (i as f32 / PIECES as f32, (i + 1) as f32 / PIECES as f32);
        let (a, b) = (at(t0), at(t1));
        // The control point where the end tangents meet; their average, as an
        // approximation, keeps it stable when they are nearly parallel.
        let (s0, s1) = (slope(t0), slope(t1));
        let dt = t1 - t0;
        let c0 = [a[0] + s0[0] * dt * 0.5, a[1] + s0[1] * dt * 0.5];
        let c1 = [b[0] - s1[0] * dt * 0.5, b[1] - s1[1] * dt * 0.5];
        let c = [(c0[0] + c1[0]) * 0.5, (c0[1] + c1[1]) * 0.5];
        curves.push([a[0], a[1], c[0], c[1], b[0], b[1]]);
    }
}

/// Read a glyph's outline from its font, unhinted, at the weight asked for when
/// the font is variable.
pub fn read_outline(fonts: &mut FontSystem, context: &mut ScaleContext, key: GlyphKey) -> Option<Outline> {
    let (commands, unit) = glyph_commands(fonts, context, key)?;
    outline(commands, unit)
}

/// A glyph's outline as a path, in em units with y up: for stroking.
pub fn glyph_path(
    fonts: &mut FontSystem,
    context: &mut ScaleContext,
    key: GlyphKey,
) -> Option<kurbo::BezPath> {
    let (commands, unit) = glyph_commands(fonts, context, key)?;
    let p = |v: swash::zeno::Vector| kurbo::Point::new(f64::from(v.x / unit), f64::from(v.y / unit));
    let mut path = kurbo::BezPath::new();
    for c in commands {
        match c {
            Command::MoveTo(v) => path.move_to(p(v)),
            Command::LineTo(v) => path.line_to(p(v)),
            Command::QuadTo(c, v) => path.quad_to(p(c), p(v)),
            Command::CurveTo(c1, c2, v) => path.curve_to(p(c1), p(c2), p(v)),
            Command::Close => path.close_path(),
        }
    }
    Some(path)
}

/// A glyph's outline commands at its design size, and that size (units per em).
fn glyph_commands(
    fonts: &mut FontSystem,
    context: &mut ScaleContext,
    key: GlyphKey,
) -> Option<(Vec<Command>, f32)> {
    let font = fonts.get_font(key.font, fontdb::Weight(key.weight))?;
    let face = font.as_swash();
    let unit = face.metrics(&[]).units_per_em as f32;
    let wght = swash::Tag::from_be_bytes(*b"wght");
    let mut builder = context.builder(face).size(unit).hint(false);
    if let Some(v) = face.variations().find_by_tag(wght) {
        builder = builder.normalized_coords(
            face.variations()
                .normalized_coords([(wght, f32::from(key.weight).clamp(v.min_value(), v.max_value()))]),
        );
    }
    let mut scaler = builder.build();
    let mut shape = scaler.scale_outline(key.glyph)?;
    if key.fake_italic {
        // As cosmic-text slants a glyph for glyphon.
        shape.transform(&swash::zeno::Transform::skew(
            swash::zeno::Angle::from_degrees(14.0),
            swash::zeno::Angle::from_degrees(0.0),
        ));
    }
    Some((shape.path().commands().collect(), unit))
}

/// A glyph's outline made into another shape to fill, in ems.
#[derive(Debug, Clone)]
pub enum GlyphShape {
    /// Stroked this wide in this style: outlined text.
    Stroke(std::sync::Arc<crate::paths::Stroke>, f32),
    /// Grown this far all round: an outline behind it, or its shadow.
    Spread(f32),
}

impl GlyphShape {
    /// What glyph `glyph` made into this shape is kept by.
    pub fn key(&self, glyph: GlyphKey) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match self {
            GlyphShape::Stroke(style, width) => {
                ("glyph stroke", glyph).hash(&mut h);
                style.key(h.finish(), *width)
            }
            GlyphShape::Spread(by) => {
                ("glyph spread", glyph, by.to_bits()).hash(&mut h);
                h.finish()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use swash::zeno::Vector;

    fn square(clockwise: bool) -> Vec<Command> {
        let pts = [(0.0, 0.0), (0.0, 10.0), (10.0, 10.0), (10.0, 0.0)];
        let mut pts: Vec<_> = pts.into_iter().collect();
        if !clockwise {
            pts.reverse();
        }
        let mut c = vec![Command::MoveTo(Vector::new(pts[0].0, pts[0].1))];
        c.extend(pts[1..].iter().map(|&(x, y)| Command::LineTo(Vector::new(x, y))));
        c.push(Command::Close);
        c
    }

    #[test]
    fn lines_become_curves_and_the_path_is_closed() {
        let o = outline(square(true), 10.0).expect("has curves");
        assert_eq!(o.curves.len(), 4);
        assert_eq!(o.bbox, [0.0, 0.0, 1.0, 1.0]);
        // The middle of each line is its control point.
        assert_eq!(o.curves[0], [0.0, 0.0, 0.0, 0.5, 0.0, 1.0]);
        assert_eq!(o.curves[3], [1.0, 0.0, 0.5, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn every_band_holds_the_curves_that_cross_it_furthest_along_first() {
        // At one band per square root of the curves: 2 each way for 4 curves.
        let curves = outline(square(true), 10.0).expect("has curves").curves;
        let o = from_curves_dense(curves, MAX_BANDS, 1.0).expect("has curves");
        assert_eq!(o.n, 2);
        assert_eq!(o.bands.len(), 4);
        // The bottom horizontal band: both sides and the bottom, right side first.
        let right = |i: u32| o.curves[i as usize][0].max(o.curves[i as usize][4]);
        let top = |i: u32| o.curves[i as usize][1].max(o.curves[i as usize][5]);
        assert_eq!(o.bands[0].len(), 3);
        assert_eq!(right(o.bands[0][0]), 1.0);
        assert_eq!(right(o.bands[0][2]), 0.0, "the left side last");
        // The left vertical band: the top first, the bottom last.
        assert_eq!(top(o.bands[2][0]), 1.0);
        assert_eq!(top(o.bands[2][2]), 0.0);
    }

    #[test]
    fn a_cubic_curve_is_split_into_quadratics_that_follow_it() {
        let c = [
            Command::MoveTo(Vector::new(0.0, 0.0)),
            Command::CurveTo(Vector::new(0.0, 10.0), Vector::new(10.0, 10.0), Vector::new(10.0, 0.0)),
            Command::Close,
        ];
        let o = outline(c, 10.0).expect("has curves");
        // Four pieces and the closing line.
        assert_eq!(o.curves.len(), 5);
        // The cubic's top is at 0.75; the pieces meet there.
        assert!((o.curves[1][5] - 0.75).abs() < 1e-5, "{:?}", o.curves[1]);
        assert!((o.bbox[3] - 0.75).abs() < 0.01, "{:?}", o.bbox);
    }

    #[test]
    fn a_space_has_no_outline() {
        assert_eq!(outline([], 1.0), None);
    }

    #[test]
    fn glyphs_come_from_the_compositors_fonts_in_em_units_y_up() {
        let mut fonts = crate::fonts::system();
        let mut context = ScaleContext::new();
        let id = fonts
            .db()
            .faces()
            .find(|f| f.families.iter().any(|(n, _)| n == "Inter Variable"))
            .map(|f| f.id)
            .expect("Inter");
        let font = fonts.get_font(id, fontdb::Weight(400)).expect("loads");
        let glyph = font.as_swash().charmap().map('H');
        let key = GlyphKey { font: id, glyph, weight: 400, fake_italic: false };
        let o = read_outline(&mut fonts, &mut context, key).expect("H has an outline");
        // An H stands on the baseline and is about 0.7 em tall.
        assert!(o.bbox[1].abs() < 0.01, "{:?}", o.bbox);
        assert!((0.6..0.8).contains(&o.bbox[3]), "{:?}", o.bbox);
        let bold = read_outline(&mut fonts, &mut context, GlyphKey { weight: 800, ..key }).expect("bold H");
        assert!(
            bold.bbox[2] - bold.bbox[0] > o.bbox[2] - o.bbox[0],
            "bold is wider: {:?} {:?}",
            bold.bbox,
            o.bbox
        );
    }
}
