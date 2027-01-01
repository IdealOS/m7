//! Pie menus' geometry: rings of wedges about a point, each big enough for its
//! label. The desktop's Apps menu is one with the `desktop.pie_menu` setting on
//! (see `desktop/pie.rs`, which draws it and follows the pointer).
//!
//! Angles are in radians, clockwise from straight up. Labels are level text, so
//! one at the top of a ring needs a wider wedge than one at its side: a ring grows
//! until the four corners of every label are inside its own wedge.

use std::f32::consts::{PI, TAU};

/// The hole in the middle of a pie: nothing's chosen there.
pub const HOLE: f32 = 30.0;
/// Between a pie's ring and the ring of a slice's own items.
pub const GAP: f32 = 6.0;
/// Room about a label, at least, toward the ring's edges and its neighbours.
const PAD: f32 = 10.0;
const SIDE_PAD: f32 = 3.0;
/// The narrowest and widest wedges of a ring that doesn't go all the way round.
const STEPS: (f32, f32) = (PI / 10.0, PI / 4.0);
/// A ring this near to closing goes all the way round.
const NEARLY_ROUND: f32 = TAU * 0.85;
/// The biggest a ring gets, for more labels than anyone could aim at.
const MAX_RADIUS: f32 = 2000.0;

/// Wedges side by side round a point.
#[derive(Debug, Clone, PartialEq)]
pub struct Ring {
    pub inner: f32,
    pub outer: f32,
    /// How many wedges.
    pub count: usize,
    /// The middle of the first wedge, and from each to the next: negative where
    /// they go anticlockwise.
    first: f32,
    step: f32,
}

impl Ring {
    /// All the way round from `inner` out, the first wedge at the top.
    pub fn round(inner: f32, labels: &[(f32, f32)]) -> Ring {
        let ring =
            Ring { inner, outer: 0.0, count: labels.len(), first: 0.0, step: step_round(labels.len()) };
        ring.grown(labels, |_| None)
    }

    /// A fan from `inner` out, its middle at angle `toward`: as narrow as its
    /// labels let it be, or all the way round if there are that many. Its wedges
    /// are in reading order, left to right or down, whichever side it's on.
    pub fn fan(inner: f32, labels: &[(f32, f32)], toward: f32) -> Ring {
        let n = labels.len();
        let (least, most) = STEPS;
        if n as f32 * least >= NEARLY_ROUND {
            return Ring::round(inner, labels);
        }
        // Clockwise goes (cos, sin) across and down: down counts for more.
        let way = if toward.cos() + 2.0 * toward.sin() < 0.0 { -1.0 } else { 1.0 };
        let spread = |step: f32| (toward - way * step * (n as f32 - 1.0) / 2.0, way * step);
        let (first, step) = spread(least);
        let ring = Ring { inner, outer: 0.0, count: n, first, step };
        let fan = ring.grown(labels, |tries| {
            let step = least + tries as f32 * PI / 90.0;
            (step <= most.min(step_round(n))).then(|| spread(step))
        });
        if n as f32 * fan.step.abs() >= NEARLY_ROUND { Ring::round(inner, labels) } else { fan }
    }

    /// This ring, only as far out as its labels need, trying at each size the
    /// wedges `wedges` gives (the ring's own if it gives none).
    fn grown(mut self, labels: &[(f32, f32)], wedges: impl Fn(usize) -> Option<(f32, f32)>) -> Ring {
        let deep = labels.iter().map(|l| l.0.max(l.1)).fold(0.0, f32::max) + 2.0 * PAD;
        let mut mid = self.inner + deep / 2.0;
        loop {
            self.outer = mid + deep / 2.0;
            let mut tries = 0;
            loop {
                let wedge = wedges(tries);
                if let Some(w) = wedge {
                    (self.first, self.step) = w;
                } else if tries > 0 {
                    break;
                }
                if self.outer >= MAX_RADIUS || self.fits(mid, labels) {
                    return self;
                }
                tries += 1;
            }
            mid += 4.0;
        }
    }

