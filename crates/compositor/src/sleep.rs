//! Sleep: the display goes dark until the keyboard or the pointer is touched.
//!
//! The desktop keeps running while asleep (apps, services, music, mail sync); only
//! drawing stops, and the KMS backend turns the display off (its connector's DPMS
//! property), so the monitor can go into its own power saving. The hosted backend
//! shows a black window.
//!
//! The input that wakes it is swallowed: a key typed to wake the screen reaches no
//! app, and a click lands nowhere, since the person couldn't see what was under it.
//! Media keys don't wake it and still work, so music can be controlled in the dark.
//! For [`GRACE`] after going to sleep, input is ignored without waking, so the
//! mouse settling after the click on "Sleep", or a hand lifted off the keys,
//! doesn't wake it at once.

use std::time::{Duration, Instant};

use crate::input::Input;

/// How long after going to sleep input is ignored rather than waking.
pub const GRACE: Duration = Duration::from_millis(1500);

/// What to do with one input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Awake: handle it as usual.
    Handle,
    /// Asleep: it goes nowhere, and the display stays dark.
    Ignore,
    /// It woke the display; it goes nowhere else.
    Wake,
}

/// Whether the display sleeps, and since when.
#[derive(Debug, Default)]
pub struct Sleep {
    since: Option<Instant>,
}

impl Sleep {
    pub fn is_asleep(&self) -> bool {
        self.since.is_some()
    }

    /// Go to sleep at `now`. Returns false if already asleep (nothing changes).
    pub fn sleep(&mut self, now: Instant) -> bool {
        if self.since.is_some() {
            return false;
        }
        self.since = Some(now);
        true
    }

    /// Wake up. Returns false if already awake.
    pub fn wake(&mut self) -> bool {
        self.since.take().is_some()
    }

    /// What `input`, arriving at `now`, does: while asleep a press, a key, motion
    /// or scrolling wakes the display (after [`GRACE`]); releases never do. Media
    /// keys are handled before this is asked.
    pub fn judge(&mut self, input: &Input, now: Instant) -> Verdict {
        let Some(since) = self.since else { return Verdict::Handle };
        let wakes = match input {
            Input::Button { pressed } | Input::Secondary { pressed } => *pressed,
            Input::Key { .. }
            | Input::Shortcut(_)
            | Input::Motion { .. }
            | Input::MotionTo { .. }
            | Input::Scroll { .. } => true,
            // A modifier pressed or let go: the seat still follows it (see Desktop::input).
            Input::Modifiers(_) => true,
            Input::Media(_) => false,
        };
        if !wakes || now.saturating_duration_since(since) < GRACE {
            return Verdict::Ignore;
        }
        self.since = None;
        Verdict::Wake
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Key, Mods};

    fn key() -> Input {
        Input::Key { key: Key::Char('a'), mods: Mods::default() }
    }

    #[test]
    fn awake_input_is_handled() {
        let mut s = Sleep::default();
        assert!(!s.is_asleep());
        assert_eq!(s.judge(&key(), Instant::now()), Verdict::Handle);
    }

    #[test]
    fn a_key_or_the_pointer_wakes_it_after_the_grace_period() {
        let t0 = Instant::now();
        let later = t0 + GRACE;
        for input in [
            key(),
            Input::Motion { dx: 1.0, dy: 0.0 },
            Input::MotionTo { x: 5.0, y: 5.0 },
            Input::Button { pressed: true },
            Input::Secondary { pressed: true },
            Input::Scroll { dx: 0.0, dy: 3.0 },
            Input::Modifiers(Mods { shift: true, ..Mods::default() }),
        ] {
            let mut s = Sleep::default();
            assert!(s.sleep(t0));
            assert_eq!(s.judge(&input, later), Verdict::Wake, "{input:?}");
            assert!(!s.is_asleep());
            // The next one is handled as usual.
            assert_eq!(s.judge(&input, later), Verdict::Handle);
        }
    }

    #[test]
    fn input_during_the_grace_period_is_ignored() {
        let t0 = Instant::now();
        let mut s = Sleep::default();
        s.sleep(t0);
        assert_eq!(s.judge(&Input::Motion { dx: 2.0, dy: 1.0 }, t0 + GRACE / 2), Verdict::Ignore);
        assert!(s.is_asleep());
        assert_eq!(s.judge(&Input::Motion { dx: 2.0, dy: 1.0 }, t0 + GRACE), Verdict::Wake);
    }

    #[test]
    fn releases_never_wake_it() {
        let t0 = Instant::now();
        let mut s = Sleep::default();
        s.sleep(t0);
        let later = t0 + GRACE * 2;
        assert_eq!(s.judge(&Input::Button { pressed: false }, later), Verdict::Ignore);
        assert_eq!(s.judge(&Input::Secondary { pressed: false }, later), Verdict::Ignore);
        assert!(s.is_asleep());
    }

    #[test]
    fn sleeping_twice_or_waking_twice_changes_nothing() {
        let t0 = Instant::now();
        let mut s = Sleep::default();
        assert!(s.sleep(t0));
        assert!(!s.sleep(t0 + GRACE * 3), "already asleep; the grace period doesn't restart");
        assert_eq!(s.judge(&key(), t0 + GRACE), Verdict::Wake);
        assert!(!s.wake());
        s.sleep(t0);
        assert!(s.wake());
        assert!(!s.is_asleep());
    }
}
