//! The Mandelbrot set: which points are in it, and how fast the others leave.

/// Where the picture looks: the point at its middle, and how much of the plane it's
/// tall.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub tall: f64,
}

/// The whole set.
pub const WHOLE: View = View { x: -0.65, y: 0.0, tall: 2.6 };

/// The closest look: past this, neighbouring pixels are the same number.
const CLOSEST: f64 = 1e-12;
const FURTHEST: f64 = 8.0;

/// A point this far out (squared) has left. Further than it needs to be, which makes
/// the bands of colour run smoothly into each other.
const AWAY: f64 = 65536.0;

impl View {
    /// How much larger things are than in the [`WHOLE`] picture.
    pub fn magnification(&self) -> f64 {
        WHOLE.tall / self.tall
    }

    /// The point at pixel (`x`, `y`) of a `w` × `h` picture.
    pub fn point(&self, x: f64, y: f64, w: u32, h: u32) -> (f64, f64) {
        let pixel = self.tall / f64::from(h);
        (self.x + (x - f64::from(w) / 2.0) * pixel, self.y + (y - f64::from(h) / 2.0) * pixel)
    }

    /// Seen `by` times as tall, with the point at pixel (`x`, `y`) staying there.
    pub fn zoomed(&self, by: f64, x: f64, y: f64, w: u32, h: u32) -> View {
        let tall = (self.tall * by).clamp(CLOSEST, FURTHEST);
        let (px, py) = self.point(x, y, w, h);
        let by = tall / self.tall;
        View { x: px + (self.x - px) * by, y: py + (self.y - py) * by, tall }.kept()
    }

    /// Moved so that what was at one pixel is (`dx`, `dy`) pixels from there.
    pub fn moved(&self, dx: f64, dy: f64, h: u32) -> View {
        let pixel = self.tall / f64::from(h);
        View { x: self.x - dx * pixel, y: self.y - dy * pixel, ..*self }.kept()
    }

    /// Kept to where there's something to see.
    fn kept(self) -> View {
        View { x: self.x.clamp(-2.5, 1.5), y: self.y.clamp(-2.0, 2.0), ..self }
    }

    /// How many steps to give a point before taking it to be in the set: more, the
    /// closer the look, as the edge gets finer.
    pub fn steps(&self) -> u32 {
        256 + (96.0 * self.magnification().log2().max(0.0)) as u32
    }
}

/// How many steps of z² + c it takes the point (`cx`, `cy`) to leave, with the
/// fraction that makes neighbours differ smoothly. `None` if it hasn't by `most`.
///
/// Kept out of the loop over pixels: folded into it, it takes 1.5 times as long on a
/// Pi 4.
#[inline(never)]
pub fn escape(cx: f64, cy: f64, most: u32) -> Option<f64> {
    // The two largest parts, which take the longest to find out about, are shapes
    // with formulas.
    let y2 = cy * cy;
    let q = (cx - 0.25) * (cx - 0.25) + y2;
    if q * (q + (cx - 0.25)) <= 0.25 * y2 || (cx + 1.0) * (cx + 1.0) + y2 <= 0.0625 {
        return None;
    }
    let (mut x, mut y) = (0.0, 0.0);
    // A point that comes back to where it's been goes round for ever: compare with
    // one it passed, taking a new one now and then.
    let (mut old_x, mut old_y, mut next) = (0.0, 0.0, 32);
    for n in 0..most {
        let (xx, yy) = (x * x, y * y);
        if xx + yy > AWAY {
            return Some(f64::from(n) + 1.0 - ((xx + yy).ln() / 2.0).log2());
        }
        y = 2.0 * x * y + cy;
        x = xx - yy + cx;
        if x == old_x && y == old_y {
            return None;
        }
        if n == next {
            (old_x, old_y, next) = (x, y, next * 2);
        }
    }
    None
}

