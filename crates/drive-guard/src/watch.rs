//! What to do about the drive after a wake. Only decides: nothing here reads or waits.

use std::time::{Duration, Instant};

/// How long the drive gets to answer after the wake.
pub const WAIT: Duration = Duration::from_secs(10);
/// With the lid closed, the drive gone and no charger, how long until the computer turns
/// off. On the charger it stays on, so that the message is there when the lid opens.
pub const CLOSED: Duration = Duration::from_secs(3 * 60);
/// At this much of its charge or less, the battery is about to run out: as the
/// compositor's own limit.
pub const CRITICAL: u8 = 4;
/// For how long the battery has to say so. Gauges get single readings wrong.
pub const CRITICAL_FOR: Duration = Duration::from_secs(60);

/// How the drive is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drive {
    /// It was read, and what's mounted from it works.
    Fine,
    /// It was read, but the kernel has already given up on what's mounted from it.
    Broken,
    /// Reading it fails.
    Gone,
    /// A read hasn't returned. It may only be slow.
    Silent,
}

/// The rest of what's known.
#[derive(Debug, Clone, Copy, Default)]
pub struct Around {
    pub lid_closed: bool,
    /// The charger is plugged in.
    pub charger: bool,
    /// The battery's charge in percent, while it's being used up.
    pub draining: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Wait,
    /// All is well: the helper isn't needed.
    GoOn,
    /// Show the message. From here on there's no going on.
    Tell,
    TurnOff(Why),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    LidClosed,
    Battery,
}

pub struct Watch {
    woke: Instant,
    told: bool,
    /// Since when the lid has been closed, on battery, with the drive gone for good.
    closed: Option<Instant>,
    critical: Option<Instant>,
}

impl Watch {
    pub fn new(woke: Instant) -> Watch {
        Watch { woke, told: false, closed: None, critical: None }
    }

    /// What to do at `now`. Called over and over, until it says to go on or turn off.
    pub fn step(&mut self, drive: Drive, around: Around, now: Instant) -> Act {
        let waited = now.duration_since(self.woke) >= WAIT;
        if !self.told {
            match drive {
                Drive::Fine => return Act::GoOn,
                // Waiting can't bring it back.
                Drive::Broken => return self.tell(),
                Drive::Gone if waited => return self.tell(),
                // With the lid closed nobody is there to tell, and it may yet answer.
                Drive::Silent if waited && !around.lid_closed => return self.tell(),
                _ => {}
            }
        }
        // Only a drive that fails to be read: one that's silent may be slow.
        let gone = self.told && drive == Drive::Gone;
        let since = |was: Option<Instant>, is: bool| is.then(|| was.unwrap_or(now));
        self.closed = since(self.closed, gone && around.lid_closed && !around.charger);
        self.critical = since(self.critical, waited && around.draining.is_some_and(|p| p <= CRITICAL));
        let over = |since: Option<Instant>, limit| since.is_some_and(|t| now.duration_since(t) >= limit);
        if over(self.critical, CRITICAL_FOR) {
            return Act::TurnOff(Why::Battery);
        }
        if over(self.closed, CLOSED) {
            return Act::TurnOff(Why::LidClosed);
        }
        Act::Wait
    }

