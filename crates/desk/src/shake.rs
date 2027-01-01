//! Telling a window being shaken from one being dragged (epic #285): shaking
//! knocks the snow off its top ([`crate::snowcap::Cap::shed`]).
//!
//! A shake is a sharp reversal: the window going one way fast, then back the
//! other. Each reversal along either axis is a [`Jolt`], as hard as the window was
//! going into it: a gentle wobble knocks off a little, a hard shake most, and two
//! or three hard ones the lot. A drag in one direction, however fast, and a drag
//! that stops, aren't reversals, and knock off nothing.
//!
//! The pointer's speed is measured over [`SPAN`] at least, so uneven event rates
//! (a mouse at 125 Hz, a touchpad's bursts, a stall) give the same speeds.

use std::collections::VecDeque;

/// The least time a speed is measured over, seconds.
pub const SPAN: f64 = 0.03;
/// How long a leg (one way, before a reversal) may last and still count, seconds:
/// a slow turn round isn't a shake.
pub const LONGEST_LEG: f64 = 0.6;
/// The least distance a leg goes, logical pixels: shorter is a twitch.
pub const SHORTEST_LEG: f32 = 12.0;
/// Speeds below this, logical pixels a second, are no movement either way.
pub const STILL: f32 = 120.0;
/// Going into a reversal this fast knocks off nothing, logical pixels a second...
pub const GENTLE: f32 = 250.0;
/// ...and this fast or faster, [`HARDEST_SHARE`].
pub const HARD: f32 = 1500.0;
/// The most one jolt knocks off: three hard ones leave about 4%.
pub const HARDEST_SHARE: f32 = 0.66;

/// A reversal, and what it does to the snow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Jolt {
    /// The share of the snow it knocks off, 0 to [`HARDEST_SHARE`].
    pub share: f32,
    /// Which end loses more (see [`crate::snowcap::Cap::shed`]): the snow keeps
    /// going the way the window was, so a window stopped going right throws it off
    /// its right end (1); an up-and-down shake, evenly (0).
    pub lean: f32,
    /// The window's velocity going into it, logical pixels a second: the snow
    /// leaves with it.
    pub velocity: [f32; 2],
}

/// One axis's current leg.
#[derive(Debug, Clone, Copy, Default)]
struct Leg {
    /// -1, 0 (none yet) or 1.
    dir: f32,
    /// Where and when it started.
    from: f32,
    since: f64,
    /// Its fastest speed.
    peak: f32,
    /// The velocity at that fastest moment.
    at_peak: [f32; 2],
}

/// Watches one drag's pointer for shakes.
#[derive(Debug, Default)]
pub struct Shake {
    /// Recent positions, oldest first: (seconds, x, y).
    samples: VecDeque<(f64, f32, f32)>,
    legs: [Leg; 2],
}

