//! Night Shift: the screen turns warmer in the evening, by a schedule (#172).
//!
//! The Pi 4's display hardware can't tint (its kernel exposes no colour matrix or
//! gamma table), so the compositor does, with a 3x3 matrix in linear light
//! ([`Matrix`]). Everything a frame is made of goes through it: each layer as it's
//! copied onto the frame ([`crate::buffered`]), the background's colours, the snow,
//! and the hardware cursor's picture. A matrix is linear, so tinting premultiplied
//! layers one by one and blending them gives the tinted blend. Whatever would skip
//! the GPU on a display plane of its own (video, a dragged window, a canvas, the
//! background) is drawn with the frame while there's a tint.
//!
//! Every entry is from 0 to 1, as a display's own matrix would take them
//! (raspberrypi/linux#7835 allows up to 1.0), so that can replace the shader later.
//!
//! A tint that changes redraws the whole screen, so it fades in steps: quickly when
//! the user changes something, slowly and in few steps when the schedule does.

use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use crate::background::Home;

/// The setting: `{"schedule": "off" | "always" | "sunset" | "times", "kelvin": 4000,
/// "from": 1320, "to": 420}`, the times in minutes after midnight.
pub const KEY: &str = "display.night_shift";
/// The white that needs no tint, sRGB's own.
const NEUTRAL: f32 = 6500.0;
/// The warmest and coolest whites it can be set to.
const KELVIN: (f64, f64) = (2700.0, 6000.0);
const DEFAULT_KELVIN: f32 = 4000.0;
/// 22:00 and 7:00, without times of the user's.
const DEFAULT_TIMES: (u16, u16) = (22 * 60, 7 * 60);
/// The sun is down from here: its upper edge at the horizon, seen through the air.
const SUNSET: f64 = -0.833;

/// How long a change the user made takes to show, and the time between its steps.
const QUICK: (Duration, Duration) = (Duration::from_secs(1), Duration::from_millis(50));
/// The same for a change the schedule made: too slow to notice.
const SLOW: (Duration, Duration) = (Duration::from_secs(60), Duration::from_secs(1));

/// A colour matrix's rows, for linear-light colours: red out is the first row
/// times red, green and blue in.
pub type Matrix = [[f32; 3]; 3];

/// `m` applied to a linear-light colour, leaving its alpha.
pub fn apply(m: &Matrix, [r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let row = |v: &[f32; 3]| (v[0] * r + v[1] * g + v[2] * b).clamp(0.0, 1.0);
    [row(&m[0]), row(&m[1]), row(&m[2]), a]
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Schedule {
    Off,
    Always,
    /// While the sun is down where the user is.
    Sunset,
    /// Between two times of day, in minutes after midnight; past midnight when the
    /// first is later. The same time twice is never.
    Times {
        from: u16,
        to: u16,
    },
}

/// The [`KEY`] setting's value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Setting {
    pub schedule: Schedule,
    pub kelvin: f32,
}

impl Default for Setting {
    fn default() -> Setting {
        Setting { schedule: Schedule::Off, kelvin: DEFAULT_KELVIN }
    }
}

impl Setting {
    /// Off without a value or with a schedule it doesn't know; the default for any
    /// other part missing or out of range.
    pub fn from_value(value: Option<&Value>) -> Setting {
        let Some(v) = value else { return Setting::default() };
        let time = |k: &str, default: u16| {
            v.get(k).and_then(Value::as_u64).filter(|m| *m < 24 * 60).map_or(default, |m| m as u16)
        };
        let schedule = match v.get("schedule").and_then(Value::as_str) {
            Some("always") => Schedule::Always,
            Some("sunset") => Schedule::Sunset,
            Some("times") => {
                Schedule::Times { from: time("from", DEFAULT_TIMES.0), to: time("to", DEFAULT_TIMES.1) }
            }
            _ => Schedule::Off,
        };
        let kelvin = v
            .get("kelvin")
            .and_then(Value::as_f64)
            .map_or(DEFAULT_KELVIN, |k| k.clamp(KELVIN.0, KELVIN.1) as f32);
        Setting { schedule, kelvin }
    }

    /// Whether the screen is warm at `now`, for a user at `home`.
    pub fn on_at(&self, now: SystemTime, home: &Home) -> bool {
        match self.schedule {
            Schedule::Off => false,
            Schedule::Always => true,
            Schedule::Sunset => {
                let (lat, lon) = home.place.or(home.zone_city).unwrap_or_else(|| home.facing());
                crate::sun::elevation(crate::sun::subsolar_at(now), f64::from(lat), f64::from(lon)) < SUNSET
            }
            Schedule::Times { from, to } => {
                let secs = now.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                let minute = ((secs + home.utc_offset).rem_euclid(86_400) / 60) as u16;
                if from <= to { (from..to).contains(&minute) } else { minute >= from || minute < to }
            }
        }
    }
}

/// The tint on screen now, and where it's going. Kept in mireds (a million over the
/// temperature), in which equal steps look about equal.
#[derive(Debug, Default)]
pub struct NightShift {
    setting: Setting,
    /// How far from neutral the screen is, mireds: 0 for no tint.
    shown: f32,
    fade: Option<Fade>,
    /// The user's change is still to be taken up; the first one shows at once.
    changed: bool,
    started: bool,
}

#[derive(Debug, Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
    start: Instant,
    pace: (Duration, Duration),
    /// When it's next due a step.
    next: Instant,
}

