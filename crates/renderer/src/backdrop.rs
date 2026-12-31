//! The backdrop: a full-screen background drawn first, in place of the clear,
//! when the clear can't stand in for it (a gradient), or to fill a partial
//! frame's damage before anything else draws.
//!
//! A gradient is cut into bands, one per pair of neighbouring stops (and a flat
//! one before the first and after the last), and each band's vertices carry its
//! colours there, so the GPU's own interpolation between vertices does the
//! blending and the pixel shader only adds the dither. Picking a pair of stops per
//! pixel, with its divisions and branches, cost ~18 ms a frame on a Pi 4 at
//! 3440x1440.
//!
//! A radial gradient's bands are rings ([`rings`]): annuli of as many segments as
//! keep each chord within [`CHORD_ERROR`] of the true circle (or ellipse), round a
//! flat disc inside the first stop and out past the rect's farthest corner.
//!
//! A band blends in premultiplied sRGB, as CSS does, but the GPU interpolates
//! vertex colours straight, in the linear light it draws in, and a blend in one is
//! a curve in the other. So each band is cut again into thin slices, as many as
//! its colours are far apart (up to [`MAX_SLICES`]), whose corners carry the exact
//! blend: the curve drawn as short chords, each within a small part of an 8-bit
//! step of it. That costs a few hundred more vertices and nothing per pixel.
//!
//! A gradient with grain ([`Gradient::grain`]) has film-like noise over it, still:
//! a fixed pattern by physical pixel (see `backdrop.wgsl`), so a still desktop
//! stays still and costs nothing once drawn. Its strength at each corner is worked
//! out here, like the dither's, so it's as strong to the eye in light colours as
//! dark. Without grain the renderer draws with a shader that does none of it.

use bytemuck::{Pod, Zeroable};

use crate::scene::{Geometry, Gradient, Rgba, Stop, mix_premultiplied, premultiplied};

/// How many 8-bit sRGB steps, at most, grain of 1 moves a colour either way
/// (noise.wgsl's `GRAIN_STEPS` too, for grain on widgets).
/// Grain's noise is triangular, so most pixels move far less: about 10 steps on
/// average, at the most.
pub const GRAIN_STEPS: f32 = 24.0;
/// The darkest linear colour grain is scaled for: a step of sRGB near black is
/// about this one's (2·√0.002/255), not the nothing the square root gives at 0.
const GRAIN_FLOOR: f32 = 0.002;

/// The most slices a band is cut into: enough for black to white within a tenth
/// of a step of the exact blend.
pub const MAX_SLICES: usize = 64;

/// How far, at most, a ring's chord strays inside its true circle, physical
/// pixels: a ring of 2000 px takes 129 segments.
pub const CHORD_ERROR: f32 = 0.6;
/// The fewest and most segments a ring is cut into.
const SEGMENTS: (usize, usize) = (16, 512);
/// How much colour, at most, a chord may get wrong, in 8-bit steps: a pixel
/// between a chord and its circle takes the next ring's colour, so where the
/// colour changes fast across the rings [`CHORD_ERROR`] is too loose.
const CHORD_STEPS: f32 = 0.25;
/// The most triangles a ring mesh is cut into for [`CHORD_STEPS`]' sake: a
/// steep band far out would otherwise want hundreds of segments in every ring.
const MAX_RING_TRIANGLES: usize = 1 << 16;

/// One corner of a backdrop triangle.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    /// Physical pixels.
    pub pos: [f32; 2],
    /// Linear RGBA.
    pub color: [f32; 4],
    /// How far, at most, the dither moves each channel of `color`: half a step of
    /// the 8-bit sRGB target, in linear terms. 0 where the colour is flat.
    pub amp: [f32; 4],
    /// How far, at most, the grain moves each channel of `color`, in linear terms:
    /// [`GRAIN_STEPS`] times the grain of sRGB steps. 0 without grain.
    pub grain: [f32; 4],
}

/// The triangles (a list) that draw `color`, or `gradient` when there is one, over
/// `rect` (x, y, w, h in physical pixels, `scale` of them to a logical one), with
/// the gradient's grain, if it has any, at every corner.
pub fn mesh(rect: [f32; 4], scale: f32, color: Rgba, gradient: Option<&Gradient>) -> Vec<Vertex> {
    let mut triangles = shapes(rect, scale, color, gradient);
    let grain = gradient.map_or(0.0, |g| g.grain);
    if grain > 0.0 {
        for v in &mut triangles {
            v.grain = grain_amp(v.color, grain);
        }
    }
    triangles
}