impl Shake {
    /// The pointer is at (`x`, `y`) at `t` seconds (from any start, but rising).
    /// Returns the jolt if this ends a leg in a sharp reversal; along both axes at
    /// once, the harder.
    pub fn moved(&mut self, t: f64, x: f32, y: f32) -> Option<Jolt> {
        self.samples.push_back((t, x, y));
        while self.samples.front().is_some_and(|(s, ..)| t - s > LONGEST_LEG) {
            self.samples.pop_front();
        }
        // The latest sample at least SPAN old: the speed over that time.
        let &(t0, x0, y0) = self.samples.iter().rev().find(|(s, ..)| t - s >= SPAN)?;
        let dt = (t - t0) as f32;
        let v = [(x - x0) / dt, (y - y0) / dt];
        let pos = [x, y];
        let mut jolt: Option<Jolt> = None;
        for axis in 0..2 {
            let leg = &mut self.legs[axis];
            let speed = v[axis].abs();
            if speed < STILL {
                continue;
            }
            let dir = v[axis].signum();
            if dir == leg.dir {
                if speed > leg.peak {
                    (leg.peak, leg.at_peak) = (speed, v);
                }
                continue;
            }
            // A turn round (or the first leg starting).
            let ended = *leg;
            *leg = Leg { dir, from: pos[axis], since: t, peak: speed, at_peak: v };
            if ended.dir == 0.0
                || t - ended.since > LONGEST_LEG
                || (pos[axis] - ended.from).abs() < SHORTEST_LEG
                || ended.peak <= GENTLE
            {
                continue;
            }
            let share = HARDEST_SHARE * ((ended.peak - GENTLE) / (HARD - GENTLE)).min(1.0);
            let lean = if axis == 0 { ended.dir } else { 0.0 };
            let j = Jolt { share, lean, velocity: ended.at_peak };
            if jolt.is_none_or(|k| j.share > k.share) {
                jolt = Some(j);
            }
        }
        jolt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pointer trace sampled every `dt` seconds for `seconds`: `at(t)` is where.
    fn trace(dt: f64, seconds: f64, at: impl Fn(f64) -> (f32, f32)) -> Vec<Jolt> {
        let mut s = Shake::default();
        let mut out = Vec::new();
        let mut t = 0.0;
        while t <= seconds {
            let (x, y) = at(t);
            out.extend(s.moved(t, x, y));
            t += dt;
        }
        out
    }

    /// Side to side, `amplitude` pixels each way, `hz` times a second.
    fn wiggle(amplitude: f32, hz: f64) -> impl Fn(f64) -> (f32, f32) {
        move |t| (500.0 + amplitude * (t * hz * std::f64::consts::TAU).sin() as f32, 300.0)
    }

    fn shed_after(jolts: &[Jolt]) -> f32 {
        1.0 - jolts.iter().map(|j| 1.0 - j.share).product::<f32>()
    }

    #[test]
    fn a_straight_drag_however_fast_is_no_shake() {
        for speed in [200.0, 1000.0, 4000.0] {
            let jolts =
                trace(1.0 / 125.0, 1.0, |t| (100.0 + speed * t as f32, 300.0 + 0.3 * speed * t as f32));
            assert!(jolts.is_empty(), "{speed}: {jolts:?}");
        }
    }

    #[test]
    fn a_drag_that_stops_or_turns_slowly_is_no_shake() {
        // Fast right, then still.
        let stop = trace(1.0 / 125.0, 1.0, |t| (100.0 + 1500.0 * t.min(0.3) as f32, 300.0));
        assert!(stop.is_empty(), "{stop:?}");
        // Out and back, a second each way: slower than a shake.
        let slow = trace(1.0 / 125.0, 2.0, |t| (100.0 + 400.0 * (1.0 - (t as f32 - 1.0).abs()), 300.0));
        assert!(slow.is_empty(), "{slow:?}");
    }

    #[test]
    fn a_gentle_wobble_knocks_off_a_little() {
        // 15 px each way, twice a second: about 190 px/s at most.
        assert!(trace(1.0 / 125.0, 2.0, wiggle(15.0, 2.0)).is_empty(), "too gentle for any");
        // 25 px, three times a second: ~470 px/s.
        let jolts = trace(1.0 / 125.0, 2.0, wiggle(25.0, 3.0));
        assert!(!jolts.is_empty());
        assert!(shed_after(&jolts) < 0.75, "a little: {}", shed_after(&jolts));
        assert!(jolts.iter().all(|j| j.share < 0.2), "{jolts:?}");
    }

    #[test]
    fn two_or_three_hard_shakes_knock_off_nearly_all() {
        // 120 px each way, three times a second: ~2260 px/s.
        let jolts = trace(1.0 / 125.0, 0.6, wiggle(120.0, 3.0));
        assert!((2..=4).contains(&jolts.len()), "{} jolts", jolts.len());
        assert!(jolts.iter().all(|j| (j.share - HARDEST_SHARE).abs() < 1e-6), "{jolts:?}");
        assert!(shed_after(&jolts[..3.min(jolts.len())]) > 0.9);
    }

    #[test]
    fn the_snow_flies_off_the_end_the_window_was_going_towards() {
        // Hard right, then back left.
        let right = trace(1.0 / 125.0, 0.5, |t| {
            let t = t as f32;
            (100.0 + if t < 0.2 { 1800.0 * t } else { 360.0 - 1800.0 * (t - 0.2) }, 300.0)
        });
        let j = right.first().expect("a jolt");
        assert_eq!(j.lean, 1.0, "off the right end");
        assert!(j.velocity[0] > 1500.0 && j.velocity[1].abs() < 1.0, "{j:?}");
        // Hard down, then back up: evenly, flying down.
        let down = trace(1.0 / 125.0, 0.5, |t| {
            let t = t as f32;
            (300.0, 100.0 + if t < 0.2 { 1800.0 * t } else { 360.0 - 1800.0 * (t - 0.2) })
        });
        let j = down.first().expect("a jolt");
        assert_eq!(j.lean, 0.0);
        assert!(j.velocity[1] > 1500.0, "{j:?}");
    }

    #[test]
    fn uneven_event_rates_see_the_same_shake() {
        let hard = |dt: f64| trace(dt, 0.6, wiggle(120.0, 3.0));
        let mouse = hard(1.0 / 125.0);
        for dt in [1.0 / 60.0, 1.0 / 240.0, 1.0 / 1000.0] {
            let other = hard(dt);
            assert_eq!(other.len(), mouse.len(), "at {dt}");
            assert!((shed_after(&other) - shed_after(&mouse)).abs() < 0.05);
        }
        // Events in bursts with gaps (a touchpad, a busy frame) still do.
        let mut s = Shake::default();
        let mut jolts = Vec::new();
        let at = wiggle(120.0, 3.0);
        for k in 0..400 {
            // Four events 2 ms apart, then a 25 ms gap.
            let t = (k / 4) as f64 * 0.033 + (k % 4) as f64 * 0.002;
            if t > 0.6 {
                break;
            }
            let (x, y) = at(t);
            jolts.extend(s.moved(t, x, y));
        }
        assert_eq!(jolts.len(), mouse.len(), "{jolts:?}");
    }

    #[test]
    fn a_twitch_is_too_short_to_count() {
        // 4 px each way, very fast (15 times a second, ~380 px/s).
        assert!(trace(1.0 / 1000.0, 1.0, wiggle(4.0, 15.0)).is_empty());
    }
}
