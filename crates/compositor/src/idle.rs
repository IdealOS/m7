//! A laptop left alone on battery puts itself to sleep, the whole machine (see
//! [`crate::lid`]), so it doesn't run flat with nobody there.
//!
//! This is apart from the display's own sleep ([`crate::sleep`]), which only darkens the
//! screen: that may be set to never, and applies plugged in too. How long without input it
//! takes is the `power.sleep_after_minutes` setting ([`after_from`]). Plugging the charger
//! in or out starts the time again, and so does the music stopping.
//!
//! When the time is up, what the machine is busy with holds it up ([`Hold`]): the desktop
//! knows of some of that itself, and asks backupd and importd about the rest. It looks
//! again [`AGAIN`] later.
//!
//! An alarm or a timer has to go off, so schedd is asked for the next one before every
//! sleep: this one, the lid's and the Apps menu's. The machine wakes [`AHEAD`] of it, with
//! the screen dark, and unless someone comes it sleeps on some time after it ([`ring_for`]).

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long without input it sleeps after, without a setting.
pub const DEFAULT_AFTER: Duration = Duration::from_secs(15 * 60);

/// How long after something held it up it looks again.
const AGAIN: Duration = Duration::from_secs(60);

/// How long before an alarm it's awake.
const AHEAD: Duration = Duration::from_secs(60);

/// An alarm sooner than this is waited for awake.
const SOON: Duration = Duration::from_secs(180);

/// How long after an alarm the machine sleeps on, which silences it, if nobody has come.
/// With its lid closed it may be in a bag, so not for long; open, for as long as the Clock
/// app rings.
pub fn ring_for(lid_closed: bool) -> Duration {
    Duration::from_secs(if lid_closed { 5 * 60 } else { 10 * 60 })
}

/// SSH's port, for remote logins.
const SSH: u16 = 22;

/// How long without input before a laptop on battery sleeps, from the
/// `power.sleep_after_minutes` setting's value: whole minutes, `0` for never.
/// [`DEFAULT_AFTER`] without the setting, or with anything else. `None` is never.
pub fn after_from(value: Option<&Value>) -> Option<Duration> {
    crate::sleep::minutes(value, DEFAULT_AFTER)
}

/// Why it stays awake although nobody's touching it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Music,
    Video,
    /// The screen is shared, or another computer has the pointer.
    Shared,
    RemoteLogin,
    Backup,
    Import,
}

/// What's asked of the services before sleeping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    Backup,
    Import,
    Alarms,
}

impl Question {
    pub const ALL: [Question; 3] = [Question::Backup, Question::Import, Question::Alarms];

    /// The service, method and params that ask it.
    pub fn request(self) -> (&'static str, &'static str, Value) {
        match self {
            Question::Backup => (protocol::backup::SERVICE, protocol::backup::method::STATUS, Value::Null),
            Question::Import => (protocol::import::SERVICE, protocol::import::method::STATUS, Value::Null),
            Question::Alarms => {
                let params = serde_json::json!({ "all": true });
                (protocol::sched::SERVICE, protocol::sched::method::LIST, params)
            }
        }
    }
}

/// What to do once every question is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Sleep,
    Held(Hold),
    /// An alarm is about to go off.
    Alarm,
    /// Somebody's there after all, or the charger is.
    Never,
}

/// The answers so far.
#[derive(Debug, Default)]
struct Answers {
    left: usize,
    hold: Option<Hold>,
    alarm: Option<i64>,
}

/// When a laptop on battery sleeps by itself.
#[derive(Debug)]
pub struct Idle {
    after: Option<Duration>,
    on_battery: bool,
    /// When the time last started again, other than by input.
    from: Instant,
    /// Not before this, whatever the input.
    not_before: Option<Instant>,
    asking: Option<Answers>,
    /// The next alarm, in milliseconds since 1970, while the machine sleeps by itself.
    alarm: Option<i64>,
}

impl Default for Idle {
    fn default() -> Idle {
        Idle {
            after: Some(DEFAULT_AFTER),
            on_battery: false,
            from: Instant::now(),
            not_before: None,
            asking: None,
            alarm: None,
        }
    }
}

impl Idle {
    /// Sleep after `after` (`None`: never), counted from `now`.
    pub fn set_after(&mut self, after: Option<Duration>, now: Instant) {
        self.after = after;
        self.restart(now);
    }

    /// The charger was plugged in or out at `now`.
    pub fn set_on_battery(&mut self, on_battery: bool, now: Instant) {
        if on_battery != self.on_battery {
            self.on_battery = on_battery;
            self.restart(now);
        }
    }

    /// Count from `now`, as after input.
    pub fn restart(&mut self, now: Instant) {
        self.from = now;
        self.not_before = None;
    }

    /// When it's time, with the last input at `touched`; `None` if it isn't going to be,
    /// or the services are being asked.
    pub fn due(&self, touched: Instant) -> Option<Instant> {
        if self.asking.is_some() { None } else { self.time(touched) }
    }

    fn time(&self, touched: Instant) -> Option<Instant> {
        let at = self.from.max(touched) + self.after.filter(|_| self.on_battery)?;
        Some(self.not_before.map_or(at, |t| t.max(at)))
    }

