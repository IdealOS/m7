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
//!
//! It also goes to sleep by itself once nobody has touched the keyboard or the
//! pointer for a while: [`DEFAULT_AFTER`], or what the `display.sleep_after_minutes`
//! setting says ([`after_from`]). Media keys don't count as being touched, since
//! they can come from headphones across the room.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::input::Input;

/// How long after going to sleep input is ignored rather than waking.
pub const GRACE: Duration = Duration::from_millis(1500);

/// How long without input before the display sleeps by itself, without a setting.
pub const DEFAULT_AFTER: Duration = Duration::from_secs(10 * 60);

/// How long without input before the display sleeps, from the
/// `display.sleep_after_minutes` setting's value: a whole number of minutes, `0`
/// for never. Without the setting, or with a value that isn't a count of minutes,
/// [`DEFAULT_AFTER`]. `None` is never.
pub fn after_from(value: Option<&Value>) -> Option<Duration> {
    minutes(value, DEFAULT_AFTER)
}

/// A setting's whole number of minutes, `0` (`None`) for never; `default` for anything else.
pub fn minutes(value: Option<&Value>, default: Duration) -> Option<Duration> {
    match value.and_then(Value::as_u64) {
        Some(0) => None,
        Some(minutes) => Some(Duration::from_secs(minutes.saturating_mul(60))),
        None => Some(default),
    }
}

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

/// Whether the display sleeps, and since when; and when it last had input, to go
/// to sleep by itself.
#[derive(Debug)]
pub struct Sleep {
    since: Option<Instant>,
    /// How long without input before it sleeps by itself; `None` for never.
    after: Option<Duration>,
    /// The last input, or when it started or `after` last changed.
    touched: Instant,
}

impl Sleep {
    /// Awake, sleeping after `after` without input from `now` on.
    pub fn new(after: Option<Duration>, now: Instant) -> Sleep {
        Sleep { since: None, after, touched: now }
    }

    /// Sleep after `after` without input (`None`: never), counted from `now`, so a
    /// shorter time chosen in Settings doesn't darken the screen at once.
    pub fn set_after(&mut self, after: Option<Duration>, now: Instant) {
        self.after = after;
        self.touched = now;
    }

    /// When it goes to sleep by itself if nothing is touched: `None` while asleep,
    /// or set to never.
    pub fn idle_until(&self) -> Option<Instant> {
        if self.since.is_some() {
            return None;
        }
        self.after.map(|a| self.touched + a)
    }

    /// When it last had input, or started counting again.
    pub fn touched(&self) -> Instant {
        self.touched
    }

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

    /// Wake up at `now`. Returns false if already awake.
    pub fn wake(&mut self, now: Instant) -> bool {
        self.touched = now;
        self.since.take().is_some()
    }

    /// What `input`, arriving at `now`, does: while asleep a press, a key, motion
    /// or scrolling wakes the display (after [`GRACE`]); releases never do. Media
    /// keys are handled before this is asked. Awake, any input puts off sleeping by
    /// itself.
    pub fn judge(&mut self, input: &Input, now: Instant) -> Verdict {
        let Some(since) = self.since else {
            self.touched = now;
            return Verdict::Handle;
        };
        let wakes = match input {
            Input::Button { pressed } | Input::Secondary { pressed } => *pressed,
            Input::Key { .. }
            | Input::Motion { .. }
            | Input::MotionTo { .. }
            | Input::Scroll { .. }
            | Input::Pinch { .. } => true,
            // A modifier pressed or let go: the seat still follows it (see Desktop::input).
            Input::Modifiers(_) => true,
            Input::PadButton { .. } => true,
            Input::Keyboard { .. } | Input::Media(_) | Input::KeyUp { .. } | Input::KeysUp => false,
        };
        if !wakes || now.saturating_duration_since(since) < GRACE {
            return Verdict::Ignore;
        }
        self.since = None;
        self.touched = now;
        Verdict::Wake
    }
}

impl Default for Sleep {
    fn default() -> Sleep {
        Sleep::new(Some(DEFAULT_AFTER), Instant::now())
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
        assert!(!s.wake(t0));
        s.sleep(t0);
        assert!(s.wake(t0));
        assert!(!s.is_asleep());
    }

    #[test]
    fn it_sleeps_by_itself_after_no_input_for_a_while() {
        let t0 = Instant::now();
        let after = Duration::from_secs(60);
        let mut s = Sleep::new(Some(after), t0);
        assert_eq!(s.idle_until(), Some(t0 + after));
        // Input puts it off.
        let t1 = t0 + Duration::from_secs(30);
        assert_eq!(s.judge(&key(), t1), Verdict::Handle);
        assert_eq!(s.idle_until(), Some(t1 + after));
        // Asleep there's nothing to count down; waking starts it again.
        s.sleep(t1 + after);
        assert_eq!(s.idle_until(), None);
        let t2 = t1 + after + GRACE;
        assert_eq!(s.judge(&key(), t2), Verdict::Wake);
        assert_eq!(s.idle_until(), Some(t2 + after));
        // So does a wake from the bus.
        s.sleep(t2);
        let t3 = t2 + Duration::from_secs(5);
        s.wake(t3);
        assert_eq!(s.idle_until(), Some(t3 + after));
    }

    #[test]
    fn a_new_time_counts_from_when_it_was_chosen() {
        let t0 = Instant::now();
        let mut s = Sleep::new(Some(Duration::from_secs(600)), t0);
        let t1 = t0 + Duration::from_secs(300);
        s.set_after(Some(Duration::from_secs(60)), t1);
        assert_eq!(s.idle_until(), Some(t1 + Duration::from_secs(60)));
        s.set_after(None, t1);
        assert_eq!(s.idle_until(), None, "never");
    }

    #[test]
    fn the_setting_is_minutes_and_zero_is_never() {
        use serde_json::json;
        assert_eq!(after_from(None), Some(DEFAULT_AFTER));
        assert_eq!(after_from(Some(&json!(5))), Some(Duration::from_secs(300)));
        assert_eq!(after_from(Some(&json!(0))), None);
        // Not a count of minutes: as without it.
        for v in [json!("5"), json!(-1), json!(2.5), json!(null), json!(true)] {
            assert_eq!(after_from(Some(&v)), Some(DEFAULT_AFTER), "{v}");
        }
    }
}
