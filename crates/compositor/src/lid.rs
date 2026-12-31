//! A laptop's lid: closing it puts the machine to sleep, and opening it wakes it.
//!
//! This decides when; session does it (`suspend`), and answers once the machine is
//! awake again. That's when the lid is looked at afresh ([`Lid::woke`]): the event some
//! laptops send as they wake is stale, and going by it would put one just opened back
//! to sleep.
//!
//! A machine that wakes with its lid still closed (something else woke it, or it
//! couldn't sleep) tries again, but waits longer each time ([`AGAIN`]), so one that
//! can't sleep isn't kept busy trying. Closed, it stays awake only while it's plugged
//! in and the desktop is on another screen.
//!
//! Only where [`can_sleep`] says so: the Pi has no such sleep, and there Sleep in the
//! Apps menu turns the display off, as ever.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long the lid has to stay closed: it bounces, and one opened again at once
/// needn't sleep.
const SETTLE: Duration = Duration::from_secs(1);

/// How long after the display goes dark the machine follows, so it's off by then.
const DARK: Duration = Duration::from_millis(300);

/// How long after waking with the lid closed it sleeps again: the first time, the
/// second, and so on; the last from then on.
const AGAIN: [Duration; 4] =
    [Duration::from_secs(10), Duration::from_secs(30), Duration::from_secs(60), Duration::from_secs(300)];

/// How long after waking to look at the battery it sleeps on: session refuses sooner,
/// and the battery is read by then.
const LOOK: Duration = Duration::from_secs(6);

/// What the desktop does about the lid.
#[derive(Debug, Default)]
pub struct Lid {
    closed: bool,
    /// The desktop is on a screen other than the laptop's own.
    external: bool,
    plugged_in: bool,
    /// When to ask for sleep, if the lid is closed until then.
    due: Option<Instant>,
    /// The Apps menu asked for the sleep that's due, whatever the lid says.
    menu: bool,
    /// It woke only to look at the battery: the sleep that's due is the same one going
    /// on, unless someone wakes the display first.
    resuming: bool,
    /// session was asked, and hasn't answered: the machine is on its way to sleep,
    /// asleep, or just awake.
    asked: bool,
    /// How many times in a row it woke with the lid closed.
    again: usize,
}

impl Lid {
    pub fn set_external(&mut self, external: bool) {
        self.external = external;
    }

    /// The charger was plugged in or out at `now`.
    pub fn set_plugged_in(&mut self, plugged_in: bool, now: Instant) {
        if plugged_in != self.plugged_in {
            self.plugged_in = plugged_in;
            self.plan(now, SETTLE);
        }
    }

    /// The lid was closed or opened at `now`. Returns whether that's news.
    pub fn moved(&mut self, closed: bool, now: Instant) -> bool {
        if closed == self.closed {
            return false;
        }
        self.closed = closed;
        self.again = 0;
        self.plan(now, SETTLE);
        true
    }