    /// Something holds it up at `now`: look again in a while.
    pub fn put_off(&mut self, now: Instant) {
        self.not_before = Some(now + AGAIN);
    }

    /// The services are being asked: [`Idle::answered`] follows for each.
    pub fn ask(&mut self) {
        self.asking = Some(Answers { left: Question::ALL.len(), ..Answers::default() });
    }

    /// A service answered at `now` (`wall` in milliseconds since 1970), or couldn't, which
    /// holds nothing up. What to do, with the last one.
    pub fn answered(
        &mut self,
        question: Question,
        answer: Option<Value>,
        touched: Instant,
        now: Instant,
        wall: i64,
    ) -> Option<Verdict> {
        let asking = self.asking.as_mut()?;
        let answer = answer.unwrap_or_default();
        match question {
            // On a drive, or away.
            Question::Backup => {
                if !answer["busy"].is_null() || !answer["offsite"]["busy"].is_null() {
                    asking.hold = Some(Hold::Backup);
                }
            }
            Question::Import => {
                if answer["running"] == true {
                    asking.hold = Some(Hold::Import);
                }
            }
            Question::Alarms => asking.alarm = next_alarm(&answer),
        }
        asking.left -= 1;
        if asking.left > 0 {
            return None;
        }
        let Answers { hold, alarm, .. } = self.asking.take()?;
        if self.time(touched).is_none_or(|t| t > now) {
            return Some(Verdict::Never);
        }
        if let Some(hold) = hold {
            self.put_off(now);
            return Some(Verdict::Held(hold));
        }
        self.alarm = alarm;
        Some(if self.alarm_near(now, wall).is_some() { Verdict::Alarm } else { Verdict::Sleep })
    }

    /// How long until the alarm it sleeps until, if that's about to go off; if so, it
    /// isn't left alone until as long after the alarm as after input.
    pub fn alarm_near(&mut self, now: Instant, wall: i64) -> Option<Duration> {
        let left = self.alarm.map(|at| until(at, wall)).filter(|left| *left <= SOON)?;
        self.alarm = None;
        self.not_before = Some(now + left + self.after.unwrap_or(DEFAULT_AFTER));
        Some(left)
    }

    /// schedd said what's to go off.
    pub fn set_alarm(&mut self, answer: &Value) {
        self.alarm = next_alarm(answer);
    }

    /// How long the machine may sleep, for the alarm's sake, at `wall`.
    pub fn sleep_at_most(&self, wall: i64) -> Option<u64> {
        self.alarm.map(|at| until(at, wall).saturating_sub(AHEAD).as_secs().max(1))
    }

    /// It's awake: no alarm is waited for.
    pub fn forget_alarm(&mut self) {
        self.alarm = None;
    }
}

/// The first time in schedd's list, in milliseconds since 1970.
fn next_alarm(answer: &Value) -> Option<i64> {
    answer["wakeups"].as_array()?.iter().filter_map(|w| w["at"].as_i64()).min()
}

/// From `wall` to `at`, both in milliseconds since 1970.
fn until(at: i64, wall: i64) -> Duration {
    Duration::from_millis(at.saturating_sub(wall).max(0) as u64)
}

