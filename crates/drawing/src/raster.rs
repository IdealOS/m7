//! Blurred shapes as pictures, for a PDF, which has no blur.

use kurbo::{BezPath, PathEl, Rect, Shape as _};

use crate::Pixels;

/// The most pixels along a side.
const MOST: f64 = 1024.0;
/// Rows a pixel is cut into.
const ROWS: usize = 4;

/// `path` filled in `color`, its edge fading over `blur` each way: the pixels, and
/// where they go.
pub(crate) fn blurred(path: &BezPath, even_odd: bool, color: [u8; 4], blur: f64) -> Option<(Pixels, Rect)> {
    let r = path.bounding_box().inflate(blur * 1.5, blur * 1.5);
    if !r.is_finite() || r.width() <= 0.0 || r.height() <= 0.0 {
        return None;
    }
    // What fades slowly needs few pixels.
    let scale = (6.0 / blur.max(1e-3)).min(4.0).min(MOST / r.width().max(r.height()));
    let (w, h) =
        ((r.width() * scale).ceil().max(1.0) as usize, (r.height() * scale).ceil().max(1.0) as usize);
    let (sx, sy) = (w as f64 / r.width(), h as f64 / r.height());
    let mut cover = filled(path, even_odd, |x, y| ((x - r.x0) * sx, (y - r.y0) * sy), w, h);
    // CSS's blur radius is two standard deviations; three box blurs are near enough
    // a Gaussian.
    let sigma = blur / 2.0;
    for (n, along) in [(sigma * sx, true), (sigma * sy, false)] {
        let wide = (12.0 * n * n / 3.0 + 1.0).sqrt();
        for _ in 0..3 {
            soften(&mut cover, w, h, wide, along);
        }
    }
    let alpha = f32::from(color[3]);
    let rgba = cover
        .iter()
        .flat_map(|c| [color[0], color[1], color[2], (c * alpha).round().clamp(0.0, 255.0) as u8])
        .collect();
    Some((Pixels { width: w as u32, height: h as u32, rgba }, r))
}

/// How much of each pixel of a `w` by `h` picture `path` covers, placed by `to`.
fn filled(
    path: &BezPath,
    even_odd: bool,
    to: impl Fn(f64, f64) -> (f64, f64),
    w: usize,
    h: usize,
) -> Vec<f32> {
    // Its lines, each with which way it goes.
    let mut lines: Vec<((f64, f64), (f64, f64))> = Vec::new();
    let (mut start, mut at) = ((0.0, 0.0), (0.0, 0.0));
    let tolerance = {
        let (a, b) = (to(0.0, 0.0), to(1.0, 0.0));
        0.1 / (b.0 - a.0).abs().max(1e-6)
    };
    kurbo::flatten(path.iter(), tolerance, |el| match el {
        PathEl::MoveTo(p) => {
            lines.push((at, start));
            start = to(p.x, p.y);
            at = start;
        }
        PathEl::LineTo(p) => {
            let p = to(p.x, p.y);
            lines.push((at, p));
            at = p;
        }
        _ => {
            lines.push((at, start));
            at = start;
        }
    });
    lines.push((at, start));
    let mut out = vec![0.0f32; w * h];
    let mut crossings: Vec<(f64, i32)> = Vec::new();
    for row in 0..h * ROWS {
        let y = (row as f64 + 0.5) / ROWS as f64;
        crossings.clear();
        for &(a, b) in &lines {
            if (a.1 <= y) != (b.1 <= y) {
                let x = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
                crossings.push((x, if b.1 > a.1 { 1 } else { -1 }));
            }
        }
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding = 0;
        let out = &mut out[row / ROWS * w..][..w];
        for pair in crossings.windows(2) {
            winding += pair[0].1;
            let inside = if even_odd { winding % 2 != 0 } else { winding != 0 };
            let (from, to) = (pair[0].0.max(0.0), pair[1].0.min(w as f64));
            if !inside || to <= from {
                continue;
            }
            for (x, c) in out.iter_mut().enumerate().take(to.ceil() as usize).skip(from as usize) {
                let part = (to.min(x as f64 + 1.0) - from.max(x as f64)).max(0.0);
                *c += part as f32 / ROWS as f32;
            }
        }
    }
    out
}

/// A box blur `wide` pixels across, along rows or columns.
fn soften(cover: &mut [f32], w: usize, h: usize, wide: f64, along: bool) {
    let (n, lines, step, next) = if along { (w, h, 1, w) } else { (h, w, w, 1) };
    let half = ((wide - 1.0) / 2.0).max(0.0);
    let (whole, part) = (half as usize, (half.fract()) as f32);
    let total = 1.0 + 2.0 * whole as f32 + 2.0 * part;
    let mut line = vec![0.0f32; n];
    for l in 0..lines {
        for (i, v) in line.iter_mut().enumerate() {
            *v = cover[l * next + i * step];
        }
        let get = |i: isize| if i < 0 || i as usize >= n { 0.0 } else { line[i as usize] };
        let whole = whole as isize;
        let mut sum: f32 = (-whole..=whole).map(get).sum();
        for i in 0..n as isize {
            let edge = part * (get(i - whole - 1) + get(i + whole + 1));
            cover[l * next + i as usize * step] = (sum + edge) / total;
            sum += get(i + whole + 1) - get(i - whole);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blurred_box_is_solid_inside_half_at_its_edge_and_gone_past_it() {
        let b = Rect::new(0.0, 0.0, 100.0, 60.0).to_path(0.1);
        let (p, at) = blurred(&b, false, [10, 20, 30, 200], 12.0).unwrap();
        let alpha = |x: f64, y: f64| {
            let px = ((x - at.x0) / at.width() * f64::from(p.width)) as usize;
            let py = ((y - at.y0) / at.height() * f64::from(p.height)) as usize;
            p.rgba[(py * p.width as usize + px) * 4 + 3]
        };
        assert_eq!(p.rgba[..3], [10, 20, 30]);
        assert!(alpha(50.0, 30.0) >= 198, "{}", alpha(50.0, 30.0));
        assert!((80..=120).contains(&alpha(0.5, 30.0)), "{}", alpha(0.5, 30.0));
        assert!(alpha(-14.0, 30.0) <= 4, "{}", alpha(-14.0, 30.0));
    }

    #[test]
    fn a_hole_stays_empty() {
        let mut b = Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
        b.extend(Rect::new(20.0, 20.0, 80.0, 80.0).to_path(0.1).iter());
        let c = filled(&b, true, |x, y| (x, y), 100, 100);
        assert_eq!((c[50 * 100 + 50], c[50 * 100 + 10]), (0.0, 1.0));
        assert_eq!(filled(&b, false, |x, y| (x, y), 100, 100)[50 * 100 + 50], 1.0);
    }
}
