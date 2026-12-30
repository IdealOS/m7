//! A battery running out: a warning at [`LOW`], and at [`CRITICAL`] a clean shutdown,
//! before the power goes by itself with files half written.
//!
//! Gauges get things wrong: a reading goes missing, or jumps to 0% and back. So no
//! shutdown follows from one reading. The level has to be critical [`READS`] times in a
//! row, and then stay so through a countdown ([`COUNTDOWN`]) that the user sees; the
//! charger, a better reading or a missing one ends that. A level that didn't come down
//! step by step (a jump, or critical the first time it's read) isn't believed until it
//! has stood for [`DOUBT`] and gone on falling, which a stuck gauge's doesn't.

use std::time::{Duration, Instant};

use protocol::sysmon::{Battery, BatteryState};

pub const LOW: u8 = 10;
pub const CRITICAL: u8 = 4;
/// Charged over this, it's warned about again the next time it's low.
const RECOVERED: u8 = 15;
/// How many critical readings in a row start the countdown, and how far apart.
const READS: u32 = 3;
const EVERY: Duration = Duration::from_secs(10);
pub const COUNTDOWN: Duration = Duration::from_secs(60);
/// A fall of more points than this between two readings is a jump.
const JUMP: u8 = 10;
const DOUBT: Duration = Duration::from_secs(300);

/// What to do after a reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Nothing,
    /// Warn that it's at this many percent.
    Warn(u8),
    /// Say that the device shuts down in [`COUNTDOWN`].
    Countdown,
    /// It doesn't after all.
    CallOff,
    ShutDown,
}

/// Follows the battery's level.
#[derive(Debug, Default)]
pub struct Guard {
    /// The last level believed.
    level: Option<u8>,
    /// A level that isn't yet: where it was at first, and since when.
    doubt: Option<(u8, Instant)>,
    /// Critical readings in a row, and when the last was.
    reads: u32,
    read_at: Option<Instant>,
    countdown: Option<Instant>,
    /// The shutdown was asked for, and is going on.
    leaving: bool,
    warned: bool,
    /// When to read the battery next, not waiting to be told that it changed.
    due: Option<Instant>,
    /// Points it may have lost asleep, beyond a jump.
    slept: u8,
}

impl Guard {
    /// When to read the battery, if there's reason to.
    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// Read it soon: it changed, or the machine woke.
    pub fn read_by(&mut self, at: Instant) {
        self.due = Some(self.due.map_or(at, |d| d.min(at)));
    }

    /// It's being read: [`Guard::read`] or [`Guard::missed`] follows.
    pub fn reading(&mut self) {
        self.due = None;
    }

    /// The machine slept for `secs`, and may have used a good part of the charge.
    pub fn slept(&mut self, secs: u64) {
        self.slept = (secs / 360).min(100) as u8;
    }

    /// Whether the level is critical and the shutdown being decided or going on, so the machine
    /// shouldn't be put to sleep now.
    pub fn deciding(&self) -> bool {
        self.countdown.is_some() || self.reads > 0 || self.leaving
    }

    /// The battery was read at `now`; `None` if there's none, or it doesn't say.
    pub fn read(&mut self, battery: Option<&Battery>, now: Instant) -> Act {
        let slept = std::mem::take(&mut self.slept);
        let Some(b) = battery else { return self.start_over() };
        if b.plugged_in || b.state != BatteryState::Discharging {
            if b.percent > RECOVERED || b.plugged_in {
                self.warned = false;
            }
            self.doubt = None;
            self.level = Some(b.percent);
            return self.start_over();
        }
        if b.percent > RECOVERED {
            self.warned = false;
        }
        let believed = self.believe(b.percent, slept, now);
        if b.percent > CRITICAL {
            let off = self.start_over();
            if off == Act::Nothing && believed && b.percent <= LOW && !self.warned {
                self.warned = true;
                return Act::Warn(b.percent);
            }
            return off;
        }
        self.due = Some(now + EVERY);
        if !believed {
            return match self.start_over() {
                Act::Nothing if !self.warned => {
                    self.due = Some(now + EVERY);
                    self.warned = true;
                    Act::Warn(b.percent)
                }
                act => {
                    self.due = Some(now + EVERY);
                    act
                }
            };
        }
        if let Some(at) = self.countdown {
            if now < at {
                self.due = Some(at.min(now + EVERY));
                return Act::Nothing;
            }
            // Not again at once, should it not go.
            self.start_over();
            self.leaving = true;
            self.due = Some(now + COUNTDOWN);
            return Act::ShutDown;
        }
        // Told twice in a moment, it was read once.
        if self.read_at.is_none_or(|t| now.duration_since(t) >= EVERY) {
            self.read_at = Some(now);
            self.reads += 1;
        }
        if self.reads < READS {
            return Act::Nothing;
        }
        self.warned = true;
        self.countdown = Some(now + COUNTDOWN);
        Act::Countdown
    }

    /// Whether to go by `percent`, which the battery says at `now`.
    fn believe(&mut self, percent: u8, slept: u8, now: Instant) -> bool {
        let lost = JUMP.saturating_add(slept);
        let steady = match self.level {
            Some(level) => percent.saturating_add(lost) >= level,
            None => percent > CRITICAL,
        };
        let fell = self.doubt.is_some_and(|(first, since)| percent < first && now - since >= DOUBT);
        if steady || fell {
            self.doubt = None;
            self.level = Some(percent);
            return true;
        }
        self.doubt.get_or_insert((percent, now));
        false
    }

