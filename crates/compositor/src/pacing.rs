//! When to start drawing a frame, so it's drawn from the newest input that still
//! reaches the screen in time (the `display.late_input` setting, `--late-input`).
//!
//! Drawn as soon as something changed, a frame is ready early and waits for its
//! vblank, while the pointer it was drawn from moves on. [`Pacer::start`] says how
//! long to wait first: until the frame's vblank, less what recent frames cost and
//! some slack.
//!
//! With `display.gpu_overlap` on nobody waits for the GPU, so its share of the cost
//! isn't known. What is, is whether a frame made the vblank it was drawn for
//! ([`Pacer::shown`]): the slack starts big, grows a lot when a frame that waited
//! misses its vblank, and shrinks a little with each frame in time, slowly near where
//! one missed before. (One that didn't wait and is late was slow, not started too
//! late.) Once cost and slack fill a refresh, frames start at once, as without the
//! pacer.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Frames whose cost is remembered: about half a second of a drag.
const REMEMBERED: usize = 32;
/// Frames to have seen before predicting the next.
const ENOUGH: usize = 4;
/// What's always left over, for the wake-up and the commit.
const MARGIN: Duration = Duration::from_millis(2);
/// How much slack shrinks after a frame that was in time, and near one that wasn't.
const EASE: Duration = Duration::from_micros(200);
const EASE_NEAR: Duration = Duration::from_micros(10);
/// How near is near.
const NEAR: Duration = Duration::from_millis(2);
/// Refreshes since the last flip past which the next vblank is only a guess (the
/// real refresh rate isn't a whole number).
const RECENT: u32 = 8;

#[derive(Debug)]
pub struct Pacer {
    period: Duration,
    costs: VecDeque<Duration>,
    slack: Duration,
    /// The slack with which a frame last missed its vblank.
    late_at: Option<Duration>,
    /// The vblank the frame queued last was drawn for, and whether it had waited.
    aimed: Option<(Instant, bool)>,
}

impl Pacer {
    pub fn new(refresh_hz: u32) -> Pacer {
        let period = Duration::from_secs(1) / refresh_hz.max(1);
        Pacer { period, costs: VecDeque::new(), slack: period / 2, late_at: None, aimed: None }
    }

    /// The vblank a frame started at `now` is for: with a flip `pending` the next one
    /// shows that, so the one after. None if the last flip was too long ago to tell.
    pub fn target(&self, now: Instant, last_vblank: Option<Instant>, pending: bool) -> Option<Instant> {
        let since = now.checked_duration_since(last_vblank?)?;
        if since > self.period * RECENT {
            return None;
        }
        let periods = (since.as_nanos() / self.period.as_nanos().max(1)) as u32 + 1 + u32::from(pending);
        Some(last_vblank? + self.period * periods)
    }

    /// When to start the frame for `target`, which may be past; none for at once.
    pub fn start(&self, target: Instant) -> Option<Instant> {
        if self.costs.len() < ENOUGH {
            // Found out by giving a frame the whole refresh, after the flip pending.
            return target.checked_sub(self.period);
        }
        let lead = self.lead();
        (lead < self.period).then(|| target.checked_sub(lead)).flatten()
    }

    /// How long before its vblank a frame is to start.
    fn lead(&self) -> Duration {
        // What nine in ten stay within: the few that draw much more (a drag's first)
        // would be late anyway.
        let mut costs: Vec<_> = self.costs.iter().collect();
        costs.sort();
        let cost = costs.get(costs.len().saturating_sub(1) * 9 / 10).map_or(self.period, |c| **c);
        cost + self.slack + MARGIN
    }

    /// A frame that took `cost`, from reading its input to being ready to flip, was
    /// queued for `target`, having `waited` to start or not. No `cost` if it isn't known,
    /// because the display was still busy with the flip before.
    pub fn queued(&mut self, cost: Option<Duration>, target: Option<Instant>, waited: bool) {
        self.aimed = target.map(|t| (t, waited));
        // One that isn't known still ages the others.
        if self.costs.len() == REMEMBERED || cost.is_none() {
            self.costs.pop_front();
        }
        self.costs.extend(cost);
    }

