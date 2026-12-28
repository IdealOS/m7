//! `osctl battery`: what sysmond says of the device's battery, on one line.

use std::io::Write;

use bus_client::Client;
use protocol::sysmon::{Battery, BatteryState, BatteryStatus, SERVICE, method};
use serde_json::Value;

pub async fn run(bus: &Client, out: &mut impl Write) -> Result<(), String> {
    let answer = bus.request(SERVICE, method::BATTERY, Value::Null).await.map_err(|e| e.to_string())?;
    let status: BatteryStatus = serde_json::from_value(answer).map_err(|e| e.to_string())?;
    writeln!(out, "{}", status.battery.as_ref().map_or("no battery".into(), line)).map_err(|e| e.to_string())
}

/// "78%, discharging, 3 h 57 min left, 5.5 W, 83% health, 123 cycles".
fn line(b: &Battery) -> String {
    let state = match b.state {
        BatteryState::Charging => "charging",
        BatteryState::Discharging => "discharging",
        BatteryState::Full => "full",
        BatteryState::NotCharging => "plugged in, not charging",
        BatteryState::Unknown if b.plugged_in => "plugged in",
        BatteryState::Unknown => "on battery",
    };
    let mut parts = vec![format!("{}%", b.percent), state.to_owned()];
    if let Some(s) = b.secs_left {
        let until = if b.state == BatteryState::Charging { "until full" } else { "left" };
        parts.push(format!("{} h {} min {until}", s / 3600, s % 3600 / 60));
    }
    parts.extend(b.watts.map(|w| format!("{w:.1} W")));
    parts.extend(b.health.map(|h| format!("{:.0}% health", h * 100.0)));
    parts.extend(b.cycles.map(|c| format!("{c} cycle{}", if c == 1 { "" } else { "s" })));
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_the_battery_says() {
        let mut b = Battery {
            percent: 78,
            state: BatteryState::Discharging,
            plugged_in: false,
            secs_left: Some(14252),
            watts: Some(5.51),
            health: Some(0.828),
            cycles: Some(123),
        };
        assert_eq!(line(&b), "78%, discharging, 3 h 57 min left, 5.5 W, 83% health, 123 cycles");
        (b.secs_left, b.watts, b.health, b.cycles) = (None, None, None, None);
        b.state = BatteryState::NotCharging;
        assert_eq!(line(&b), "78%, plugged in, not charging");
    }
}
