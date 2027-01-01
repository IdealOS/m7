//! Key repeat on a device: holding a key types it again and again.
//!
//! libinput reports only presses and releases, so on the device the compositor
//! repeats keys itself (the hosted window gets its repeats from the OS). A held
//! key repeats once [`Repeater::delay`] has passed, then [`Repeater::rate`]
//! times a second, until it's let go, another key takes over, or the keyboard
//! moves to another window. The two come from the `input.key_repeat_delay` and
//! `input.key_repeat_rate` settings.
//!
//! This is only the timer: which key is held, and when it's due. The backend
//! turns a due key into [`crate::input::Input::Key`] with the modifiers held then.

use std::time::{Duration, Instant};

/// How long a key is held before it repeats, in milliseconds, without the
/// setting.
pub const DEFAULT_DELAY_MS: u32 = 500;
/// The least and the most the delay may be, in milliseconds.
pub const DELAYS_MS: (u32, u32) = (150, 1500);
/// How many times a second a held key repeats, without the setting.
pub const DEFAULT_RATE: f32 = 30.0;
/// The least and the most the rate may be, in repeats a second.
pub const RATES: (f32, f32) = (2.0, 60.0);

/// The delay an `input.key_repeat_delay` setting's value (milliseconds) asks
/// for: within [`DELAYS_MS`], and [`DEFAULT_DELAY_MS`] without a number.
pub fn delay_from(value: Option<&serde_json::Value>) -> Duration {
    let ms = match value.and_then(serde_json::Value::as_f64) {
        Some(v) if v.is_finite() => v.clamp(DELAYS_MS.0 as f64, DELAYS_MS.1 as f64),
        _ => DEFAULT_DELAY_MS as f64,
    };
    Duration::from_millis(ms.round() as u64)
}

/// The rate an `input.key_repeat_rate` setting's value (repeats a second) asks
/// for: within [`RATES`], and [`DEFAULT_RATE`] without a number.
pub fn rate_from(value: Option<&serde_json::Value>) -> f32 {
    match value.and_then(serde_json::Value::as_f64) {
        Some(v) if v.is_finite() => (v as f32).clamp(RATES.0, RATES.1),
        _ => DEFAULT_RATE,
    }
}

/// The key held, and when it next repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    code: u32,
    next: Instant,
}

#[derive(Debug, Clone)]
pub struct Repeater {
    delay: Duration,
    rate: f32,
    interval: Duration,
    held: Option<Held>,
}

impl Default for Repeater {
    fn default() -> Self {
        Repeater {
            delay: Duration::from_millis(DEFAULT_DELAY_MS as u64),
            rate: DEFAULT_RATE,
            interval: interval(DEFAULT_RATE),
            held: None,
        }
    }
}

fn interval(rate: f32) -> Duration {
    // In whole nanoseconds: 20 a second is exactly 50 ms.
    Duration::from_nanos((1e9 / f64::from(rate.clamp(RATES.0, RATES.1))).round() as u64)
}

impl Repeater {
    /// How long a key is held before it repeats.
    pub fn delay(&self) -> Duration {
        self.delay
    }

    /// How many times a second a held key repeats.
    pub fn rate(&self) -> f32 {
        self.rate
    }

    /// Use these from the next key pressed (a key held now keeps its next time).
    pub fn set(&mut self, delay: Duration, rate: f32) {
        self.delay = delay;
        self.rate = rate;
        self.interval = interval(rate);
    }

    /// `code` was pressed, and is a key that repeats: it takes over from any held.
    pub fn press(&mut self, code: u32, now: Instant) {
        self.held = Some(Held { code, next: now + self.delay });
    }

    /// `code` was let go: if it's the key repeating, the repeats end.
    pub fn release(&mut self, code: u32) {
        if self.held.is_some_and(|h| h.code == code) {
            self.held = None;
        }
    }

    /// No key repeats any more (the keyboard went to another window, or the
    /// keymap changed), until the next press.
    pub fn stop(&mut self) {
        self.held = None;
    }

    /// The key held, if it repeats.
    pub fn code(&self) -> Option<u32> {
        self.held.map(|h| h.code)
    }

    /// When the held key next repeats, if one is held.
    pub fn next_at(&self) -> Option<Instant> {
        self.held.map(|h| h.next)
    }

    /// The held key, if it's due to repeat by `now`. One repeat a call: after a
    /// stall the repeats go on from now rather than catching up in a burst.
    pub fn due(&mut self, now: Instant) -> Option<u32> {
        let held = self.held.as_mut().filter(|h| h.next <= now)?;
        held.next += self.interval;
        if held.next <= now {
            held.next = now + self.interval;
        }
        Some(held.code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: u32 = 38;
    const B: u32 = 56;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_held_key_waits_for_the_delay_then_repeats_at_the_rate() {
        let t = Instant::now();
        let mut r = Repeater::default();
        r.set(ms(500), 20.0);
        r.press(A, t);
        assert_eq!(r.due(t + ms(499)), None);
        assert_eq!(r.next_at(), Some(t + ms(500)));
        assert_eq!(r.due(t + ms(500)), Some(A));
        assert_eq!(r.due(t + ms(520)), None);
        assert_eq!(r.next_at(), Some(t + ms(550)));
        assert_eq!(r.due(t + ms(550)), Some(A));
    }

    #[test]
    fn letting_go_ends_the_repeats() {
        let t = Instant::now();
        let mut r = Repeater::default();
        r.press(A, t);
        r.release(A);
        assert_eq!(r.next_at(), None);
        assert_eq!(r.due(t + ms(5000)), None);
    }

    #[test]
    fn another_key_takes_over_and_letting_go_of_the_first_changes_nothing() {
        let t = Instant::now();
        let mut r = Repeater::default();
        r.press(A, t);
        r.press(B, t + ms(100));
        r.release(A);
        assert_eq!(r.due(t + ms(600)), Some(B));
    }

    #[test]
    fn stopping_ends_the_repeats_until_the_next_press() {
        let t = Instant::now();
        let mut r = Repeater::default();
        r.press(A, t);
        r.stop();
        assert_eq!(r.due(t + ms(5000)), None);
        r.press(A, t + ms(5000));
        assert!(r.next_at().is_some());
    }

    #[test]
    fn a_stall_gives_one_repeat_not_a_burst() {
        let t = Instant::now();
        let mut r = Repeater::default();
        r.set(ms(500), 10.0);
        r.press(A, t);
        assert_eq!(r.due(t + ms(2000)), Some(A));
        assert_eq!(r.due(t + ms(2000)), None);
        assert_eq!(r.next_at(), Some(t + ms(2100)));
    }

    #[test]
    fn the_settings_are_numbers_within_bounds() {
        assert_eq!(delay_from(None), ms(DEFAULT_DELAY_MS as u64));
        assert_eq!(delay_from(Some(&json!("long"))), ms(DEFAULT_DELAY_MS as u64));
        assert_eq!(delay_from(Some(&json!(300))), ms(300));
        assert_eq!(delay_from(Some(&json!(1))), ms(DELAYS_MS.0 as u64));
        assert_eq!(delay_from(Some(&json!(99999))), ms(DELAYS_MS.1 as u64));
        assert_eq!(rate_from(None), DEFAULT_RATE);
        assert_eq!(rate_from(Some(&json!(true))), DEFAULT_RATE);
        assert_eq!(rate_from(Some(&json!(12.5))), 12.5);
        assert_eq!(rate_from(Some(&json!(0))), RATES.0);
        assert_eq!(rate_from(Some(&json!(1000))), RATES.1);
    }
}