    /// The frame queued last reached the screen at `vblank`. Whether it missed the one
    /// it waited for.
    pub fn shown(&mut self, vblank: Instant) -> bool {
        let Some((target, waited)) = self.aimed.take() else { return false };
        let late = vblank > target + self.period / 2;
        if late && waited {
            self.late_at = Some(self.slack);
            self.slack = (self.slack + self.period / 4).min(self.period);
        } else if !late {
            let near = self.late_at.is_some_and(|at| self.slack <= at + NEAR);
            self.slack = self.slack.saturating_sub(if near { EASE_NEAR } else { EASE });
        }
        late && waited
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn pacer() -> Pacer {
        // 10 ms a refresh.
        Pacer::new(100)
    }

    /// A pacer that has seen `n` frames of `cost`, each in time.
    fn steady(n: usize, cost: Duration) -> Pacer {
        let (mut p, at) = (pacer(), Instant::now());
        for _ in 0..n {
            p.queued(Some(cost), Some(at), true);
            p.shown(at);
        }
        p
    }

    #[test]
    fn a_frame_is_for_the_next_vblank_no_other_flip_has() {
        let (p, last) = (pacer(), Instant::now());
        let now = last + 3 * MS;
        assert_eq!(p.target(now, Some(last), false), Some(last + 10 * MS));
        assert_eq!(p.target(now, Some(last), true), Some(last + 20 * MS));
        assert_eq!(p.target(last + 25 * MS, Some(last), false), Some(last + 30 * MS));
        assert_eq!(p.target(now, None, false), None, "nothing shown yet");
        assert_eq!(p.target(last + 1000 * MS, Some(last), false), None, "idle for long");
    }

    #[test]
    fn the_start_moves_later_while_frames_are_in_time() {
        let target = Instant::now() + 100 * MS;
        let unknown = steady(ENOUGH - 1, MS).start(target);
        assert_eq!(unknown, Some(target - 10 * MS), "a whole refresh while the cost isn't known");
        let early = steady(ENOUGH, MS).start(target).unwrap();
        let late = steady(100, MS).start(target).unwrap();
        assert!(early < late, "less slack once it proves enough");
        assert_eq!(late, target - MS - MARGIN, "none, after a while");
    }

    #[test]
    fn frames_that_fill_a_refresh_start_at_once() {
        let target = Instant::now() + 100 * MS;
        assert_eq!(steady(100, 8 * MS).start(target), None);
        // A few slow frames among quick ones don't change the plan; more do.
        let mut p = steady(100, MS);
        let before = p.start(target);
        for _ in 0..3 {
            p.queued(Some(9 * MS), None, false);
        }
        assert_eq!(p.start(target), before);
        for _ in 0..3 {
            p.queued(Some(9 * MS), None, false);
        }
        assert_eq!(p.start(target), None);
    }

    #[test]
    fn a_late_frame_brings_the_start_forward_for_a_long_time() {
        let at = Instant::now();
        let mut p = steady(100, MS);
        let before = p.start(at + 100 * MS).unwrap();
        p.queued(Some(MS), Some(at), true);
        p.shown(at + 10 * MS);
        let after = p.start(at + 100 * MS).unwrap();
        assert_eq!(before - after, 10 * MS / 4);
        // It eases back to near where it was late, then hardly at all.
        for _ in 0..50 {
            p.queued(Some(MS), Some(at), true);
            p.shown(at);
        }
        let later = p.start(at + 100 * MS).unwrap();
        assert!(later > after && later < before, "{:?} before", before - later);
        // Late again and again, it gives up waiting.
        for _ in 0..4 {
            p.queued(Some(MS), Some(at), true);
            p.shown(at + 10 * MS);
        }
        assert_eq!(p.start(at + 100 * MS), None);
    }

    #[test]
    fn a_late_frame_that_did_not_wait_is_not_held_against_the_plan() {
        let at = Instant::now();
        let mut p = steady(100, MS);
        let before = p.start(at + 100 * MS);
        p.queued(Some(MS), Some(at), false);
        p.shown(at + 10 * MS);
        assert_eq!(p.start(at + 100 * MS), before);
    }

    #[test]
    fn costs_that_are_not_known_make_it_find_out_again() {
        let target = Instant::now() + 100 * MS;
        let mut p = steady(100, 9 * MS);
        assert_eq!(p.start(target), None);
        for _ in 0..REMEMBERED {
            p.queued(None, None, false);
        }
        assert_eq!(p.start(target), Some(target - 10 * MS));
    }
}