impl NightShift {
    pub fn set(&mut self, setting: Setting) {
        if setting != self.setting || !self.started {
            self.setting = setting;
            self.changed = true;
        }
    }

    pub fn setting(&self) -> Setting {
        self.setting
    }

    /// Follow the schedule and any fade, at `at` on the clock and `now` by the
    /// monotonic one. With `still` (reduce motion) changes show at once. True when
    /// the tint changed.
    pub fn tick(&mut self, now: Instant, at: SystemTime, home: &Home, still: bool) -> bool {
        let goal = if self.setting.on_at(at, home) { 1e6 / self.setting.kelvin - 1e6 / NEUTRAL } else { 0.0 };
        let heading = self.fade.map_or(self.shown, |f| f.to);
        let by_user = std::mem::take(&mut self.changed);
        if goal != heading {
            let pace = if by_user { QUICK } else { SLOW };
            self.fade = Some(Fade { from: self.shown, to: goal, start: now, pace, next: now });
        }
        let first = by_user && !self.started;
        self.started |= by_user;
        let Some(f) = &mut self.fade else { return false };
        if still || first {
            f.start = now.checked_sub(f.pace.0).unwrap_or(now);
            f.next = now;
        }
        if now < f.next {
            return false;
        }
        f.next = now + f.pace.1;
        let k = if still || first {
            1.0
        } else {
            (now.saturating_duration_since(f.start).as_secs_f32() / f.pace.0.as_secs_f32()).min(1.0)
        };
        let shown = if k >= 1.0 { f.to } else { f.from + (f.to - f.from) * k };
        if k >= 1.0 {
            self.fade = None;
        }
        std::mem::replace(&mut self.shown, shown) != shown
    }

    /// When [`NightShift::tick`] next has a step of a fade to take. (The schedule is
    /// looked at each minute, when the clock changes.)
    pub fn next_wake(&self) -> Option<Instant> {
        self.fade.map(|f| f.next)
    }

    /// The matrix for the tint now, `None` without one.
    pub fn matrix(&self) -> Option<Matrix> {
        (self.shown > 0.0).then(|| warm(1e6 / (self.shown + 1e6 / NEUTRAL)))
    }
}

/// The matrix that turns sRGB's white into a black body's at `kelvin`, as bright as
/// it can be without any channel passing 1.
pub fn warm(kelvin: f32) -> Matrix {
    let (w, n) = (white(f64::from(kelvin)), white(f64::from(NEUTRAL)));
    let gains: [f64; 3] = std::array::from_fn(|i| (w[i] / n[i]).max(0.0));
    let most = gains.iter().copied().fold(0.0, f64::max);
    let g = gains.map(|v| (v / most) as f32);
    [[g[0], 0.0, 0.0], [0.0, g[1], 0.0], [0.0, 0.0, g[2]]]
}

