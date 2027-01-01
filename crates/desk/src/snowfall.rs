//! Where falling snow lands on windows (epic #285).
//!
//! Snow keeps no state: each flake's place is a formula of its number and the
//! time ([`crate::background::Flake`], mirroring `particles.wgsl`). So a flake
//! lands on a window when its centre is above the window's top edge at one step's
//! time and at or below it at the next, where nothing higher covers the edge.
//! It then goes on falling behind the window, which hides it: landing only adds
//! snow to the window's cap ([`crate::snowcap::Cap`]).
//!
//! Snow is drawn under every window, so where another window's rectangle holds
//! the line just over an edge, a flake there is either under that window (one
//! above) or already behind it (one below, which it fell or drifted behind): it
//! can't land. So an edge is open only where no other window, and nothing else
//! above it (the menu bar), is.

use crate::background::{Descent, Flake, PARTICLE_PERIOD, Particles};

/// Square logical pixels of settled snow a flake of radius 1 logical pixel makes
/// (it goes with the radius squared). At medium density and speed a window's cap
/// is half full in about three minutes and nearly full in six; light and slow
/// takes half an hour, heavy and fast under two minutes (`drag-bench --fill`).
pub const SETTLE: f32 = 0.5;

/// The longest step landing looks across, seconds of snow: longer ones (the time
/// wrapping round, a jump) land nothing.
const LONGEST_STEP: f32 = 1.0;

/// The shortest, seconds of snow: shorter steps wait to be part of a longer one.
/// Looking costs the Pi 4 about 0.3 ms with heavy snow at 3440x1440, so not every
/// frame; a flake sways at most about 5 px across in a step this long, which is
/// all a landing's place can be out by.
pub const SHORTEST_STEP: f32 = 0.25;

/// A window's top edge, where snow can land, logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Edge<K> {
    pub key: K,
    /// The window's left edge and top.
    pub x: f32,
    pub y: f32,
    /// Where along it snow can land, screen x from and to: the window's width
    /// less where other windows, or anything above it, hold the line just over
    /// the edge.
    pub open: Vec<[f32; 2]>,
}

impl<K> Edge<K> {
    /// The top edge of a window at `x`, `y`, `w` wide, with `over` (screen x from
    /// and to) closing it.
    pub fn new(key: K, x: f32, y: f32, w: f32, over: impl IntoIterator<Item = [f32; 2]>) -> Edge<K> {
        let mut open = vec![[x, x + w]];
        for [a, b] in over {
            open = open
                .into_iter()
                .flat_map(|[l, r]| [[l, r.min(a)], [l.max(b), r]])
                .filter(|[l, r]| r > l)
                .collect();
        }
        Edge { key, x, y, open }
    }

    fn holds(&self, x: f32) -> bool {
        self.open.iter().any(|[l, r]| (*l..*r).contains(&x))
    }
}

/// A flake landing: on which edge (its index), how far along from the window's
/// left edge, and how much snow, square logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landing {
    pub edge: usize,
    pub x: f32,
    pub area: f32,
}

/// The flakes, kept between steps, and where they were at the last step.
#[derive(Debug, Default)]
pub struct Snowfall {
    flakes: Vec<(Flake, Descent)>,
    /// What `flakes` were made for: the scale and the screen's height.
    made_for: (f32, f32),
    last: Option<f32>,
    /// Each flake's centre's distance down the screen at `last`.
    ys: Vec<f32>,
    /// The last step's `ys`, kept to fill in again.
    was: Vec<f32>,
}