/// The triangles of [`mesh`], without grain.
fn shapes(rect: [f32; 4], scale: f32, color: Rgba, gradient: Option<&Gradient>) -> Vec<Vertex> {
    let [x, y, w, h] = rect;
    let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    let flat = |c: Rgba| fan(&corners.map(|pos| Vertex { pos, color: c.to_linear(), ..Vertex::zeroed() }));
    let Some(g) = gradient else { return flat(color) };
    let scale = scale.max(f32::MIN_POSITIVE);
    // Laid out in logical pixels, which explicit radii are given in.
    let (dir, len) = match g.geometry(w / scale, h / scale) {
        Geometry::Line { dir, len } => (dir, len * scale),
        Geometry::Ellipse { center, radii } => {
            let stops = g.stops(radii[0]);
            // A radius of 0 is, as in CSS, a ring too small to see: all of the
            // rect is past the last stop.
            if radii[0] <= 0.0 || radii[1] <= 0.0 {
                return flat(stops[stops.len() - 1].color);
            }
            let centre = [x + center[0] * scale, y + center[1] * scale];
            return rings(&corners, centre, radii.map(|r| r * scale), &slices(&stops));
        }
        // Never a backdrop (`render::backdrop` leaves it a quad): its first colour.
        Geometry::Conic { .. } => return flat(g.color_stops()[0].color),
    };
    if len <= 0.0 {
        return Vec::new();
    }
    let centre = [x + w / 2.0, y + h / 2.0];
    let along = |p: [f32; 2]| ((p[0] - centre[0]) * dir[0] + (p[1] - centre[1]) * dir[1]) / len + 0.5;
    let slices = slices(&g.stops(len / scale));
    let mut cuts: Vec<f32> = slices.iter().map(|s| s.1).filter(|t| t.is_finite()).collect();
    cuts.dedup();

    // The rect's outline, with a point wherever a cut crosses it. Each crossing is
    // worked out once, from the rect's own edge, and takes its cut's position
    // exactly, so the slices either side of it share the very same point and meet
    // without a crack.
    let mut outline: Vec<([f32; 2], f32)> = Vec::new();
    for i in 0..4 {
        let (p, q) = (corners[i], corners[(i + 1) % 4]);
        let (tp, tq) = (along(p), along(q));
        outline.push((p, tp));
        let mut crossings: Vec<f32> =
            cuts.iter().copied().filter(|&s| s > tp.min(tq) && s < tp.max(tq)).collect();
        crossings.dedup();
        if tq < tp {
            crossings.reverse();
        }
        for s in crossings {
            let k = (s - tp) / (tq - tp);
            outline.push(([p[0] + (q[0] - p[0]) * k, p[1] + (q[1] - p[1]) * k], s));
        }
    }

    // Each slice is the part of the outline between its two positions, which (the
    // rect being convex) is a convex polygon in outline order.
    let mut triangles = Vec::new();
    for (lo, hi, band) in slices {
        let flat = band.from == band.to;
        let corner = |(pos, t): ([f32; 2], f32)| {
            let color = band.at(t);
            Vertex { pos, color, amp: if flat { [0.0; 4] } else { amp(color) }, grain: [0.0; 4] }
        };
        let polygon: Vec<Vertex> =
            outline.iter().copied().filter(|&(_, t)| t >= lo && t <= hi).map(corner).collect();
        triangles.extend(fan(&polygon));
    }
    triangles
}

/// The bands between `stops` (and the flat ones before the first and after the
/// last), each cut into its slices: where each slice starts and ends along the
/// gradient, and its band. Each cut is worked out once, so the slices either side
/// of it share it exactly.
fn slices(stops: &[Stop]) -> Vec<(f32, f32, Band)> {
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    let bands = std::iter::once((f32::NEG_INFINITY, first.at, first.color, first.color))
        .chain(stops.windows(2).map(|p| (p[0].at, p[1].at, p[0].color, p[1].color)))
        .chain(std::iter::once((last.at, f32::INFINITY, last.color, last.color)));
    let mut slices = Vec::new();
    for (a, b, from, to) in bands {
        // Two stops at one place make a hard edge: no band between them.
        if b <= a {
            continue;
        }
        let band = Band { a, b, from, to };
        let n = if from == to { 1 } else { slices_between(from, to) };
        let mut lo = a;
        for k in 1..=n {
            let hi = if k == n { b } else { a + (b - a) * k as f32 / n as f32 };
            slices.push((lo, hi, band));
            lo = hi;
        }
    }
    slices
}