    /// Whether every label, its middle `mid` out, is inside its wedge.
    fn fits(&self, mid: f32, labels: &[(f32, f32)]) -> bool {
        let half = self.step.abs() / 2.0;
        labels.iter().enumerate().all(|(i, &(w, h))| {
            let at = self.angle(i);
            let (x, y) = point(at, mid);
            let (w, h) = (w / 2.0 + SIDE_PAD, h / 2.0 + SIDE_PAD);
            let corners = [(x - w, y - h), (x + w, y - h), (x + w, y + h), (x - w, y + h)];
            corners.iter().all(|&(x, y)| turn(angle_of(x, y) - at).abs() <= half)
        })
    }

    /// The angle of the middle of wedge `i`.
    pub fn angle(&self, i: usize) -> f32 {
        self.first + i as f32 * self.step
    }

    /// The middle of wedge `i`'s label, from the ring's centre. The labels are
    /// halfway across the ring's outer part, as deep as the deepest of them.
    pub fn label_at(&self, i: usize, labels: &[(f32, f32)]) -> (f32, f32) {
        let deep = labels.iter().map(|l| l.0.max(l.1)).fold(0.0, f32::max) + 2.0 * PAD;
        point(self.angle(i), self.outer - deep / 2.0)
    }

    /// The wedge in the direction of (`x`, `y`) from the centre, however far.
    pub fn toward(&self, x: f32, y: f32) -> Option<usize> {
        let at = angle_of(x, y);
        (0..self.count).find(|&i| turn(at - self.angle(i)).abs() <= self.step.abs() / 2.0)
    }

    /// Whether it goes all the way round.
    pub fn is_round(&self) -> bool {
        self.count as f32 * self.step.abs() > TAU - 0.001
    }

    /// Wedge `i` as path data, about (`c`, `c`), `inset` in from its edges.
    pub fn wedge(&self, i: usize, c: f32, inset: f32) -> String {
        let half = self.step.abs() / 2.0;
        let at = self.angle(i);
        sector(c, self.inner + inset, self.outer - inset, at - half, at + half, inset)
    }

    /// The whole ring as path data, about (`c`, `c`). Filled even-odd.
    pub fn outline(&self, c: f32) -> String {
        let half = self.step.abs() / 2.0;
        let (a, b) = (self.first, self.angle(self.count.max(1) - 1));
        sector(c, self.inner, self.outer, a.min(b) - half, a.max(b) + half, 0.0)
    }

    /// The lines between its wedges, each as path data, about (`c`, `c`).
    pub fn dividers(&self, c: f32) -> Vec<String> {
        let lines = if self.is_round() { self.count } else { self.count.saturating_sub(1) };
        if self.count < 2 {
            return Vec::new();
        }
        (0..lines)
            .map(|i| {
                let at = self.angle(i) + self.step / 2.0;
                let ((x0, y0), (x1, y1)) = (point(at, self.inner), point(at, self.outer));
                format!("M{:.2} {:.2}L{:.2} {:.2}", c + x0, c + y0, c + x1, c + y1)
            })
            .collect()
    }
}

/// How wide each of `n` wedges is when they go all the way round.
fn step_round(n: usize) -> f32 {
    TAU / n.max(1) as f32
}

/// The point `r` out at angle `at`.
fn point(at: f32, r: f32) -> (f32, f32) {
    (r * at.sin(), -r * at.cos())
}

/// The angle of (`x`, `y`).
fn angle_of(x: f32, y: f32) -> f32 {
    x.atan2(-y)
}

