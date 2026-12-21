//! Gradients, and what both writers need of one.

use kurbo::Point;

use crate::Rgba;

/// The most stops made.
const MOST: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    /// Along the gradient: 0 its start, 1 its end; it may be past either.
    pub at: f64,
    pub color: Rgba,
}

/// Which way a gradient runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Along {
    Line {
        from: Point,
        to: Point,
    },
    /// Out from `center` to an ellipse's `radii`.
    Rings {
        center: Point,
        radii: (f64, f64),
    },
    /// Clockwise round `center`, from this many degrees past straight up.
    Turn {
        center: Point,
        from: f64,
    },
}

/// A gradient in the units of what's drawn in it. Its colours mix premultiplied,
/// as CSS's.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    pub along: Along,
    pub stops: Vec<Stop>,
    pub repeating: bool,
}

fn mix(a: Rgba, b: Rgba, k: f64) -> Rgba {
    let (aa, ba) = (f64::from(a[3]) / 255.0, f64::from(b[3]) / 255.0);
    let alpha = aa + (ba - aa) * k;
    if alpha <= 0.0 {
        return [0; 4];
    }
    let part = |i: usize| {
        let (x, y) = (f64::from(a[i]) * aa, f64::from(b[i]) * ba);
        ((x + (y - x) * k) / alpha).round().clamp(0.0, 255.0) as u8
    };
    [part(0), part(1), part(2), (alpha * 255.0).round() as u8]
}

impl Gradient {
    /// Its colour `at` along it.
    pub fn color(&self, at: f64) -> Rgba {
        let (Some(first), Some(last)) = (self.stops.first(), self.stops.last()) else { return [0; 4] };
        let run = last.at - first.at;
        let at = if self.repeating && run > 1e-9 { first.at + (at - first.at).rem_euclid(run) } else { at };
        if at < first.at {
            return first.color;
        }
        for pair in self.stops.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if at < b.at {
                return mix(a.color, b.color, (at - a.at) / (b.at - a.at).max(1e-12));
            }
        }
        last.color
    }

    /// Its stops, with more where the colours' alpha changes: formats mix colours
    /// not premultiplied, which goes through grey on the way to transparent.
    pub(crate) fn even(&self) -> Vec<Stop> {
        let mut out: Vec<Stop> = Vec::with_capacity(self.stops.len());
        for (i, s) in self.stops.iter().enumerate() {
            if let Some(a) = i.checked_sub(1).map(|i| self.stops[i])
                && a.color[3] != s.color[3]
                && s.at > a.at
                && out.len() < MOST
            {
                // At a fully clear end, the colour is its neighbour's.
                let clear = |c: Rgba, by: Rgba| if c[3] == 0 { [by[0], by[1], by[2], 0] } else { c };
                let (from, to) = (clear(a.color, s.color), clear(s.color, a.color));
                if let Some(l) = out.last_mut().filter(|l| l.color[3] == 0) {
                    l.color = from;
                }
                if from[..3] != to[..3] {
                    const MORE: u32 = 8;
                    out.extend((1..MORE).map(|k| {
                        let k = f64::from(k) / f64::from(MORE);
                        Stop { at: a.at + (s.at - a.at) * k, color: mix(from, to, k) }
                    }));
                }
                out.push(Stop { color: to, ..*s });
                continue;
            }
            out.push(*s);
        }
        out
    }

    /// Its stops from 0 to 1, and where those are along it. `None` for one with
    /// no colours.
    pub(crate) fn fitted(&self) -> Option<(Vec<Stop>, f64, f64)> {
        let stops = self.even();
        let (mut from, mut to) = (stops.first()?.at, stops.last()?.at);
        if to - from < 1e-6 {
            (from, to) = (from - 1.0, to + 1.0);
        }
        // Rings start at their middle.
        if matches!(self.along, Along::Rings { .. }) {
            from = 0.0;
            to = to.max(1e-6);
        }
        let mut fitted: Vec<Stop> = Vec::with_capacity(stops.len() + 1);
        if stops[0].at < from {
            fitted.push(Stop { at: 0.0, color: self.color(from) });
        }
        fitted.extend(
            stops.iter().filter(|s| s.at >= from).map(|s| Stop { at: (s.at - from) / (to - from), ..*s }),
        );
        fitted.iter_mut().for_each(|s| s.at = s.at.clamp(0.0, 1.0));
        Some((fitted, from, to))
    }

    /// A repeating gradient of rings as one that doesn't, out to `reach` along it.
    pub(crate) fn unrolled(&self, reach: f64) -> Gradient {
        let (Some(first), Some(last)) = (self.stops.first(), self.stops.last()) else { return self.clone() };
        let run = last.at - first.at;
        if !self.repeating || run < 1e-9 {
            return Gradient { repeating: false, ..self.clone() };
        }
        let mut stops = vec![Stop { at: 0.0, color: self.color(0.0) }];
        let mut turn = ((0.0 - first.at) / run).floor();
        'all: loop {
            for s in &self.stops {
                let at = s.at + turn * run;
                if at > reach || stops.len() >= MOST {
                    break 'all;
                }
                if at > 0.0 {
                    stops.push(Stop { at, color: s.color });
                }
            }
            turn += 1.0;
        }
        Gradient { stops, repeating: false, ..self.clone() }
    }
}