/// The triangles of a radial gradient's `slices` over the rect with `corners`:
/// rings round `centre`, `radii` across where the gradient's ray is 1 long
/// (physical pixels). A point is `length((p - centre) / radii)` along it.
///
/// Each slice is an annulus between two rings (a disc, from the centre), every
/// ring cut into the same segments, so neighbouring annuli share their ring's
/// points exactly and meet without a crack; colour is linear in the radius, so
/// the GPU's blend from a ring to the next is close to exact. The last ring is
/// far enough out that even its chords lie past the farthest corner. Ellipses
/// are circles stretched by `radii`, which keeps that true.
fn rings(
    corners: &[[f32; 2]; 4],
    centre: [f32; 2],
    radii: [f32; 2],
    slices: &[(f32, f32, Band)],
) -> Vec<Vertex> {
    let along = |p: [f32; 2]| ((p[0] - centre[0]) / radii[0]).hypot((p[1] - centre[1]) / radii[1]);
    let farthest = corners.iter().map(|&p| along(p)).fold(0.0, f32::max);
    // A chord of a ring of radius r strays r (1 - cos(π/n)) inside it.
    let biggest = farthest * radii[0].max(radii[1]);
    let segments = |error: f32| {
        if biggest <= error {
            SEGMENTS.0
        } else {
            let step = (1.0 - error / biggest).acos();
            ((std::f32::consts::PI / step).ceil() as usize).clamp(SEGMENTS.0, SEGMENTS.1)
        }
    };
    // Tighter where the colour changes fast: steps per pixel across the rings,
    // at the steepest (along the shorter radius), over the bands drawn.
    let shortest = radii[0].min(radii[1]).max(f32::MIN_POSITIVE);
    let steepest = slices
        .iter()
        .filter(|(lo, hi, band)| *hi > 0.0 && *lo < farthest && band.from != band.to)
        .map(|(_, _, band)| steps_per_unit(band) / shortest)
        .fold(0.0, f32::max);
    let error = if steepest > 0.0 { CHORD_ERROR.min(CHORD_STEPS / steepest) } else { CHORD_ERROR };
    let budget = MAX_RING_TRIANGLES / (2 * slices.len()).max(1);
    let n = segments(error).min(budget).max(segments(CHORD_ERROR));
    // Far enough that the chords, not just the corners, are past the corners.
    let outer = farthest / (std::f32::consts::PI / n as f32).cos() * 1.001;
    let ring: Vec<[f32; 2]> = (0..n)
        .map(|j| {
            let (sin, cos) = (std::f32::consts::TAU * j as f32 / n as f32).sin_cos();
            [cos * radii[0], sin * radii[1]]
        })
        .collect();
    let at = |s: f32, j: usize| [centre[0] + ring[j % n][0] * s, centre[1] + ring[j % n][1] * s];
    let mut triangles = Vec::new();
    for &(lo, hi, band) in slices {
        // Rings run from the centre (0) out past the corners.
        let (lo, hi) = (lo.max(0.0), hi.min(outer));
        if hi <= lo {
            continue;
        }
        // Each ring's colour once: blending in premultiplied sRGB takes powers.
        let shade = |t: f32| {
            let color = band.at(t);
            (color, if band.from == band.to { [0.0; 4] } else { amp(color) })
        };
        let ((inner, inner_amp), (outer, outer_amp)) = (shade(lo), shade(hi));
        let on = |s: f32, j: usize, (color, amp): ([f32; 4], [f32; 4])| Vertex {
            pos: at(s, j),
            color,
            amp,
            grain: [0.0; 4],
        };
        for j in 0..n {
            let (a, b) = (on(hi, j, (outer, outer_amp)), on(hi, j + 1, (outer, outer_amp)));
            if lo <= 0.0 {
                triangles.extend([
                    Vertex { pos: centre, color: inner, amp: inner_amp, grain: [0.0; 4] },
                    a,
                    b,
                ]);
            } else {
                let (c, d) = (on(lo, j, (inner, inner_amp)), on(lo, j + 1, (inner, inner_amp)));
                triangles.extend([c, d, a, a, d, b]);
            }
        }
    }
    triangles
}

