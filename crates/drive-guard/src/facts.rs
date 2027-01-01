//! What the message says that may tell a bad drive from a bad port: how long the computer
//! slept, how the wakes before this one went, what the kernel said about the drive's port,
//! and whether the drive came back, and where. Nothing in it tells one drive from another.

use std::time::Duration;

/// Sooner than this after the wake is as it woke.
const AT_ONCE: Duration = Duration::from_secs(1);

/// Where the drive is plugged in.
#[derive(Debug, Clone, Default)]
pub struct Port {
    /// As the kernel names it, such as 2-1: the first port of the second bus.
    pub name: String,
    /// The same socket's other name: one is for USB 3, the other for USB 2.
    pub other: Option<String>,
    /// The kind of drive (`idVendor=…, idProduct=…`), to know it by when it comes back.
    /// Never shown.
    pub kind: String,
}

/// What the kernel said of the port and the drive since the sleep.
pub struct Story {
    port: Option<Port>,
    /// What went wrong, each once, and how long after the wake.
    faults: Vec<(&'static str, Duration)>,
    /// The speed of what was last plugged in at each port.
    new: Vec<(String, String)>,
    /// Where the drive came back, at what speed, and when.
    back: Option<(String, String, Duration)>,
    /// How often it's gone since.
    left_again: usize,
}

impl Story {
    pub fn new(port: Option<Port>) -> Story {
        Story { port, faults: Vec::new(), new: Vec::new(), back: None, left_again: 0 }
    }

    /// Take in a record as /dev/kmsg gives it, heard `after` the wake. Whether it's news.
    pub fn record(&mut self, record: &str, after: Duration) -> bool {
        let Some(port) = &self.port else { return false };
        let Some((head, rest)) = record.split_once(';') else { return false };
        let level = head.split(',').next().and_then(|p| p.parse::<u32>().ok()).map_or(7, |p| p & 7);
        let text = rest.lines().next().unwrap_or_default();
        let bad = level <= 4 || ["error", "fail", "not responding", "annot"].iter().any(|w| text.contains(w));
        if text.starts_with("xhci_hcd") {
            return bad && self.fault("controller error", after);
        }
        let Some((at, said)) = text.strip_prefix("usb ").and_then(|t| t.split_once(": ")) else {
            return false;
        };
        let here = |name: &str| name == port.name || port.other.as_deref() == Some(name);
        // A hub names its ports another way: usb2-port1 is 2-1.
        let hubs = at.strip_prefix("usb").map(|n| n.replace("-port", "-"));
        let bus = port.name.split('-').next();
        if hubs.is_some() && hubs.as_deref() == bus && said.contains("lost power") {
            return self.fault("controller lost power", after);
        }
        if hubs.as_deref().is_some_and(here) {
            return bad && self.fault("port error", after);
        }
        if let Some(speed) = said.strip_prefix("new ").and_then(|s| s.split_once(" USB device")) {
            self.new.retain(|(n, _)| n != at);
            self.new.push((at.to_owned(), speed.0.to_owned()));
            return false;
        }
        if said.starts_with("New USB device found") {
            if port.kind.is_empty() || !said.contains(&port.kind) {
                return false;
            }
            let speed = self.new.iter().find(|(n, _)| n == at).map_or("unknown", |(_, s)| s);
            self.back = Some((at.to_owned(), speed.to_owned(), after));
            return true;
        }
        if said.starts_with("USB disconnect") {
            if self.back.as_ref().is_some_and(|(n, ..)| n == at) {
                self.back = None;
                self.left_again += 1;
                return true;
            }
            return here(at) && self.fault("disconnect", after);
        }
        if !here(at) {
            return false;
        }
        if said.starts_with("reset ") {
            self.fault("reset", after)
        } else {
            bad && self.fault("error", after)
        }
    }

    fn fault(&mut self, what: &'static str, after: Duration) -> bool {
        let first = self.faults.iter().all(|(w, _)| *w != what);
        if first {
            self.faults.push((what, after));
        }
        first
    }