    /// Whether the machine should be asleep: the lid is closed, and nobody's using it
    /// with another screen.
    pub fn wants_sleep(&self) -> bool {
        self.closed && !(self.external && self.plugged_in)
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Whether the sleep that's due is the Apps menu's.
    pub fn from_menu(&self) -> bool {
        self.menu
    }

    /// Sleep as soon as the display is dark: chosen in the Apps menu, or the lid's
    /// turn has come.
    pub fn ask_soon(&mut self, now: Instant) {
        if !self.asked {
            self.menu |= !self.is_due(now);
            self.due = Some(now + DARK);
        }
    }

    /// Whether the machine is going to sleep, or asleep, already.
    pub fn is_busy(&self) -> bool {
        self.asked || self.due.is_some()
    }

    /// When [`Lid::ask`] is next worth calling.
    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// Whether it's time, at `now`, to ask session for sleep.
    pub fn is_due(&self, now: Instant) -> bool {
        self.due.is_some_and(|at| now >= at)
    }

    /// Sleep is about to be asked for, by the lid or the Apps menu. Returns false if
    /// it was already.
    pub fn ask(&mut self) -> bool {
        self.due = None;
        self.menu = false;
        self.resuming = false;
        !std::mem::replace(&mut self.asked, true)
    }

    /// session answered at `now`, with the machine awake (again, or still) and the lid
    /// `closed`.
    pub fn woke(&mut self, closed: bool, now: Instant) {
        self.asked = false;
        self.menu = false;
        self.resuming = false;
        self.closed = closed;
        if self.wants_sleep() {
            self.plan(now, AGAIN[self.again.min(AGAIN.len() - 1)]);
            self.again += 1;
        } else {
            self.due = None;
            self.again = 0;
        }
    }

    /// session answered at `now` that the machine woke only because its time was up:
    /// sleep on, as before.
    pub fn sleep_on(&mut self, closed: bool, now: Instant) {
        self.sleep_on_at(closed, now + LOOK);
    }

    /// The same, but at `at`: it has something to stay awake for until then.
    pub fn sleep_on_at(&mut self, closed: bool, at: Instant) {
        self.asked = false;
        self.closed = closed;
        self.menu = !closed;
        self.resuming = true;
        self.due = Some(at);
    }

    /// The sleep that's due waits a moment longer than `now`, for an answer.
    pub fn wait(&mut self, now: Instant) {
        self.due = Some(now + DARK);
    }

    /// Whether the sleep that's due only goes on from one the battery interrupted.
    pub fn is_resuming(&self) -> bool {
        self.resuming
    }

    fn plan(&mut self, now: Instant, after: Duration) {
        self.menu = false;
        self.resuming = false;
        self.due = (self.wants_sleep() && !self.asked).then(|| now + after);
    }
}

/// Whether this machine can sleep and is one that's carried about: its firmware offers
/// S3 (`deep`: the kernel's own `s2idle` saves little, and the Pi has only that at
/// most), and it has a lid or a battery. `root` is `/`, but for tests.
pub fn can_sleep(root: &Path) -> bool {
    let has = |file: &str, word: &str| {
        fs::read_to_string(root.join(file))
            .is_ok_and(|s| s.split_whitespace().any(|w| w.trim_matches(['[', ']']) == word))
    };
    has("sys/power/state", "mem")
        && has("sys/power/mem_sleep", "deep")
        && (closed(root).is_some() || has_battery(root))
}

/// Whether the lid is closed, as the firmware says now; `None` without a lid that says.
pub fn closed(root: &Path) -> Option<bool> {
    let lids = fs::read_dir(root.join("proc/acpi/button/lid")).ok()?;
    lids.flatten().find_map(|lid| {
        let state = fs::read_to_string(lid.path().join("state")).ok()?;
        match state.split_whitespace().last()? {
            "closed" => Some(true),
            "open" => Some(false),
            _ => None,
        }
    })
}

/// Whether the machine runs from a battery, not counting a mouse's or a keyboard's.
fn has_battery(root: &Path) -> bool {
    let Ok(supplies) = fs::read_dir(root.join("sys/class/power_supply")) else { return false };
    supplies.flatten().any(|s| {
        let says = |file: &str| fs::read_to_string(s.path().join(file)).unwrap_or_default();
        says("type").trim() == "Battery" && says("scope").trim() != "Device"
    })
}

/// Whether `output` (such as `EmbeddedDisplayPort-1`) is a laptop's own screen.
pub fn is_built_in(output: &str) -> bool {
    ["EmbeddedDisplayPort", "eDP", "LVDS", "DSI"].iter().any(|kind| output.starts_with(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn closed_it_sleeps_once_the_lid_has_settled() {
        let t = Instant::now();
        let mut lid = Lid::default();
        assert!(!lid.moved(false, t), "it starts open");
        assert!(lid.moved(true, t));
        assert!(!lid.is_due(t));
        assert!(lid.is_due(t + S));
        assert!(!lid.moved(true, t + S), "said twice");
        assert!(lid.ask());
        assert!(!lid.ask(), "asked for once");
        assert_eq!(lid.due(), None);
        // Opened, it's awake, and has nothing more to do.
        lid.woke(false, t + 100 * S);
        assert_eq!((lid.wants_sleep(), lid.due()), (false, None));
    }

    #[test]
    fn opened_before_it_settled_it_stays_awake() {
        let t = Instant::now();
        let mut lid = Lid::default();
        lid.moved(true, t);
        lid.moved(false, t + S / 2);
        assert_eq!(lid.due(), None);
    }

    #[test]
    fn woken_with_the_lid_closed_it_sleeps_again_waiting_longer_each_time() {
        let mut t = Instant::now();
        let mut lid = Lid::default();
        lid.moved(true, t);
        for wait in [10, 30, 60, 300, 300, 300] {
            assert!(lid.ask());
            lid.woke(true, t);
            assert_eq!(lid.due(), Some(t + wait * S));
            t += wait * S;
        }
        // Opening it starts that over.
        lid.moved(false, t);
        lid.moved(true, t);
        assert_eq!(lid.due(), Some(t + S));
        lid.ask();
        lid.woke(true, t);
        assert_eq!(lid.due(), Some(t + 10 * S));
    }

    #[test]
    fn an_event_while_it_was_asked_for_asks_no_more() {
        let t = Instant::now();
        let mut lid = Lid::default();
        lid.ask(); // from the menu
        lid.moved(true, t);
        assert_eq!(lid.due(), None);
        // The lid is still closed once it's awake: then it's planned.
        lid.woke(true, t);
        assert_eq!(lid.due(), Some(t + 10 * S));
    }

    #[test]
    fn plugged_in_with_another_screen_it_stays_awake_until_unplugged() {
        let t = Instant::now();
        let mut lid = Lid::default();
        lid.set_external(true);
        lid.set_plugged_in(true, t);
        lid.moved(true, t);
        assert_eq!((lid.wants_sleep(), lid.due()), (false, None));
        lid.set_plugged_in(false, t);
        assert_eq!(lid.due(), Some(t + S));
        lid.set_plugged_in(true, t);
        assert_eq!(lid.due(), None);
        // With only its own screen, being plugged in doesn't keep it awake.
        lid.set_external(false);
        lid.set_plugged_in(false, t);
        lid.set_plugged_in(true, t);
        assert!(lid.wants_sleep());
    }

    #[test]
    fn only_a_machine_that_is_carried_about_and_can_suspend_sleeps() {
        let dir = std::env::temp_dir().join(format!("lid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.as_path();
        let put = |file: &str, says: &str| {
            let at = root.join(file);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, says).unwrap();
        };
        assert!(!can_sleep(root));
        // A PC on a desk.
        put("sys/power/state", "freeze mem disk\n");
        put("sys/power/mem_sleep", "s2idle [deep]\n");
        assert!(!can_sleep(root));
        // With a wireless mouse.
        put("sys/class/power_supply/hidpp_battery_0/type", "Battery\n");
        put("sys/class/power_supply/hidpp_battery_0/scope", "Device\n");
        assert!(!can_sleep(root));
        put("sys/class/power_supply/BAT1/type", "Battery\n");
        assert!(can_sleep(root));
        // A Pi with a battery board.
        put("sys/power/mem_sleep", "[s2idle]\n");
        assert!(!can_sleep(root));
        fs::remove_dir_all(root.join("sys/class/power_supply")).unwrap();
        put("sys/power/mem_sleep", "s2idle [deep]\n");
        assert_eq!(closed(root), None);
        put("proc/acpi/button/lid/LID0/state", "state:      open\n");
        assert_eq!((closed(root), can_sleep(root)), (Some(false), true));
        put("proc/acpi/button/lid/LID0/state", "state:      closed\n");
        assert_eq!(closed(root), Some(true));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_laptops_own_screen_is_known_by_its_connector() {
        assert!(is_built_in("EmbeddedDisplayPort-1"));
        assert!(!is_built_in("DisplayPort-1"));
        assert!(!is_built_in("HDMIA-1"));
    }
}
