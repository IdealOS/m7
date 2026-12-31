//! The battery in the top bar: an icon and a percentage, on a device with one. A press
//! opens Activity Monitor, which has the rest. sysmond reads it (see [`crate::bus`]).

use protocol::sysmon::{Battery, BatteryState};

/// The app that has more about the battery.
pub const APP: &str = "org.moxon-os.monitor";
/// At these and under, running from the battery, the bar warns, and then warns louder.
const LOW: u8 = 20;
const CRITICAL: u8 = 10;

/// What the bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    pub percent: u8,
    pub icon: &'static str,
    /// The button's class, in `system.css`.
    pub class: &'static str,
    /// Not shown: whether closing the lid may leave the machine awake (see [`crate::lid`]).
    pub plugged_in: bool,
}

/// What the bar shows for `b`.
pub fn shown(b: &Battery) -> Shown {
    let charging = b.state == BatteryState::Charging;
    let draining = !charging && !b.plugged_in;
    let low = b.percent <= LOW;
    let critical = b.percent <= CRITICAL;
    let icon = match () {
        _ if charging => "battery-charging",
        _ if b.plugged_in => "plug",
        _ if critical => "battery-warning",
        _ if low => "battery-low",
        _ if b.percent <= 80 => "battery-medium",
        _ => "battery-full",
    };
    let class = match () {
        _ if draining && critical => "battery battery-critical",
        _ if draining && low => "battery battery-low",
        _ => "battery",
    };
    Shown { percent: b.percent, icon, class, plugged_in: b.plugged_in }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_follows_the_battery_and_warns_only_when_running_from_it() {
        let show = |percent, state, plugged_in| {
            let s = shown(&Battery {
                percent,
                state,
                plugged_in,
                secs_left: None,
                watts: None,
                health: None,
                cycles: None,
            });
            (s.icon, s.class)
        };
        use BatteryState::*;
        assert_eq!(show(81, Discharging, false), ("battery-full", "battery"));
        assert_eq!(show(80, Discharging, false), ("battery-medium", "battery"));
        assert_eq!(show(21, Discharging, false), ("battery-medium", "battery"));
        assert_eq!(show(20, Discharging, false), ("battery-low", "battery battery-low"));
        assert_eq!(show(10, Discharging, false), ("battery-warning", "battery battery-critical"));
        assert_eq!(show(9, Charging, true), ("battery-charging", "battery"));
        assert_eq!(show(100, Full, true), ("plug", "battery"));
        assert_eq!(show(60, NotCharging, true), ("plug", "battery"));
    }
}
