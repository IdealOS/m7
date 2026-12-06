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
//! A band blends in premultiplied sRGB, as CSS does, but the GPU interpolates
//! vertex colours straight, in the linear light it draws in, and a blend in one is
//! a curve in the other. So each band is cut again into thin slices, as many as
//! its colours are far apart (up to [`MAX_SLICES`]), whose corners carry the exact
//! blend: the curve drawn as short chords, each within a small part of an 8-bit
//! step of it. That costs a few hundred more vertices and nothing per pixel.

use bytemuck::{Pod, Zeroable};

use crate::scene::{Geometry, Gradient, Rgba, mix_premultiplied, premultiplied};

/// The most slices a band is cut into: enough for black to white within a tenth
/// of a step of the exact blend.
pub const MAX_SLICES: usize = 64;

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
}

/// The triangles (a list) that draw `color`, or `gradient` when there is one, over
/// `rect` (x, y, w, h in physical pixels, `scale` of them to a logical one).
pub fn mesh(rect: [f32; 4], scale: f32, color: Rgba, gradient: Option<&Gradient>) -> Vec<Vertex> {
    let [x, y, w, h] = rect;
    let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    // Only straight bands: the renderer draws rings with quad.wgsl instead (#200).
    let line = gradient.map(|g| (g, g.geometry(w, h)));
    let Some((g, Geometry::Line { dir, len })) = line else {
        let c = color.to_linear();
        return fan(&corners.map(|pos| Vertex { pos, color: c, amp: [0.0; 4] }));
    };
    if len <= 0.0 {
        return Vec::new();
    }
    let centre = [x + w / 2.0, y + h / 2.0];
    let along = |p: [f32; 2]| ((p[0] - centre[0]) * dir[0] + (p[1] - centre[1]) * dir[1]) / len + 0.5;
    let stops = g.stops(len / scale.max(f32::MIN_POSITIVE));

    // The bands, each cut into its slices: where each slice starts and ends along
    // the gradient, and the band's two ends and colours. Each cut is worked out
    // once, so the slices either side of it share it exactly.
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    let bands = std::iter::once((f32::NEG_INFINITY, first.at, first.color, first.color))
        .chain(stops.windows(2).map(|p| (p[0].at, p[1].at, p[0].color, p[1].color)))
        .chain(std::iter::once((last.at, f32::INFINITY, last.color, last.color)));
    let mut slices: Vec<(f32, f32, Band)> = Vec::new();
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
            Vertex { pos, color, amp: if flat { [0.0; 4] } else { amp(color) } }
        };
        let polygon: Vec<Vertex> =
            outline.iter().copied().filter(|&(_, t)| t >= lo && t <= hi).map(corner).collect();
        triangles.extend(fan(&polygon));
    }
    triangles
}

/// A band of a gradient: from colour `from` at `a` along it to `to` at `b`.
#[derive(Clone, Copy)]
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

/// A convex polygon's triangles, fanned from its first corner. Nothing for fewer
/// than three corners.
fn fan(polygon: &[Vertex]) -> Vec<Vertex> {
    (1..polygon.len().saturating_sub(1)).flat_map(|i| [polygon[0], polygon[i], polygon[i + 1]]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::mix_premultiplied;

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

    #[test]
    fn the_dither_is_half_an_srgb_step() {
        // Mid grey: linear 0.25, about sRGB 0.5, where a step of 1/255 in sRGB is
        // about 2·0.5/255 in linear; half of that.
        let a = amp([0.25, 0.25, 0.25, 1.0]);
        assert!((a[0] - 0.5 / 255.0).abs() < 1e-7 && a[3] == 0.0);
        assert_eq!(amp([0.0; 4]), [0.0; 4]);
    }
}