/// The same angle, between -π and π.
fn turn(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

/// The part of a ring about (`c`, `c`) from `from` to `to`, its straight sides
/// moved `inset` in.
fn sector(c: f32, inner: f32, outer: f32, from: f32, to: f32, inset: f32) -> String {
    let p = |at: f32, r: f32| {
        let (x, y) = point(at, r);
        format!("{:.2} {:.2}", c + x, c + y)
    };
    if to - from > TAU - 0.001 {
        // An arc can't end where it starts, so each circle is two.
        let circle = |r: f32| format!("M{0}A{r} {r} 0 0 1 {1}A{r} {r} 0 0 1 {0}Z", p(0.0, r), p(PI, r));
        return circle(outer) + &circle(inner);
    }
    let (o, i) = ((inset / outer).asin(), (inset / inner).asin());
    let far = |a: f32, b: f32| u8::from(b - a > PI);
    format!(
        "M{}A{outer} {outer} 0 {} 1 {}L{}A{inner} {inner} 0 {} 0 {}Z",
        p(from + o, outer),
        far(from + o, to - o),
        p(to - o, outer),
        p(to - i, inner),
        far(from + i, to - i),
        p(from + i, inner),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(widths: &[f32]) -> Vec<(f32, f32)> {
        widths.iter().map(|&w| (w, 18.0)).collect()
    }

    /// Every label is inside its wedge and the ring, and pointing at it finds it.
    fn check(r: &Ring, l: &[(f32, f32)]) {
        for (i, &(w, h)) in l.iter().enumerate() {
            let (x, y) = r.label_at(i, l);
            for (sx, sy) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
                let (x, y) = (x + sx * w, y + sy * h);
                assert_eq!(r.toward(x, y), Some(i), "label {i} of {r:?}");
                let out = x.hypot(y);
                assert!(out > r.inner && out < r.outer, "label {i} is {out} out of {r:?}");
            }
        }
    }

    #[test]
    fn a_round_ring_has_its_first_wedge_at_the_top_and_goes_clockwise() {
        let l = labels(&[40.0; 4]);
        let r = Ring::round(HOLE, &l);
        assert!(r.is_round());
        assert_eq!(r.toward(0.0, -50.0), Some(0));
        assert_eq!(r.toward(50.0, 0.0), Some(1));
        assert_eq!(r.toward(0.0, 50.0), Some(2));
        assert_eq!(r.toward(-5000.0, 0.0), Some(3), "however far");
        check(&r, &l);
    }

    #[test]
    fn rings_grow_until_every_label_is_inside_its_wedge() {
        for n in 1..=30 {
            let l: Vec<_> = (0..n).map(|i| (30.0 + (i * 37 % 80) as f32, 18.0)).collect();
            check(&Ring::round(HOLE, &l), &l);
            for toward in 0..12 {
                check(&Ring::fan(120.0, &l, toward as f32 * TAU / 12.0), &l);
            }
        }
    }

    #[test]
    fn a_fan_is_about_its_direction_and_reads_across_or_down() {
        let l = labels(&[60.0; 3]);
        for i in 0..8 {
            let toward = i as f32 * TAU / 8.0;
            let r = Ring::fan(120.0, &l, toward);
            assert!(!r.is_round());
            let (x, y) = point(toward, 150.0);
            assert_eq!(r.toward(x, y), Some(1), "its middle");
            assert_eq!(r.toward(-x, -y), None, "nothing behind it");
            let ((x0, y0), (x2, y2)) = (r.label_at(0, &l), r.label_at(2, &l));
            assert!(x2 - x0 + 2.0 * (y2 - y0) > 0.0, "fan toward {toward} reads backwards");
        }
    }

    #[test]
    fn many_items_go_all_the_way_round() {
        let l = labels(&[60.0; 19]);
        let r = Ring::fan(120.0, &l, 1.0);
        assert!(r.is_round());
        assert_eq!(r.toward(0.0, -1.0), Some(0));
    }

    #[test]
    fn its_paths_can_be_drawn() {
        for n in [1, 2, 3, 19] {
            let l = labels(&vec![50.0; n]);
            for r in [Ring::round(HOLE, &l), Ring::fan(120.0, &l, 4.0)] {
                for d in [r.outline(300.0), r.wedge(0, 300.0, 3.0)] {
                    assert!(crate::paths::inline(&d).is_ok_and(|g| g.outline.is_some()), "{d}");
                }
                assert_eq!(r.dividers(300.0).len(), if r.is_round() && n > 1 { n } else { n - 1 });
                for d in r.dividers(300.0) {
                    assert!(crate::paths::inline(&d).is_ok(), "{d}");
                }
            }
        }
    }
}