/// How far along rings the farthest corner of `r` is.
pub(crate) fn farthest(r: kurbo::Rect, center: Point, radii: (f64, f64)) -> f64 {
    let x = (r.x0 - center.x).abs().max((r.x1 - center.x).abs()) / radii.0.max(1e-6);
    let y = (r.y0 - center.y).abs().max((r.y1 - center.y).abs()) / radii.1.max(1e-6);
    x.hypot(y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba = [255, 0, 0, 255];
    const CLEAR: Rgba = [0, 0, 0, 0];

    fn line(stops: Vec<Stop>, repeating: bool) -> Gradient {
        Gradient { along: Along::Line { from: Point::ZERO, to: Point::new(100.0, 0.0) }, stops, repeating }
    }

    #[test]
    fn fading_out_keeps_its_colour() {
        let g = line(vec![Stop { at: 0.0, color: RED }, Stop { at: 1.0, color: CLEAR }], false);
        assert_eq!(g.color(0.5), [255, 0, 0, 128]);
        let (stops, from, to) = g.fitted().unwrap();
        assert_eq!((from, to), (0.0, 1.0));
        assert_eq!(stops.last().unwrap().color, [255, 0, 0, 0], "not through grey");
        assert_eq!(stops.len(), 2);
    }

    #[test]
    fn stops_past_the_ends_are_fitted_between_them() {
        let g = line(vec![Stop { at: -1.0, color: RED }, Stop { at: 3.0, color: [0, 0, 255, 255] }], false);
        let (stops, from, to) = g.fitted().unwrap();
        assert_eq!((from, to, stops[0].at, stops[1].at), (-1.0, 3.0, 0.0, 1.0));
        // Rings have nothing before their middle.
        let g = Gradient { along: Along::Rings { center: Point::ZERO, radii: (1.0, 1.0) }, ..g };
        let (stops, from, to) = g.fitted().unwrap();
        assert_eq!((from, to, stops[0].at), (0.0, 3.0, 0.0));
        assert_eq!(stops[0].color, [191, 0, 64, 255]);
    }

    #[test]
    fn a_repeating_one_starts_over() {
        let blue = [0, 0, 255, 255];
        let g = line(vec![Stop { at: 0.2, color: RED }, Stop { at: 0.4, color: blue }], true);
        assert_eq!(g.color(0.25), g.color(0.45));
        assert_eq!(g.color(0.15), g.color(0.35));
        let u = g.unrolled(1.0);
        for at in [0.05, 0.11, 0.33, 0.77, 0.95] {
            assert_eq!(u.color(at), g.color(at), "{at}");
        }
    }
}