/// A band of a gradient: from colour `from` at `a` along it to `to` at `b`.
#[derive(Debug, Clone, Copy)]
struct Band {
    a: f32,
    b: f32,
    from: Rgba,
    to: Rgba,
}

impl Band {
    /// Its colour at `t` along the gradient, linear: blended as CSS does.
    fn at(&self, t: f32) -> [f32; 4] {
        if self.from == self.to {
            return self.from.to_linear();
        }
        mix_premultiplied(self.from, self.to, ((t - self.a) / (self.b - self.a)).clamp(0.0, 1.0))
    }
}

/// How many 8-bit steps `band`'s colour moves, at most in any channel
/// (premultiplied sRGB, as it's blended), per unit along the gradient.
fn steps_per_unit(band: &Band) -> f32 {
    let (a, b) = (premultiplied(band.from), premultiplied(band.to));
    let most = (0..4).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max) * 255.0;
    most / (band.b - band.a)
}

/// How many slices a band from `a` to `b` is cut into: one per 4 steps of the
/// biggest difference in any channel (premultiplied sRGB), so a gentle blend is a
/// slice or two and black to white is [`MAX_SLICES`].
fn slices_between(a: Rgba, b: Rgba) -> usize {
    let (a, b) = (premultiplied(a), premultiplied(b));
    let most = (0..4).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max) * 255.0;
    ((most / 4.0).ceil() as usize).clamp(1, MAX_SLICES)
}

/// Half a step of the 8-bit sRGB target at linear colour `c`, in linear terms, for
/// each colour channel. A square root stands in for the sRGB transfer function
/// (linear is about sRGB squared, so a step of 1/255 in sRGB is about 2·√c/255 in
/// linear), which is close enough for noise. Worked out at the vertices and blended
/// between them, so the pixel shader takes no square roots.
fn amp(c: [f32; 4]) -> [f32; 4] {
    let half_step = |v: f32| v.max(0.0).sqrt() / 255.0;
    [half_step(c[0]), half_step(c[1]), half_step(c[2]), 0.0]
}

/// How far `grain` (0 to 1) moves linear colour `c`, for each colour channel:
/// [`GRAIN_STEPS`] of its sRGB steps at 1, as [`amp`] works them out, but no
/// smaller than near black's.
fn grain_amp(c: [f32; 4], grain: f32) -> [f32; 4] {
    let step = |v: f32| 2.0 * v.max(GRAIN_FLOOR).sqrt() / 255.0;
    let k = GRAIN_STEPS * grain.clamp(0.0, 1.0);
    [step(c[0]) * k, step(c[1]) * k, step(c[2]) * k, 0.0]
}