    /// No countdown, and none about to start.
    fn start_over(&mut self) -> Act {
        self.reads = 0;
        self.leaving = false;
        self.read_at = None;
        self.due = None;
        if self.countdown.take().is_some() { Act::CallOff } else { Act::Nothing }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn at(percent: u8) -> Battery {
        Battery {
            percent,
            state: BatteryState::Discharging,
            plugged_in: false,
            secs_left: None,
            watts: None,
            health: None,
            cycles: None,
        }
    }

    fn charging(percent: u8) -> Battery {
        Battery { state: BatteryState::Charging, plugged_in: true, ..at(percent) }
    }

    /// A guard that saw the level come down to 5%, and the time.
    fn nearly_empty() -> (Guard, Instant) {
        let (mut g, t) = (Guard::default(), Instant::now());
        for p in (5..=30).rev() {
            g.read(Some(&at(p)), t);
        }
        (g, t)
    }

    /// Read `level` every 10 s for `secs` from `t`: what came of it, but for nothing.
    fn hold(g: &mut Guard, t: Instant, secs: u32, level: Option<Battery>) -> Vec<(u32, Act)> {
        (0..=secs / 10)
            .map(|i| (i * 10, g.read(level.as_ref(), t + i * 10 * S)))
            .filter(|(_, a)| *a != Act::Nothing)
            .collect()
    }

    #[test]
    fn it_warns_once_and_again_after_charging() {
        let (mut g, t) = (Guard::default(), Instant::now());
        assert_eq!(g.read(Some(&at(11)), t), Act::Nothing);
        assert_eq!(g.read(Some(&at(10)), t), Act::Warn(10));
        assert_eq!(g.read(Some(&at(9)), t), Act::Nothing);
        assert_eq!(g.read(Some(&charging(9)), t), Act::Nothing);
        assert_eq!(g.read(Some(&at(9)), t), Act::Warn(9));
        assert_eq!(g.due(), None, "it hears of the next change");
    }

    #[test]
    fn at_four_percent_it_counts_down_and_shuts_down() {
        let (mut g, t) = nearly_empty();
        assert_eq!(hold(&mut g, t, 80, Some(at(4))), [(20, Act::Countdown), (80, Act::ShutDown)]);
        assert!(g.deciding(), "no sleeping halfway");
        assert_eq!(g.due(), Some(t + 140 * S), "and tries again if it's still on");
    }

    #[test]
    fn the_charger_calls_it_off() {
        let (mut g, t) = nearly_empty();
        assert_eq!(hold(&mut g, t, 70, Some(at(4))), [(20, Act::Countdown)]);
        assert!(g.deciding());
        assert_eq!(g.read(Some(&charging(4)), t + 75 * S), Act::CallOff);
        assert_eq!((g.deciding(), g.due()), (false, None));
    }

    #[test]
    fn a_missing_reading_calls_it_off_too() {
        let (mut g, t) = nearly_empty();
        hold(&mut g, t, 40, Some(at(4)));
        assert_eq!(g.read(None, t + 45 * S), Act::CallOff);
        assert_eq!(hold(&mut g, t + 50 * S, 80, Some(at(4))), [(20, Act::Countdown), (80, Act::ShutDown)]);
        assert!(hold(&mut g, t, 600, None).is_empty());
    }

    #[test]
    fn readings_told_in_a_burst_count_once() {
        let (mut g, t) = nearly_empty();
        for i in 0..10 {
            assert_eq!(g.read(Some(&at(3)), t + i * S / 10), Act::Nothing);
        }
    }

    #[test]
    fn a_jump_shuts_nothing_down() {
        let (mut g, t) = (Guard::default(), Instant::now());
        g.read(Some(&at(60)), t);
        // Stuck at 0 for an hour: warned about, once.
        assert_eq!(hold(&mut g, t, 3600, Some(at(0))), [(0, Act::Warn(0))]);
        // And back, and to and fro.
        for i in 0..100 {
            let p = if i % 2 == 0 { 60 } else { 0 };
            let act = g.read(Some(&at(p)), t + (4000 + i * 10) * S);
            assert!(matches!(act, Act::Nothing | Act::Warn(0)), "{act:?}");
        }
    }

    #[test]
    fn a_worn_battery_that_did_drop_is_believed_once_it_goes_on_falling() {
        let (mut g, t) = (Guard::default(), Instant::now());
        g.read(Some(&at(20)), t);
        hold(&mut g, t, 300, Some(at(4)));
        assert_eq!(hold(&mut g, t + 310 * S, 80, Some(at(3))), [(20, Act::Countdown), (80, Act::ShutDown)]);
    }

    #[test]
    fn started_at_three_percent_it_waits_to_see_it_fall() {
        let (mut g, t) = (Guard::default(), Instant::now());
        assert_eq!(hold(&mut g, t, 900, Some(at(3))), [(0, Act::Warn(3))]);
        assert_eq!(hold(&mut g, t + 910 * S, 20, Some(at(2))), [(20, Act::Countdown)]);
    }

    #[test]
    fn asleep_it_may_have_lost_more() {
        let (mut g, t) = (Guard::default(), Instant::now());
        g.read(Some(&at(24)), t);
        g.slept(3600);
        assert_eq!(hold(&mut g, t, 20, Some(at(4))), [(20, Act::Countdown)]);
    }

    #[test]
    fn an_unknown_state_isnt_running_from_the_battery() {
        let (mut g, t) = nearly_empty();
        let unknown = Battery { state: BatteryState::Unknown, ..at(2) };
        assert!(hold(&mut g, t, 600, Some(unknown)).is_empty());
    }
}