/// A black body's colour at `k` kelvin (1667 to 25000) in linear sRGB, at a
/// luminance of 1: Kim et al.'s cubic fit of its chromaticity.
fn white(k: f64) -> [f64; 3] {
    let t = 1e3 / k;
    let x = if k <= 4000.0 {
        -0.266_123_9 * t.powi(3) - 0.234_358_9 * t.powi(2) + 0.877_695_6 * t + 0.179_910
    } else {
        -3.025_846_9 * t.powi(3) + 2.107_037_9 * t.powi(2) + 0.222_634_7 * t + 0.240_390
    };
    let y = if k <= 2222.0 {
        -1.106_381_4 * x.powi(3) - 1.348_110_2 * x.powi(2) + 2.185_558_32 * x - 0.202_196_83
    } else if k <= 4000.0 {
        -0.954_947_6 * x.powi(3) - 1.374_185_93 * x.powi(2) + 2.091_370_15 * x - 0.167_488_67
    } else {
        3.081_758 * x.powi(3) - 5.873_386_7 * x.powi(2) + 3.751_129_97 * x - 0.370_014_83
    };
    let (bx, bz) = (x / y, (1.0 - x - y) / y);
    [
        3.240_454_2 * bx - 1.537_138_5 - 0.498_531_4 * bz,
        -0.969_266 * bx + 1.876_010_8 + 0.041_556 * bz,
        0.055_643_4 * bx - 0.204_025_9 + 1.057_225_2 * bz,
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn at(hour: u64, minute: u64) -> SystemTime {
        // 2026-12-21, UTC.
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_811_200 + hour * 3600 + minute * 60)
    }

    fn setting(v: Value) -> Setting {
        Setting::from_value(Some(&v))
    }

    #[test]
    fn a_setting_is_read_with_defaults_for_what_it_lacks() {
        assert_eq!(Setting::from_value(None), Setting::default());
        assert_eq!(setting(json!("warm")).schedule, Schedule::Off);
        assert_eq!(
            setting(json!({"schedule": "times", "from": 1300, "to": 9999, "kelvin": 100})),
            Setting { schedule: Schedule::Times { from: 1300, to: 420 }, kelvin: 2700.0 }
        );
    }

    #[test]
    fn times_run_past_midnight_in_the_users_zone() {
        let night = setting(json!({"schedule": "times"}));
        let pacific = Home { utc_offset: -8 * 3600, ..Home::default() };
        assert!(!night.on_at(at(5, 59), &pacific), "21:59");
        assert!(night.on_at(at(6, 0), &pacific), "22:00");
        assert!(night.on_at(at(14, 59), &pacific), "6:59");
        assert!(!night.on_at(at(15, 0), &pacific), "7:00");
        let day = setting(json!({"schedule": "times", "from": 540, "to": 600}));
        assert!(day.on_at(at(9, 30), &Home::default()));
        assert!(!day.on_at(at(10, 0), &Home::default()));
        let never = setting(json!({"schedule": "times", "from": 540, "to": 540}));
        assert!(!never.on_at(at(9, 0), &Home::default()));
    }

    #[test]
    fn sunset_is_where_the_user_is() {
        let s = setting(json!({"schedule": "sunset"}));
        // Eugene, Oregon: the sun sets about 16:38 and rises about 7:43 (UTC-8).
        let eugene = Home { place: Some((44.05, -123.09)), utc_offset: -8 * 3600, ..Home::default() };
        assert!(!s.on_at(at(0, 25), &eugene), "16:25");
        assert!(s.on_at(at(0, 50), &eugene), "16:50");
        assert!(s.on_at(at(15, 30), &eugene), "7:30");
        assert!(!s.on_at(at(15, 55), &eugene), "7:55");
    }

    #[test]
    fn warmer_whites_lose_blue_then_green_and_never_pass_one() {
        assert_eq!(warm(NEUTRAL), [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let mut last = [1.0f32; 3];
        for k in [6000.0, 5000.0, 4000.0, 3400.0, 2700.0] {
            let m = warm(k);
            let g = [m[0][0], m[1][1], m[2][2]];
            assert_eq!(g[0], 1.0, "{k}");
            assert!(g[1] < last[1] && g[2] < last[2] && g[2] < g[1] && g[2] > 0.0, "{k}: {g:?}");
            last = g;
        }
    }

    #[test]
    fn the_first_setting_shows_at_once_and_later_ones_fade() {
        let (t0, home) = (Instant::now(), Home::default());
        let ms = |n| t0 + Duration::from_millis(n);
        let mut n = NightShift::default();
        assert!(!n.tick(t0, at(12, 0), &home, false));
        n.set(setting(json!({"schedule": "always", "kelvin": 4000})));
        assert!(n.tick(t0, at(12, 0), &home, false));
        let full = n.matrix().expect("a tint");
        assert_eq!(full, warm(4000.0));
        assert_eq!(n.next_wake(), None);
        // Off: over a second, in steps.
        n.set(Setting::default());
        n.tick(ms(100), at(12, 0), &home, false);
        assert!(!n.tick(ms(120), at(12, 0), &home, false), "between steps");
        assert!(n.tick(ms(600), at(12, 0), &home, false));
        let half = n.matrix().expect("half way");
        assert!(half[2][2] > full[2][2] && half[2][2] < 1.0);
        assert!(n.tick(ms(1100), at(12, 0), &home, false));
        assert_eq!((n.matrix(), n.next_wake()), (None, None));
    }

    #[test]
    fn the_schedule_fades_slowly_and_reduce_motion_not_at_all() {
        let (t0, home) = (Instant::now(), Home::default());
        let secs = |n| t0 + Duration::from_secs(n);
        for still in [false, true] {
            let mut n = NightShift::default();
            n.set(setting(json!({"schedule": "times"})));
            n.tick(t0, at(21, 59), &home, still);
            assert_eq!(n.matrix(), None);
            n.tick(secs(60), at(22, 0), &home, still);
            assert_eq!(n.matrix().is_some(), still);
            n.tick(secs(90), at(22, 0), &home, still);
            assert_eq!(n.matrix() == Some(warm(4000.0)), still, "half way unless still");
            n.tick(secs(121), at(22, 1), &home, still);
            assert_eq!(n.matrix(), Some(warm(4000.0)));
        }
    }
}
