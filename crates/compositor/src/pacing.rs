//! When to start drawing a frame, so it shows the newest input it can.
//!
//! The KMS loop used to draw the moment anything changed. A frame then held the
//! input read before it started, and waited out the rest of the refresh period for
//! its vblank: on a Pi 4 at 3440x1440, input took about 33 ms (two refreshes) to
//! reach the screen. Drawing as late as possible instead (late latching) means
//! starting just in time to make the earliest vblank the frame can: that vblank, less
//! what a frame costs (the slowest of the last few, so one slow frame doesn't miss),
//! less a margin. Until then the loop keeps reading input, so the frame draws from
//! input a refresh or so newer.
//!
//! If the frame is already too late for a vblank, it draws at once for the next one.
//! A flip still pending holds its vblank, so the frame aims past it.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Frame costs remembered, to predict the next.
const HISTORY: usize = 16;
/// Room left for the unexpected (a slower frame, the scheduler waking us late).
pub const MARGIN: Duration = Duration::from_millis(3);

/// Decides when to start each frame. See the module docs.
#[derive(Debug)]
pub struct Pacer {
    /// Draw late at all (`--late-input off` draws at once, to compare).
    on: bool,
    costs: VecDeque<Duration>,
    /// The start chosen for the frame now waiting. Once it comes, that frame draws:
    /// asked afresh a moment after its start, it would no longer fit before its
    /// vblank and would wait for the next one, and so on forever.
    waiting: Option<Instant>,
}

impl Pacer {
    pub fn new(on: bool) -> Pacer {
        Pacer { on, costs: VecDeque::new(), waiting: None }
    }

    /// A frame took `cost` to draw (until it could be flipped).
    pub fn drew(&mut self, cost: Duration) {
        if self.costs.len() == HISTORY {
            self.costs.pop_front();
        }
        self.costs.push_back(cost);
        self.waiting = None;
    }

    /// What the next frame is expected to cost: the slowest of the last few.
    pub fn expected(&self) -> Duration {
        self.costs.iter().copied().max().unwrap_or_default()
    }

    /// When to start drawing a frame that's wanted now (`now`), with the next vblank
    /// at `vblank` (none known before the first flip), refreshes `period` apart, and a
    /// flip `pending` for that vblank. `None` means draw now.
    pub fn start_at(
        &mut self,
        now: Instant,
        vblank: Option<Instant>,
        period: Duration,
        pending: bool,
    ) -> Option<Instant> {
        if !self.on || period.is_zero() {
            return None;
        }
        if let Some(start) = self.waiting {
            if now < start {
                return Some(start);
            }
            self.waiting = None;
            return None;
        }
        let mut target = vblank?;
        if pending {
            target += period;
        }
        let lead = self.expected() + MARGIN;
        // A frame can't take longer than a period and still keep up; aim no earlier
        // than now plus its cost.
        while target < now + lead {
            target += period;
        }
        let start = target - lead;
        self.waiting = (start > now).then_some(start);
        self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Duration = Duration::from_micros(16_667);
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn pacer(cost: u64) -> Pacer {
        let mut p = Pacer::new(true);
        p.drew(ms(cost));
        p
    }

    #[test]
    fn a_frame_starts_just_in_time_for_its_vblank() {
        let now = Instant::now();
        // 5 ms frames, the vblank 16 ms off: start at 16 - 5 - 3 = 8 ms from now.
        assert_eq!(pacer(5).start_at(now, Some(now + ms(16)), P, false), Some(now + ms(8)));
    }

    #[test]
    fn too_late_for_one_vblank_aims_at_the_next() {
        let now = Instant::now();
        // The vblank is 4 ms off and a frame takes 5: the one after, 20.67 ms off.
        let start = pacer(5).start_at(now, Some(now + ms(4)), P, false).unwrap();
        assert_eq!(start, now + ms(4) + P - ms(8));
    }

    #[test]
    fn a_pending_flip_holds_its_vblank() {
        let now = Instant::now();
        let start = pacer(5).start_at(now, Some(now + ms(16)), P, true).unwrap();
        assert_eq!(start, now + ms(16) + P - ms(8));
    }

    #[test]
    fn a_frame_as_slow_as_a_period_draws_at_once() {
        let now = Instant::now();
        // 15 ms plus the margin is more than the time left in any period that starts
        // exactly now; it lands where start <= now, so it draws now.
        let mut p = pacer(14);
        let start = p.start_at(now, Some(now + ms(17)), P, false);
        assert_eq!(start, None);
    }

    #[test]
    fn a_frame_draws_once_its_start_comes_even_if_woken_late() {
        let now = Instant::now();
        let vblank = now + ms(16);
        let mut p = pacer(5);
        let start = p.start_at(now, Some(vblank), P, false).unwrap();
        // Before its start it still waits for the same start.
        assert_eq!(p.start_at(now + ms(1), Some(vblank), P, false), Some(start));
        // Woken a little after it: no longer room before the vblank, but it draws
        // rather than waiting a refresh (which once held every frame off the screen).
        assert_eq!(p.start_at(start + ms(1), Some(vblank), P, false), None);
    }

    #[test]
    fn the_slowest_recent_frame_sets_the_lead() {
        let mut p = Pacer::new(true);
        for c in [4, 9, 5] {
            p.drew(ms(c));
        }
        assert_eq!(p.expected(), ms(9));
        // It drops out after HISTORY more frames.
        for _ in 0..HISTORY {
            p.drew(ms(4));
        }
        assert_eq!(p.expected(), ms(4));
    }

    #[test]
    fn off_or_before_the_first_flip_draws_at_once() {
        let now = Instant::now();
        assert_eq!(Pacer::new(false).start_at(now, Some(now + ms(16)), P, false), None);
        assert_eq!(pacer(5).start_at(now, None, P, false), None);
    }
}