    /// What goes after `fine after N ms` when the drive answers, for the log and the
    /// wakes to come: nothing if the port was quiet.
    pub fn in_short(&self) -> String {
        let all: Vec<_> = self.faults.iter().map(|(w, _)| *w).collect();
        if all.is_empty() { String::new() } else { format!(", its port: {}", all.join(", ")) }
    }

    /// The sentences for the message. `before` is what the helpers said at the wakes
    /// before this one.
    pub fn tell(&self, asleep: Duration, before: &[String]) -> Vec<String> {
        let minutes = (asleep.as_secs() + 30) / 60;
        let slept = match minutes {
            0 => "less than a minute".to_owned(),
            1 => "1 minute".to_owned(),
            n => format!("{n} minutes"),
        };
        let mut all = vec![format!("Slept {slept}. Wake {} since Moxon started.", before.len() + 1)];
        all.extend(earlier(before, self.port.is_some()));
        let Some(port) = &self.port else { return all };
        let said: Vec<_> = self.faults.iter().map(|(w, t)| format!("{w} {}", when(*t))).collect();
        let said = if said.is_empty() { "nothing".to_owned() } else { said.join(", ") };
        all.push(format!("This time USB port {} reported: {said}.", port.name));
        let again = match self.left_again {
            0 => String::new(),
            1 => " It came and went once.".to_owned(),
            n => format!(" It came and went {n} times."),
        };
        all.push(match &self.back {
            None => format!("The drive isn't back.{again}"),
            Some((at, speed, t)) => {
                let same = *at == port.name || port.other.as_ref() == Some(at);
                let socket = if same { "the same socket" } else { "another socket" };
                format!("The drive came back {} in {socket}: port {at}, {speed}.{again}", when(*t))
            }
        });
        all
    }
}

fn when(after: Duration) -> String {
    match after.as_secs() {
        _ if after < AT_ONCE => "as it woke".into(),
        s if s < 120 => format!("after {s} s"),
        s => format!("after {} min", s / 60),
    }
}

/// One sentence on the wakes before this one, from the lines `fine after N ms, its port: …`.
fn earlier(before: &[String], usb: bool) -> Option<String> {
    let took = |line: &String| line.split("after ").nth(1)?.split(' ').next()?.parse::<u32>().ok();
    let times: Vec<u32> = before.iter().filter_map(took).collect();
    let (least, most) = (*times.iter().min()?, *times.iter().max()?);
    let s = |ms: u32| format!("{:.1}", ms as f32 / 1000.0);
    let took = if s(least) == s(most) { s(most) } else { format!("{} to {}", s(least), s(most)) };
    let mut said = format!("Before that the drive answered each time, in {took} s");
    let faults: Vec<_> = before
        .iter()
        .enumerate()
        .filter_map(|(i, l)| Some(format!("{} at wake {}", l.split(", its port: ").nth(1)?, i + 1)))
        .collect();
    if usb {
        // The last few, as there may be a night of them.
        let last = &faults[faults.len().saturating_sub(3)..];
        let more = faults.len() - last.len();
        let more = if more > 0 { format!(", and {more} more") } else { String::new() };
        said += &match last {
            [] => "; its port was quiet".to_owned(),
            _ => format!("; its port: {}{more}", last.join("; ")),
        };
    }
    Some(said + ".")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn story() -> Story {
        let kind = "idVendor=0abc, idProduct=1234".to_owned();
        Story::new(Some(Port { name: "2-1".into(), other: Some("1-1".into()), kind }))
    }

    fn hear(s: &mut Story, secs: u64, lines: &[&str]) -> bool {
        let each = |l: &&str| s.record(&format!("6,1,0,-;{l}\n"), Duration::from_secs(secs));
        // Every line counts, so no stopping at the first that's news.
        lines.iter().map(each).filter(|&news| news).count() > 0
    }

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn a_quiet_wake_has_nothing_to_add() {
        let mut s = story();
        assert!(!hear(
            &mut s,
            0,
            &[
                "usb 1-8: reset high-speed USB device number 4 using xhci_hcd",
                "PM: suspend exit",
                "usb 2-1: Product: Some Drive",
                "usb usb1: root hub lost power or was reset",
            ]
        ));
        assert_eq!(s.in_short(), "");
        assert!(hear(&mut s, 0, &["usb 2-1: reset SuperSpeed USB device number 2 using xhci_hcd"]));
        assert_eq!(s.in_short(), ", its port: reset");
    }

    #[test]
    fn tells_what_the_port_did_and_that_the_drive_is_gone() {
        let mut s = story();
        hear(
            &mut s,
            0,
            &[
                "xhci_hcd 0000:00:15.0: xHC error in resume, Reinit",
                "usb usb2: root hub lost power or was reset",
            ],
        );
        hear(
            &mut s,
            3,
            &["usb usb2-port1: Cannot enable. Maybe the USB cable is bad?", "usb 2-1: USB disconnect"],
        );
        let before = ["fine after 199 ms", "fine after 368 ms, its port: reset", "fine after 266 ms"];
        assert_eq!(
            s.tell(HOUR, &before.map(str::to_owned)),
            [
                "Slept 60 minutes. Wake 4 since Moxon started.",
                "Before that the drive answered each time, in 0.2 to 0.4 s; its port: reset at wake 2.",
                "This time USB port 2-1 reported: controller error as it woke, controller lost power as it \
                 woke, port error after 3 s, disconnect after 3 s.",
                "The drive isn't back.",
            ]
        );
    }

    #[test]
    fn tells_where_the_drive_came_back_and_never_what_it_is() {
        let came = |port: &str, speed: &str, id: &str| {
            [
                format!("usb {port}: new {speed} USB device number 9 using xhci_hcd"),
                format!("usb {port}: New USB device found, idVendor=0abc, idProduct={id}, bcdDevice= 1.00"),
            ]
        };
        let last = |s: &Story| s.tell(HOUR, &[]).pop().unwrap();
        let mut s = story();
        hear(&mut s, 2, &["usb 2-1: USB disconnect, device number 2"]);
        let mouse = came("1-2", "low-speed", "9999");
        assert!(!hear(&mut s, 5, &[&mouse[0], &mouse[1]]), "something else was plugged in");
        assert_eq!(last(&s), "The drive isn't back.");
        let same = came("1-1", "high-speed", "1234");
        assert!(hear(&mut s, 14, &[&same[0], &same[1]]));
        assert_eq!(last(&s), "The drive came back after 14 s in the same socket: port 1-1, high-speed.");
        assert!(hear(&mut s, 20, &["usb 1-1: USB disconnect, device number 9"]));
        assert_eq!(last(&s), "The drive isn't back. It came and went once.");
        let other = came("2-5", "SuperSpeed", "1234");
        hear(&mut s, 300, &[&other[0], &other[1]]);
        let end =
            "The drive came back after 5 min in another socket: port 2-5, SuperSpeed. It came and went once.";
        assert_eq!(last(&s), end);
        assert!(s.tell(HOUR, &[]).iter().all(|l| !l.contains("0abc") && !l.contains("1234")));
    }

    #[test]
    fn a_drive_inside_has_no_port() {
        let mut s = Story::new(None);
        assert!(!hear(&mut s, 0, &["usb 2-1: USB disconnect, device number 2"]));
        let before = vec!["fine after 20 ms".to_owned(); 2];
        assert_eq!(
            s.tell(Duration::from_secs(20), &before),
            [
                "Slept less than a minute. Wake 3 since Moxon started.",
                "Before that the drive answered each time, in 0.0 s."
            ]
        );
    }

    #[test]
    fn a_night_of_wakes_is_still_one_sentence() {
        let before = vec!["fine after 300 ms, its port: reset".to_owned(); 30];
        let all = story().tell(HOUR, &before);
        assert!(all[1].ends_with("reset at wake 29; reset at wake 30, and 27 more."), "{}", all[1]);
    }
}