/// Whether somebody is logged in to this machine over SSH (which is how it's updated,
/// too), by the kernel's table of connections. `root` is `/`, but for tests.
pub fn remote_login(root: &Path) -> bool {
    ["proc/net/tcp", "proc/net/tcp6"].iter().any(|table| {
        fs::read_to_string(root.join(table)).is_ok_and(|t| {
            t.lines().skip(1).any(|line| {
                // `sl local_address rem_address st ...`, the addresses `ADDRESS:PORT` in hex
                // and 01 an open connection.
                let mut fields = line.split_whitespace().skip(1);
                let port = fields.next().and_then(|a| u16::from_str_radix(a.rsplit(':').next()?, 16).ok());
                port == Some(SSH) && fields.nth(1) == Some("01")
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MIN: Duration = Duration::from_secs(60);
    const WALL: i64 = 1_800_000_000_000;

    /// On battery since the time returned, sleeping after 15 minutes.
    fn on_battery() -> (Idle, Instant) {
        let t0 = Instant::now();
        let mut idle = Idle::default();
        idle.set_on_battery(true, t0);
        (idle, t0)
    }

    /// The verdict at `now` on what backupd, importd and schedd say.
    fn ask(idle: &mut Idle, now: Instant, touched: Instant, says: [Value; 3]) -> Verdict {
        idle.ask();
        assert_eq!(idle.due(touched), None, "asked once");
        let mut verdict = None;
        for (q, a) in Question::ALL.into_iter().zip(says) {
            assert_eq!(verdict, None);
            verdict = idle.answered(q, Some(a), touched, now, WALL);
        }
        verdict.unwrap()
    }

    fn alarm_in(d: Duration) -> Value {
        json!({"wakeups": [{"at": WALL + 9_000_000}, {"at": WALL + d.as_millis() as i64}]})
    }

    #[test]
    fn the_settings_value() {
        assert_eq!(after_from(None), Some(DEFAULT_AFTER));
        assert_eq!(after_from(Some(&json!("soon"))), Some(DEFAULT_AFTER));
        assert_eq!(after_from(Some(&json!(5))), Some(5 * MIN));
        assert_eq!(after_from(Some(&json!(0))), None);
    }

    #[test]
    fn only_on_battery_and_counted_from_the_last_input_or_the_charger() {
        let t0 = Instant::now();
        let mut idle = Idle::default();
        assert_eq!(idle.due(t0), None, "plugged in");
        idle.set_on_battery(true, t0 + 5 * MIN);
        assert_eq!(idle.due(t0), Some(t0 + 20 * MIN));
        assert_eq!(idle.due(t0 + 8 * MIN), Some(t0 + 23 * MIN));
        idle.set_on_battery(true, t0 + 9 * MIN);
        assert_eq!(idle.due(t0), Some(t0 + 20 * MIN), "told again, not changed");
        idle.set_after(None, t0);
        assert_eq!(idle.due(t0), None);
    }

    #[test]
    fn it_sleeps_when_nothing_is_going_on_or_nobody_can_say() {
        let (mut idle, t0) = on_battery();
        let now = t0 + 15 * MIN;
        let quiet = [json!({"offsite": {}}), json!({"running": false}), json!({"wakeups": []})];
        assert_eq!(ask(&mut idle, now, t0, quiet), Verdict::Sleep);
        assert_eq!(idle.sleep_at_most(WALL), None);
        idle.ask();
        let verdicts = Question::ALL.map(|q| idle.answered(q, None, t0, now, WALL));
        assert_eq!(verdicts, [None, None, Some(Verdict::Sleep)]);
    }

    #[test]
    fn a_backup_or_an_import_puts_it_off() {
        for (backup, import, hold) in [
            (json!({"busy": {"drive": "a"}}), json!({}), Hold::Backup),
            (json!({"offsite": {"busy": {"done": 1}}}), json!({}), Hold::Backup),
            (json!({}), json!({"running": true}), Hold::Import),
        ] {
            let (mut idle, t0) = on_battery();
            let now = t0 + 15 * MIN;
            assert_eq!(ask(&mut idle, now, t0, [backup, import, json!({})]), Verdict::Held(hold));
            assert_eq!(idle.due(t0), Some(now + AGAIN));
        }
    }

    #[test]
    fn input_while_asking_keeps_it_awake() {
        let (mut idle, t0) = on_battery();
        let now = t0 + 15 * MIN;
        assert_eq!(ask(&mut idle, now, now, [json!({}), json!({}), json!({})]), Verdict::Never);
        assert_eq!(idle.due(now), Some(now + 15 * MIN));
    }

    #[test]
    fn it_wakes_ahead_of_an_alarm_and_stays_awake_for_it() {
        let (mut idle, t0) = on_battery();
        let now = t0 + 15 * MIN;
        let says = [json!({}), json!({}), alarm_in(30 * MIN)];
        assert_eq!(ask(&mut idle, now, t0, says), Verdict::Sleep);
        assert_eq!(idle.sleep_at_most(WALL), Some(29 * 60));
        assert_eq!(idle.alarm_near(now, WALL + 10 * 60_000), None);
        // Awake a minute ahead.
        let (woke, wall) = (now + 29 * MIN, WALL + 29 * 60_000);
        assert_eq!(idle.alarm_near(woke, wall), Some(MIN));
        assert_eq!(idle.due(t0), Some(woke + MIN + 15 * MIN), "as long after it as after input");
    }

    #[test]
    fn an_alarm_about_to_go_off_is_waited_for() {
        let (mut idle, t0) = on_battery();
        let now = t0 + 15 * MIN;
        let says = [json!({}), json!({}), alarm_in(2 * MIN)];
        assert_eq!(ask(&mut idle, now, t0, says), Verdict::Alarm);
        assert_eq!(idle.due(t0), Some(now + 17 * MIN));
    }

    #[test]
    fn a_remote_login_is_an_open_connection_to_the_ssh_port() {
        let dir = std::env::temp_dir().join(format!("idle-{}", std::process::id()));
        fs::create_dir_all(dir.join("proc/net")).unwrap();
        let table = |line: &str| {
            let head = "  sl  local_address rem_address   st tx_queue rx_queue\n";
            fs::write(dir.join("proc/net/tcp"), format!("{head}{line}\n")).unwrap();
            remote_login(&dir)
        };
        assert!(!table("   0: 00000000:0016 00000000:0000 0A 00000000:00000000"), "listening");
        assert!(table("   1: 2856A8C0:0016 0A56A8C0:D2F1 01 00000000:00000000"));
        assert!(!table("   1: 2856A8C0:D2F1 0A56A8C0:0016 01 00000000:00000000"), "logged in elsewhere");
        assert!(!table("   1: 2856A8C0:0016 0A56A8C0:D2F1 06 00000000:00000000"), "just closed");
        fs::remove_dir_all(&dir).unwrap();
        assert!(!remote_login(&dir));
    }
}
