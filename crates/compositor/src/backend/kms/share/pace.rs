//! Which drawn frames to share, at most `fps` a second.

use std::time::{Duration, Instant};

/// Shares frames at a target rate from a display that may draw at any rate.
///
/// Each frame shared moves the deadline on by one interval, so a frame that comes a
/// little early or late doesn't change the average. Counting the interval from the
/// last frame shared instead loses that error each time: at 36 fps drawn and 30
/// wanted, it shared every other frame (18 fps). A deadline that falls more than an
/// interval behind (the display slowed or paused) restarts from now, so frames are
/// never shared in a burst to catch up.
pub struct Pacer {
    interval: Duration,
    due: Option<Instant>,
}

impl Pacer {
    pub fn new(fps: u32) -> Pacer {
        Pacer { interval: Duration::from_secs_f64(1.0 / fps.max(1) as f64), due: None }
    }

    /// When the next frame may be shared: `None` means now.
    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// Whether to share the frame drawn at `now`.
    pub fn take(&mut self, now: Instant) -> bool {
        match self.due {
            Some(due) if now < due => false,
            Some(due) if now - due < self.interval => {
                self.due = Some(due + self.interval);
                true
            }
            _ => {
                self.due = Some(now + self.interval);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many of `frames` frames drawn every `period_ms` the pacer shares.
    fn shared(fps: u32, period_ms: f64, frames: usize) -> usize {
        let start = Instant::now();
        let mut p = Pacer::new(fps);
        (0..frames)
            .filter(|&i| p.take(start + Duration::from_secs_f64(i as f64 * period_ms / 1000.0)))
            .count()
    }

    #[test]
    fn shares_at_the_target_rate_not_half_of_it() {
        // 36 fps drawn, 30 wanted: 10 s of frames, about 300 shared.
        let n = shared(30, 1000.0 / 36.0, 360);
        assert!((298..=302).contains(&n), "{n}");
        // 60 drawn, 30 wanted: every other frame.
        let n = shared(30, 1000.0 / 60.0, 600);
        assert!((299..=301).contains(&n), "{n}");
    }

    #[test]
    fn shares_every_frame_when_drawing_is_slower() {
        assert_eq!(shared(30, 40.0, 100), 100);
        assert_eq!(shared(1, 40.0, 100), 4);
    }

    #[test]
    fn a_pause_does_not_cause_a_burst() {
        let start = Instant::now();
        let mut p = Pacer::new(30);
        assert!(p.take(start));
        // A second with nothing drawn, then frames 10 ms apart: one now, then the
        // next an interval later, not 30 at once.
        let after = start + Duration::from_secs(1);
        let taken: Vec<bool> = (0..5).map(|i| p.take(after + Duration::from_millis(10 * i))).collect();
        assert_eq!(taken, [true, false, false, false, true]);
    }

    #[test]
    fn says_when_the_next_frame_is_due() {
        let start = Instant::now();
        let mut p = Pacer::new(10);
        assert_eq!(p.due(), None);
        assert!(p.take(start));
        assert_eq!(p.due(), Some(start + Duration::from_millis(100)));
        assert!(!p.take(start + Duration::from_millis(50)));
        assert!(p.take(p.due().unwrap()));
    }
}