impl Snowfall {
    /// Forget the last step: the next lands nothing (after a pause in which the
    /// windows moved, say).
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Move on to `snow`'s time, on a screen of `size` physical pixels at `scale`,
    /// adding to `out` the flakes that crossed one of `edges` since the last step.
    pub fn step<K>(
        &mut self,
        snow: Particles,
        scale: f32,
        size: (u32, u32),
        edges: &[Edge<K>],
        out: &mut Vec<Landing>,
    ) {
        let (vw, vh) = (size.0 as f32, size.1 as f32);
        // As many flakes as the renderer draws, at the time it draws them.
        let n = snow.count(vw / scale, vh / scale) as usize;
        if self.flakes.len() != n || self.made_for != (scale, vh) {
            self.flakes = (0..n as u32)
                .map(|i| {
                    let f = Flake::new(i, scale);
                    (f, f.descent(vh))
                })
                .collect();
            self.made_for = (scale, vh);
            self.last = None;
        }
        let now = snow.time.rem_euclid(PARTICLE_PERIOD);
        if self.last.is_some_and(|then| now > then && now - then < SHORTEST_STEP) {
            return;
        }
        let then = self.last.replace(now);
        // Where each flake is now; where it was is what this was last time.
        std::mem::swap(&mut self.ys, &mut self.was);
        self.ys.clear();
        self.ys.extend(self.flakes.iter().map(|(_, d)| d.y(now)));
        let Some(then) = then else { return };
        if !(now > then && now - then <= LONGEST_STEP) || edges.is_empty() {
            return;
        }
        // Edges by top, physical pixels, to find those a fall crosses.
        let mut tops: Vec<(f32, usize)> = edges.iter().enumerate().map(|(i, e)| (e.y * scale, i)).collect();
        tops.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (highest, lowest) = (tops[0].0, tops[tops.len() - 1].0);
        for (((f, _), &from), &to) in self.flakes.iter().zip(&self.was).zip(&self.ys) {
            // Above every edge still, or below them all already; or wrapping round
            // from the bottom to the top, which crosses nothing.
            if to < highest || from >= lowest || to < from {
                continue;
            }
            // The first edge below where it was; it crossed that and any others
            // down to where it is.
            let first = tops.partition_point(|(y, _)| *y <= from);
            if tops.get(first).is_none_or(|(y, _)| *y > to) {
                continue;
            }
            let last = first + tops[first..].partition_point(|(y, _)| *y <= to);
            let x = f.x(now, vw) / scale;
            let r = f.radius / scale;
            // The highest edge it crosses that's open there: it lands on that one,
            // and falls behind the window, so not on any below.
            if let Some(&(_, i)) = tops[first..last].iter().find(|(_, i)| edges[*i].holds(x)) {
                out.push(Landing { edge: i, x: x - edges[i].x, area: SETTLE * r * r });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::Flake;

    const SCREEN: (u32, u32) = (1440, 900);

    fn snow(time: f32) -> Particles {
        Particles { time, per_megapixel: 260.0 }
    }

    /// Steps of `dt` from `from` to `to`, gathering the landings.
    fn fall<K>(s: &mut Snowfall, edges: &[Edge<K>], from: f32, to: f32, dt: f32) -> Vec<Landing> {
        let mut out = Vec::new();
        let mut t = from;
        while t <= to {
            s.step(snow(t), 1.0, SCREEN, edges, &mut out);
            t += dt;
        }
        out
    }

    #[test]
    fn an_edge_is_open_where_nothing_covers_it() {
        let e = Edge::new((), 100.0, 50.0, 300.0, [[0.0, 150.0], [200.0, 250.0], [380.0, 900.0]]);
        assert_eq!(e.open, vec![[150.0, 200.0], [250.0, 380.0]]);
        assert!(e.holds(160.0) && !e.holds(120.0) && !e.holds(220.0) && !e.holds(390.0));
        assert_eq!(Edge::new((), 0.0, 0.0, 10.0, [[-5.0, 20.0]]).open, Vec::<[f32; 2]>::new());
    }

    #[test]
    fn flakes_land_where_they_cross_the_edge() {
        let edges = [Edge::new("w", 200.0, 400.0, 600.0, [])];
        let mut s = Snowfall::default();
        let out = fall(&mut s, &edges, 10.0, 20.0, 1.0 / 15.0);
        assert!(out.len() > 20, "ten seconds of snow on a 600 px edge: {}", out.len());
        for l in &out {
            assert_eq!(l.edge, 0);
            assert!((0.0..600.0).contains(&l.x), "along the window: {}", l.x);
            assert!(l.area > 0.0 && l.area <= SETTLE * 3.6 * 3.6 + 1e-3);
        }
        // Each landing really is a flake crossing the edge then: one whose centre
        // is just below it now and was above it a step ago.
        let n = snow(0.0).count(1440.0, 900.0);
        let mut s = Snowfall::default();
        let (then, now) = (12.0, 12.0 + SHORTEST_STEP);
        let mut out = Vec::new();
        s.step(snow(then), 1.0, SCREEN, &edges, &mut out);
        s.step(snow(now), 1.0, SCREEN, &edges, &mut out);
        let crossing: Vec<u32> = (0..n)
            .filter(|&i| {
                let f = Flake::new(i, 1.0);
                let x = f.x(now, 1440.0);
                f.y(then, 900.0) < 400.0 && f.y(now, 900.0) >= 400.0 && (200.0..800.0).contains(&x)
            })
            .collect();
        assert_eq!(out.len(), crossing.len());
    }

    #[test]
    fn a_step_of_no_time_or_a_wrap_lands_nothing() {
        let edges = [Edge::new((), 0.0, 400.0, 1440.0, [])];
        let mut s = Snowfall::default();
        let mut out = Vec::new();
        s.step(snow(5.0), 1.0, SCREEN, &edges, &mut out);
        s.step(snow(5.0), 1.0, SCREEN, &edges, &mut out);
        assert!(out.is_empty(), "paused snow");
        s.step(snow(PARTICLE_PERIOD - 0.01), 1.0, SCREEN, &edges, &mut out);
        s.step(snow(PARTICLE_PERIOD + 0.05), 1.0, SCREEN, &edges, &mut out);
        assert!(out.is_empty(), "the time wrapping round");
        s.reset();
        s.step(snow(30.0), 1.0, SCREEN, &edges, &mut out);
        assert!(out.is_empty(), "the first step after a reset");
    }

    #[test]
    fn short_steps_wait_to_make_a_longer_one() {
        let edges = [Edge::new((), 0.0, 400.0, 1440.0, [])];
        let mut s = Snowfall::default();
        let mut out = Vec::new();
        s.step(snow(10.0), 1.0, SCREEN, &edges, &mut out);
        let mut t = 10.0;
        while t + 1.0 / 30.0 < 10.0 + SHORTEST_STEP {
            t += 1.0 / 30.0;
            s.step(snow(t), 1.0, SCREEN, &edges, &mut out);
        }
        assert!(out.is_empty(), "nothing looked at yet");
        // As much snow lands at 30 steps a second as at four.
        let total = |dt: f32| fall(&mut Snowfall::default(), &edges, 10.0, 70.0, dt).len() as f32;
        let (fine, coarse) = (total(1.0 / 30.0), total(SHORTEST_STEP));
        assert!((fine / coarse - 1.0).abs() < 0.1, "{fine} against {coarse}");
    }

    #[test]
    fn snow_lands_on_the_higher_of_two_windows_and_not_where_one_covers_another() {
        // The lower window (drawn first) sits under the upper one's left half;
        // its top edge at 300 is covered from 0 to 500.
        let edges = [
            Edge::new("lower", 0.0, 300.0, 1000.0, [[0.0, 500.0]]),
            Edge::new("upper", 0.0, 200.0, 500.0, []),
        ];
        let mut s = Snowfall::default();
        let out = fall(&mut s, &edges, 10.0, 40.0, 1.0 / 15.0);
        let on = |e: usize| out.iter().filter(move |l| l.edge == e);
        assert!(on(0).count() > 10 && on(1).count() > 10);
        assert!(on(0).all(|l| l.x >= 500.0), "not under the upper window");
        assert!(on(1).all(|l| l.x < 500.0));
    }

    #[test]
    fn scale_lands_snow_in_logical_pixels() {
        let edge = |s: f32| [Edge::new((), 100.0, 400.0, 600.0, [])].map(|e| (e, s));
        let mut out = Vec::new();
        for (scale, size) in [(1.0, (1440, 900)), (2.0, (2880, 1800))] {
            let [(e, _)] = edge(scale);
            let mut s = Snowfall::default();
            let mut t = 10.0;
            let mut got = Vec::new();
            while t < 70.0 {
                s.step(snow(t), scale, size, std::slice::from_ref(&e), &mut got);
                t += 1.0 / 15.0;
            }
            out.push(got.iter().map(|l| l.area).sum::<f32>());
        }
        // The same snow per logical pixel, so about the same amount lands.
        let ratio = out[1] / out[0];
        assert!((0.7..1.4).contains(&ratio), "{out:?}");
    }

    #[test]
    fn a_cap_fills_in_minutes_at_medium_density() {
        use crate::snowcap::{Cap, MAX_HEIGHT};
        let edges = [Edge::new((), 300.0, 300.0, 800.0, [])];
        let mut cap = Cap::new(800.0);
        let (mut s, mut shed, mut out) = (Snowfall::default(), Vec::new(), Vec::new());
        let mut t = 0.0;
        let full = 0.9 * MAX_HEIGHT * 800.0;
        while cap.area() < full && t < 900.0 {
            out.clear();
            s.step(snow(t), 1.0, SCREEN, &edges, &mut out);
            for l in &out {
                cap.land(l.x, l.area, &mut shed);
            }
            t += 1.0 / 15.0;
        }
        assert!((240.0..600.0).contains(&t), "full after {t} s");
    }
}