/// A convex polygon's triangles, fanned from its first corner. Nothing for fewer
/// than three corners.
fn fan(polygon: &[Vertex]) -> Vec<Vertex> {
    (1..polygon.len().saturating_sub(1)).flat_map(|i| [polygon[0], polygon[i], polygon[i + 1]]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Extent, GradientShape, Length, mix_premultiplied};

    /// The quad shader's grain (noise.wgsl) is as strong as the backdrop's.
    #[test]
    fn noise_wgsl_has_the_same_grain_steps() {
        let wgsl = include_str!("noise.wgsl");
        let line = wgsl.lines().find(|l| l.starts_with("const GRAIN_STEPS")).expect("GRAIN_STEPS");
        let n: f32 = line.split('=').nth(1).unwrap().trim().trim_end_matches(';').parse().unwrap();
        assert_eq!(n, GRAIN_STEPS);
    }

    #[test]
    fn without_grain_no_corner_has_any() {
        let g = Gradient::new(&[GREY, NAVY], None, 180.0).unwrap();
        assert!(mesh(RECT, 1.0, GREY, Some(&g)).iter().all(|v| v.grain == [0.0; 4]));
        assert!(mesh(RECT, 1.0, GREY, None).iter().all(|v| v.grain == [0.0; 4]));
    }

    #[test]
    fn grain_covers_every_corner_flat_bands_too_and_grows_with_the_amount() {
        let at = |grain: f32| {
            let g =
                Gradient::new(&[GREY, GREY, NAVY], Some(&[0.0, 0.5, 1.0]), 180.0).unwrap().with_grain(grain);
            mesh(RECT, 1.0, GREY, Some(&g))
        };
        let (some, more) = (at(0.25), at(1.0));
        assert!(some.iter().all(|v| v.grain[0] > 0.0 && v.grain[3] == 0.0), "everywhere, never alpha");
        // The same triangles, the grain aside.
        assert_eq!(some.len(), at(0.0).len());
        for (a, b) in some.iter().zip(&more) {
            assert!((b.grain[0] - 4.0 * a.grain[0]).abs() < 1e-6);
        }
        // Rings too.
        let g = radial(&[RED, NAVY], None, true, [0.5, 0.5], Extent::ClosestSide).with_grain(0.5);
        assert!(mesh(RECT, 1.0, GREY, Some(&g)).iter().all(|v| v.grain[0] > 0.0));
    }

    #[test]
    fn full_grain_is_its_steps_of_srgb_and_black_still_has_some() {
        // Mid grey, as in the_dither_is_half_an_srgb_step: a step is 2·0.5/255.
        let a = grain_amp([0.25, 0.25, 0.25, 1.0], 1.0);
        assert!((a[0] - GRAIN_STEPS / 255.0).abs() < 1e-6, "{a:?}");
        assert!(grain_amp([0.0; 4], 1.0)[0] > 0.0);
        assert_eq!(grain_amp([0.25; 4], 0.0), [0.0; 4]);
    }

    const RECT: [f32; 4] = [0.0, 0.0, 400.0, 300.0];
    const GREY: Rgba = Rgba([223, 229, 236, 255]);
    const RED: Rgba = Rgba([220, 40, 40, 255]);
    const NAVY: Rgba = Rgba([20, 30, 60, 255]);

    fn area(triangles: &[Vertex]) -> f32 {
        triangles
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [t[0].pos, t[1].pos, t[2].pos];
                ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
            })
            .sum()
    }
    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn a_flat_backdrop_is_two_undithered_triangles() {
        let m = mesh(RECT, 1.0, GREY, None);
        assert_eq!(m.len(), 6);
        assert!(m.iter().all(|v| v.color == GREY.to_linear() && v.amp == [0.0; 4]));
        assert_eq!(area(&m), 400.0 * 300.0);
    }

    #[test]
    fn the_bands_cover_the_rect_exactly_at_any_angle() {
        for angle in [0.0, 45.0, 90.0, 135.0, 160.0, 180.0, 233.0, 300.0] {
            let g = Gradient::new(&[GREY, RED, NAVY, GREY], Some(&[0.1, 0.35, 0.7, 0.9]), angle).unwrap();
            let m = mesh(RECT, 1.0, GREY, Some(&g));
            assert_eq!(m.len() % 3, 0);
            assert!((area(&m) - 400.0 * 300.0).abs() < 1.0, "at {angle}: {}", area(&m));
        }
    }

    #[test]
    fn straight_down_the_top_is_the_first_colour_and_the_bottom_the_last() {
        let g = Gradient::new(&[GREY, NAVY], None, 180.0).unwrap();
        let m = mesh(RECT, 1.0, GREY, Some(&g));
        assert!(!m.is_empty());
        for v in &m {
            // Every corner, slices' included, has the exact blend where it is.
            let want = mix_premultiplied(GREY, NAVY, v.pos[1] / 300.0);
            assert!(close(v.color, want), "{v:?}");
            assert!(v.amp[0] > 0.0 && v.amp[3] == 0.0, "a blend is dithered: {v:?}");
        }
        assert!(m.iter().any(|v| v.pos[1] == 0.0 && close(v.color, GREY.to_linear())));
        assert!(m.iter().any(|v| v.pos[1] == 300.0 && close(v.color, NAVY.to_linear())));
    }

    #[test]
    fn slices_keep_the_drawn_blend_within_a_small_part_of_a_step() {
        // Between two corners the GPU blends straight in linear light; halfway
        // between each pair down the left edge, that's within a fifth of an 8-bit
        // sRGB step of the blend CSS asks for, even from black to white.
        let srgb =
            |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 } * 255.0;
        let white = Rgba([255, 255, 255, 255]);
        for (from, to) in [(Rgba::BLACK, white), (GREY, NAVY), (RED, NAVY)] {
            let g = Gradient::new(&[from, to], None, 180.0).unwrap();
            let mut edge: Vec<Vertex> =
                mesh(RECT, 1.0, from, Some(&g)).into_iter().filter(|v| v.pos[0] == 0.0).collect();
            edge.sort_by(|a, b| a.pos[1].total_cmp(&b.pos[1]));
            edge.dedup_by(|a, b| a.pos[1] == b.pos[1]);
            assert!(edge.len() > 2, "cut into slices");
            for w in edge.windows(2) {
                let y = (w[0].pos[1] + w[1].pos[1]) / 2.0;
                let drawn = (w[0].color[0] + w[1].color[0]) / 2.0;
                let want = mix_premultiplied(from, to, y / 300.0)[0];
                assert!((srgb(drawn) - srgb(want)).abs() < 0.2, "{from:?} to {to:?} at {y}");
            }
        }
        // A gentle blend needs few.
        let gentle = Gradient::new(&[GREY, Rgba([220, 229, 236, 255])], None, 180.0).unwrap();
        assert_eq!(mesh(RECT, 1.0, GREY, Some(&gentle)).len(), 6);
    }

    #[test]
    fn where_a_stops_line_crosses_both_bands_have_its_colour_at_the_same_points() {
        let g = Gradient::new(&[GREY, RED, NAVY], Some(&[0.0, 0.3, 1.0]), 160.0).unwrap();
        let m = mesh(RECT, 1.0, GREY, Some(&g));
        let at_red: Vec<&Vertex> = m.iter().filter(|v| close(v.color, RED.to_linear())).collect();
        // The red stop's line crosses two of the rect's edges; each crossing is a
        // corner of the band above it and of the band below, often several times over.
        let mut points: Vec<[u32; 2]> = at_red.iter().map(|v| v.pos.map(f32::to_bits)).collect();
        points.sort();
        points.dedup();
        assert_eq!(points.len(), 2, "{at_red:?}");
    }

    #[test]
    fn a_hard_edge_has_both_colours_at_the_same_points_and_no_band_between() {
        let g = Gradient::new(&[GREY, GREY, NAVY, NAVY], Some(&[0.0, 0.5, 0.5, 1.0]), 180.0).unwrap();
        let m = mesh(RECT, 1.0, GREY, Some(&g));
        let middle = |c: Rgba| {
            m.iter().filter(|v| (v.pos[1] - 150.0).abs() < 1e-3 && close(v.color, c.to_linear())).count()
        };
        assert!(middle(GREY) >= 2 && middle(NAVY) >= 2);
        // Flat on both sides, so nothing is dithered.
        assert!(m.iter().all(|v| v.amp == [0.0; 4]));
        assert!((area(&m) - 400.0 * 300.0).abs() < 1.0);
    }

    fn radial(colors: &[Rgba], at: Option<&[f32]>, circle: bool, center: [f32; 2], size: Extent) -> Gradient {
        Gradient::new(colors, at, 180.0).unwrap().with_shape(GradientShape::Radial {
            circle,
            center: center.map(Length::fraction),
            size,
        })
    }

    /// Where `p` is along a ring gradient round `c` with `r` (physical pixels).
    fn ring_t(p: [f32; 2], c: [f32; 2], r: [f32; 2]) -> f32 {
        ((p[0] - c[0]) / r[0]).hypot((p[1] - c[1]) / r[1])
    }

    /// No cracks: every edge inside the mesh is shared, at the very same points,
    /// by a neighbouring triangle (each a quarter of the time, or from the other
    /// side), and the edges that aren't (its outline) go round outside the rect.
    fn assert_watertight(m: &[Vertex], rect: [f32; 4]) {
        use std::collections::HashMap;
        let key = |p: [f32; 2]| p.map(f32::to_bits);
        let mut edges: HashMap<([u32; 2], [u32; 2]), i32> = HashMap::new();
        for t in m.chunks(3) {
            // Wound the same way (anticlockwise on screen, y down) or the pairing fails.
            let [a, b, c] = [t[0].pos, t[1].pos, t[2].pos];
            let cross = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            let (b, c) = if cross < 0.0 { (c, b) } else { (b, c) };
            if cross == 0.0 {
                continue;
            }
            for (p, q) in [(a, b), (b, c), (c, a)] {
                let (kp, kq) = (key(p), key(q));
                // An edge one way cancels the same edge the other way.
                if let Some(n) = edges.get_mut(&(kq, kp)) {
                    *n -= 1;
                    if *n == 0 {
                        edges.remove(&(kq, kp));
                    }
                } else {
                    *edges.entry((kp, kq)).or_insert(0) += 1;
                }
            }
        }
        assert!(!edges.is_empty(), "an outline");
        let [x, y, w, h] = rect;
        for ((p, q), n) in &edges {
            assert_eq!(*n, 1, "an edge drawn twice");
            let (p, q) = (p.map(f32::from_bits), q.map(f32::from_bits));
            // The outline is convex and goes round anticlockwise: every corner of
            // the rect is on its inner side.
            for c in [[x, y], [x + w, y], [x + w, y + h], [x, y + h]] {
                let side = (q[0] - p[0]) * (c[1] - p[1]) - (q[1] - p[1]) * (c[0] - p[0]);
                assert!(side > 0.0, "corner {c:?} outside the outline edge {p:?} {q:?}");
            }
        }
    }

    #[test]
    fn rings_cover_the_rect_without_cracks_and_carry_the_exact_blend() {
        let cases = [
            (
                "circle",
                radial(&[GREY, RED, NAVY], Some(&[0.0, 0.4, 1.0]), true, [0.5, 0.5], Extent::ClosestSide),
            ),
            ("ellipse", radial(&[RED, NAVY], None, false, [0.3, 0.6], Extent::FarthestCorner)),
            ("off the rect", radial(&[NAVY, GREY], None, true, [1.4, -0.2], Extent::Px(90.0, 90.0))),
            (
                "hard stop",
                radial(
                    &[GREY, GREY, NAVY, NAVY],
                    Some(&[0.0, 0.5, 0.5, 1.0]),
                    false,
                    [0.5, 0.5],
                    Extent::ClosestSide,
                ),
            ),
            (
                "stops past 0 and 1",
                radial(&[RED, GREY, NAVY], Some(&[-0.5, 0.2, 1.7]), true, [0.5, 0.5], Extent::ClosestSide),
            ),
            (
                "inside the first stop",
                radial(&[RED, NAVY], Some(&[0.3, 0.6]), true, [0.5, 0.5], Extent::ClosestSide),
            ),
        ];
        for scale in [1.0, 1.5] {
            let rect = RECT.map(|v| v * scale);
            for (name, g) in &cases {
                let m = mesh(rect, scale, GREY, Some(g));
                assert_eq!(m.len() % 3, 0, "{name}");
                assert_watertight(&m, rect);
                let Geometry::Ellipse { center, radii } = g.geometry(400.0, 300.0) else { panic!() };
                let (c, r) = (center.map(|v| v * scale), radii.map(|v| v * scale));
                let stops = g.stops(radii[0]);
                for v in &m {
                    // The colour CSS gives that point: between the stops either side.
                    let t = ring_t(v.pos, c, r);
                    let want = match stops.iter().position(|s| s.at > t) {
                        None => stops[stops.len() - 1].color.to_linear(),
                        Some(0) => stops[0].color.to_linear(),
                        Some(i) => {
                            let (a, b) = (stops[i - 1], stops[i]);
                            mix_premultiplied(a.color, b.color, (t - a.at) / (b.at - a.at))
                        }
                    };
                    // A hard stop's ring carries both colours; each is right on one side.
                    let at_hard = stops.windows(2).any(|w| w[0].at == w[1].at && (t - w[0].at).abs() < 1e-3);
                    assert!(
                        at_hard || v.color.iter().zip(want).all(|(a, b)| (a - b).abs() < 2e-3),
                        "{name} at {t}: {v:?} want {want:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_hard_stop_is_one_ring_with_both_colours_and_nothing_between() {
        let g = radial(
            &[GREY, GREY, NAVY, NAVY],
            Some(&[0.0, 0.5, 0.5, 1.0]),
            true,
            [0.5, 0.5],
            Extent::ClosestSide,
        );
        let m = mesh(RECT, 1.0, GREY, Some(&g));
        // Radius 150 (the nearest side); the hard stop's ring at 75.
        let on_ring = |c: Rgba| {
            let mut points: Vec<[u32; 2]> = m
                .iter()
                .filter(|v| {
                    (ring_t(v.pos, [200.0, 150.0], [150.0, 150.0]) - 0.5).abs() < 1e-4
                        && v.color == c.to_linear()
                })
                .map(|v| v.pos.map(f32::to_bits))
                .collect();
            points.sort();
            points.dedup();
            points
        };
        assert!(
            !on_ring(GREY).is_empty() && on_ring(GREY) == on_ring(NAVY),
            "both colours at the same points"
        );
        assert!(m.iter().all(|v| v.amp == [0.0; 4]), "flat both sides: nothing dithered");
    }

    #[test]
    fn rings_have_as_many_segments_as_keep_chords_near_the_circle() {
        // The centre in a corner of a big screen, so the outer ring is ~4,000 px.
        let big = [0.0, 0.0, 3440.0, 1440.0];
        let g = radial(&[RED, NAVY], None, true, [0.0, 0.0], Extent::FarthestCorner);
        let m = mesh(big, 1.0, GREY, Some(&g));
        // The disc's triangles all share the centre: one per segment.
        let n = m.iter().filter(|v| v.pos == [0.0, 0.0]).count();
        let outer = 3440.0f32.hypot(1440.0);
        let stray = outer * (1.0 - (std::f32::consts::PI / n as f32).cos());
        assert!(stray <= CHORD_ERROR * 1.01, "{n} segments stray {stray} px");
        assert!(n < 400, "no more than needed: {n}");
        // A small, gentle one needs few.
        let gentle =
            radial(&[GREY, Rgba([220, 229, 236, 255])], None, true, [0.0, 0.0], Extent::FarthestCorner);
        let small = mesh([0.0, 0.0, 4.0, 3.0], 1.0, GREY, Some(&gentle));
        assert_eq!(small.iter().filter(|v| v.pos == [0.0, 0.0]).count(), SEGMENTS.0);
    }

    /// Where the colour changes fast across the rings, a chord's few tenths of a
    /// pixel inside its circle would show: a pixel there takes the next ring's
    /// colour. So the chords keep to a quarter of a step of colour instead.
    #[test]
    fn a_steep_ring_gradient_has_chords_close_enough_to_get_its_colour_right() {
        // Orange to black over ~94 px: ~2.7 steps a pixel.
        let rect = [0.0, 0.0, 160.0, 100.0];
        let steep =
            radial(&[Rgba([255, 136, 0, 255]), Rgba::BLACK], None, true, [0.5, 0.5], Extent::FarthestCorner);
        let m = mesh(rect, 1.0, GREY, Some(&steep));
        let n = m.iter().filter(|v| v.pos == [80.0, 50.0]).count();
        let r = 80.0f32.hypot(50.0);
        let stray = r * (1.0 - (std::f32::consts::PI / n as f32).cos());
        let steps_per_px = 255.0 / r;
        assert!(stray * steps_per_px <= CHORD_STEPS * 1.01, "{n} segments stray {stray} px");
        assert!(stray < CHORD_ERROR, "tighter than the gentle bound");
        // However steep, the mesh stays within its budget.
        let cliff = radial(&[RED, NAVY], Some(&[0.5, 0.501]), true, [0.0, 0.0], Extent::FarthestCorner);
        let big = mesh([0.0, 0.0, 3440.0, 1440.0], 1.0, GREY, Some(&cliff));
        assert!(big.len() / 3 <= MAX_RING_TRIANGLES + 2 * SEGMENTS.1, "{} triangles", big.len() / 3);
    }

    #[test]
    fn a_ring_of_no_size_is_all_past_its_last_stop() {
        let g = radial(&[RED, NAVY], None, true, [0.5, 0.5], Extent::Px(0.0, 0.0));
        let m = mesh(RECT, 1.0, GREY, Some(&g));
        assert_eq!(m.len(), 6);
        assert!(m.iter().all(|v| v.color == NAVY.to_linear() && v.amp == [0.0; 4]));
    }

    #[test]
    fn the_dither_is_half_an_srgb_step() {
        // Mid grey: linear 0.25, about sRGB 0.5, where a step of 1/255 in sRGB is
        // about 2·0.5/255 in linear; half of that.
        let a = amp([0.25, 0.25, 0.25, 1.0]);
        assert!((a[0] - 0.5 / 255.0).abs() < 1e-7 && a[3] == 0.0);
        assert_eq!(amp([0.0; 4]), [0.0; 4]);
    }
}