    fn tell(&mut self) -> Act {
        self.told = true;
        Act::Tell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: Around = Around { lid_closed: false, charger: false, draining: Some(60) };
    const SHUT: Around = Around { lid_closed: true, ..OPEN };
    /// Some laptops say they're discharging when they're full, on the charger too.
    const CHARGER: Around = Around { charger: true, ..SHUT };

    /// Steps once a second from `from` to `to` after the wake; the first thing to do
    /// other than wait, and when.
    fn steps(w: &mut Watch, from: u64, to: u64, drive: Drive, around: Around) -> Option<(u64, Act)> {
        (from..=to).find_map(|s| {
            let act = w.step(drive, around, w.woke + Duration::from_secs(s));
            (act != Act::Wait).then_some((s, act))
        })
    }

    fn watch() -> Watch {
        Watch::new(Instant::now())
    }

    #[test]
    fn a_drive_that_answers_changes_nothing() {
        for around in [OPEN, SHUT] {
            assert_eq!(steps(&mut watch(), 0, 5, Drive::Fine, around), Some((0, Act::GoOn)));
        }
    }

    #[test]
    fn one_back_within_ten_seconds_is_fine() {
        for before in [Drive::Gone, Drive::Silent] {
            let mut w = watch();
            assert_eq!(steps(&mut w, 0, 9, before, OPEN), None);
            assert_eq!(steps(&mut w, 9, 9, Drive::Fine, OPEN), Some((9, Act::GoOn)));
        }
    }

    #[test]
    fn one_back_too_late_for_its_files_is_told_at_once() {
        let mut w = watch();
        assert_eq!(steps(&mut w, 0, 3, Drive::Gone, OPEN), None);
        assert_eq!(steps(&mut w, 4, 9, Drive::Broken, OPEN), Some((4, Act::Tell)));
    }

    #[test]
    fn one_thats_gone_is_told_and_nothing_goes_on_after_that() {
        let mut w = watch();
        assert_eq!(steps(&mut w, 0, 60, Drive::Gone, OPEN), Some((10, Act::Tell)));
        assert_eq!(steps(&mut w, 11, 7200, Drive::Gone, OPEN), None, "told once, and never turned off");
        assert_eq!(steps(&mut w, 7201, 7300, Drive::Fine, OPEN), None, "back, it's too late");
    }

    #[test]
    fn with_the_lid_closed_it_turns_off_after_a_few_minutes() {
        let mut w = watch();
        assert_eq!(steps(&mut w, 0, 60, Drive::Gone, SHUT), Some((10, Act::Tell)));
        assert_eq!(steps(&mut w, 11, 600, Drive::Gone, SHUT), Some((191, Act::TurnOff(Why::LidClosed))));
    }

    #[test]
    fn on_the_charger_it_stays_on_until_thats_pulled() {
        let mut w = watch();
        assert_eq!(steps(&mut w, 0, 60, Drive::Gone, CHARGER), Some((10, Act::Tell)));
        assert_eq!(steps(&mut w, 11, 36_000, Drive::Gone, CHARGER), None, "all night");
        let off = Some((36_181, Act::TurnOff(Why::LidClosed)));
        assert_eq!(steps(&mut w, 36_001, 40_000, Drive::Gone, SHUT), off);
        let mut w = watch();
        steps(&mut w, 0, 10, Drive::Gone, SHUT);
        assert_eq!(steps(&mut w, 11, 180, Drive::Gone, SHUT), None);
        assert_eq!(steps(&mut w, 181, 400, Drive::Gone, CHARGER), None, "plugged in in time");
    }

    #[test]
    fn opening_the_lid_starts_that_over() {
        let mut w = watch();
        steps(&mut w, 0, 10, Drive::Gone, SHUT);
        assert_eq!(steps(&mut w, 11, 180, Drive::Gone, SHUT), None);
        assert_eq!(steps(&mut w, 181, 900, Drive::Gone, OPEN), None);
        assert_eq!(steps(&mut w, 901, 2000, Drive::Gone, SHUT), Some((1081, Act::TurnOff(Why::LidClosed))));
    }

    #[test]
    fn a_slow_drive_or_one_that_can_be_read_never_turns_it_off() {
        let mut w = watch();
        assert_eq!(steps(&mut w, 0, 7200, Drive::Silent, SHUT), None, "nor is there anyone to tell");
        assert_eq!(steps(&mut w, 7201, 7201, Drive::Fine, SHUT), Some((7201, Act::GoOn)));
        for drive in [Drive::Silent, Drive::Broken] {
            let mut w = watch();
            assert_eq!(steps(&mut w, 10, 10, drive, OPEN), Some((10, Act::Tell)));
            assert_eq!(steps(&mut w, 11, 7200, drive, SHUT), None);
        }
    }

    #[test]
    fn an_empty_battery_turns_it_off_all_the_same() {
        for (drive, around) in
            [(Drive::Gone, OPEN), (Drive::Broken, SHUT), (Drive::Silent, SHUT), (Drive::Gone, CHARGER)]
        {
            let mut w = watch();
            steps(&mut w, 0, 10, drive, around);
            let low = |p| Around { draining: Some(p), ..around };
            assert_eq!(steps(&mut w, 11, 60, drive, low(CRITICAL + 1)), None);
            // One wrong reading, then a right one.
            assert_eq!(steps(&mut w, 61, 90, drive, low(0)), None);
            assert_eq!(steps(&mut w, 91, 91, drive, around), None);
            let off = steps(&mut w, 100, 170, drive, low(CRITICAL));
            assert_eq!(off, Some((160, Act::TurnOff(Why::Battery))), "{drive:?}");
        }
    }
}