/// The colours, round and round: each one's place, from 0 to 1, and its red, green
/// and blue.
const COLOURS: [(f64, [f64; 3]); 6] = [
    (0.0, [0.0, 7.0, 100.0]),
    (0.16, [32.0, 107.0, 203.0]),
    (0.42, [237.0, 255.0, 255.0]),
    (0.6425, [255.0, 170.0, 0.0]),
    (0.8575, [60.0, 12.0, 30.0]),
    (1.0, [0.0, 7.0, 100.0]),
];

/// The colours worked out ahead, as [`Palette::colour`] looks them up.
pub struct Palette(Vec<[u8; 4]>);

impl Palette {
    const LEN: usize = 2048;

    pub fn new() -> Palette {
        let at = |i: usize| {
            let t = i as f64 / Palette::LEN as f64;
            let k = COLOURS.iter().rposition(|c| c.0 <= t).unwrap_or(0).min(COLOURS.len() - 2);
            let ((from, a), (to, b)) = (COLOURS[k], COLOURS[k + 1]);
            let part = (t - from) / (to - from);
            let mix = |c: usize| (a[c] + (b[c] - a[c]) * part).round() as u8;
            [mix(0), mix(1), mix(2), 255]
        };
        Palette((0..Palette::LEN).map(at).collect())
    }

    /// The colour of a point that left after `steps`: black for one that didn't.
    pub fn colour(&self, steps: Option<f64>) -> [u8; 4] {
        // The first bands are far apart and later ones crowd together, so go round
        // more slowly the further along.
        match steps {
            Some(n) => self.0[((n.max(0.0).sqrt() * 0.14).fract() * Palette::LEN as f64) as usize],
            None => [0, 0, 0, 255],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_known_to_be_in_and_out() {
        for (x, y) in [(0.0, 0.0), (-1.0, 0.0), (0.25, 0.0), (-2.0, 0.0), (0.0, 1.0), (-1.7548776662, 0.0)] {
            assert_eq!(escape(x, y, 1000), None, "({x}, {y})");
        }
        for (x, y) in [(0.3, 0.0), (1.0, 1.0), (-2.01, 0.0), (0.0, 1.01), (-0.75, 0.01)] {
            assert!(escape(x, y, 1000).is_some(), "({x}, {y})");
        }
        // Further out leaves sooner, smoothly.
        let (a, b, c) = (escape(0.5, 0.5, 99), escape(0.501, 0.5, 99), escape(1.5, 0.5, 99));
        assert!((a.unwrap() - b.unwrap()).abs() < 0.1 && a > c, "{a:?} {b:?} {c:?}");
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let v = View { x: -0.7, y: 0.2, tall: 0.5 };
        let before = v.point(30.0, 70.0, 200, 100);
        let after = v.zoomed(0.25, 30.0, 70.0, 200, 100);
        assert_eq!(after.tall, 0.125);
        let now = after.point(30.0, 70.0, 200, 100);
        assert!((before.0 - now.0).abs() < 1e-12 && (before.1 - now.1).abs() < 1e-12);
        // Only so far, either way.
        assert_eq!(v.zoomed(1e-20, 0.0, 0.0, 200, 100).tall, CLOSEST);
        assert_eq!(v.zoomed(1e9, 0.0, 0.0, 200, 100).tall, FURTHEST);
    }

    #[test]
    fn dragging_moves_the_picture_with_the_pointer() {
        let v = WHOLE;
        let before = v.point(10.0, 10.0, 200, 100);
        let now = v.moved(5.0, -3.0, 100).point(15.0, 7.0, 200, 100);
        assert!((before.0 - now.0).abs() < 1e-12 && (before.1 - now.1).abs() < 1e-12);
    }

    #[test]
    fn colours_go_round_without_a_seam() {
        let p = Palette::new();
        assert_eq!(p.0[0], [0, 7, 100, 255]);
        let far = |a: [u8; 4], b: [u8; 4]| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
        assert!((0..Palette::LEN).all(|i| far(p.0[i], p.0[(i + 1) % Palette::LEN]) < 4));
        assert_eq!(p.colour(None), [0, 0, 0, 255]);
    }
}
