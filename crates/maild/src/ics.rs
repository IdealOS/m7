//! Meeting invites: the `text/calendar` part (iCalendar, RFC 5545) a calendar
//! sends with an invitation, read into an `Email`'s `invite` field.
//!
//! Only what Mail shows of an invite is kept: the calendar's `METHOD`
//! (`REQUEST` for an invitation or an update, `CANCEL`, `REPLY` for someone's
//! answer), and the first event's UID, title, place, organizer, times and
//! whether it repeats. Times stay as the invite wrote them, made readable
//! (`2026-12-11T09:30:00`), with their `TZID` as `timeZone`; Mail turns them
//! into the device's time with Temporal, which knows the time zones. A UTC time
//! ends in `Z`; an all-day event's are dates.
//!
//! The UID is the event's `iCalUID` at Google, which an `Event` keeps as `uid`,
//! so Mail finds the synced event and answers through it (see calendar.rs).

use serde_json::{Map, Value, json};

/// The most of an invite read: a hostile one can't make maild work hard.
const MAX_BYTES: usize = 256 * 1024;
const MAX_TEXT: usize = 2000;

/// A content line: its name (upper case), parameters and value.
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// The lines of `text`, unfolded (a line starting with a space or tab
/// continues the one before).
fn lines(text: &str) -> Vec<Line> {
    let mut unfolded: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        match (raw.strip_prefix(' ').or_else(|| raw.strip_prefix('\t')), unfolded.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ if raw.is_empty() => {}
            _ => unfolded.push(raw.to_owned()),
        }
    }
    unfolded.iter().filter_map(|l| parse_line(l)).collect()
}

/// `NAME;P1=v;P2="a;b":value`.
fn parse_line(l: &str) -> Option<Line> {
    // The value starts at the first colon outside quotes.
    let mut quoted = false;
    let mut colon = None;
    for (i, c) in l.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, value) = (&l[..colon], &l[colon + 1..]);
    let mut parts = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (i, c) in head.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                parts.push(&head[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&head[start..]);
    let name = parts.first()?.trim().to_ascii_uppercase();
    if name.is_empty() {
        return None;
    }
    let params = parts[1..]
        .iter()
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.trim().to_ascii_uppercase(), v.trim().trim_matches('"').to_owned()))
        })
        .collect();
    Some(Line { name, params, value: value.to_owned() })
}

/// A TEXT value unescaped: `\n`, `\,`, `\;` and `\\`.
fn text_value(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out.chars().filter(|c| !c.is_control() || *c == '\n').take(MAX_TEXT).collect()
}

/// A DATE or DATE-TIME made readable: `20261211` → `2026-12-11`,
/// `20261211T093000Z` → `2026-12-11T09:30:00Z`. None if it's neither.
fn time_value(v: &str) -> Option<String> {
    let v = v.trim();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (date, rest) = v.split_at(v.len().min(8));
    if date.len() != 8 || !digits(date) {
        return None;
    }
    let date = format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..8]);
    if rest.is_empty() {
        return Some(date);
    }
    let time = rest.strip_prefix('T')?;
    let (hms, z) = match time.strip_suffix('Z') {
        Some(t) => (t, "Z"),
        None => (time, ""),
    };
    if hms.len() != 6 || !digits(hms) {
        return None;
    }
    Some(format!("{date}T{}:{}:{}{z}", &hms[..2], &hms[2..4], &hms[4..6]))
}

/// `mailto:a@b` (any case) as `a@b`.
fn address(v: &str) -> String {
    let v = v.trim();
    let v = if v.len() >= 7 && v[..7].eq_ignore_ascii_case("mailto:") { &v[7..] } else { v };
    v.chars().take(320).collect()
}

/// The invite in iCalendar `text`, as an `Email`'s `invite` field, or None if
/// it has no event with a UID.
pub fn invite_from(text: &str) -> Option<Map<String, Value>> {
    let text = if text.len() > MAX_BYTES {
        let mut end = MAX_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        &text[..end]
    } else {
        text
    };
    let mut method = None;
    let mut event: Option<Vec<Line>> = None;
    let mut depth = 0usize;
    for l in lines(text) {
        match (l.name.as_str(), l.value.trim().to_ascii_uppercase().as_str()) {
            ("BEGIN", "VEVENT") if event.is_none() => {
                event = Some(Vec::new());
                depth = 1;
            }
            ("BEGIN", _) if depth > 0 => depth += 1,
            ("END", _) if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            ("METHOD", m) if event.is_none() => method = Some(m.to_owned()),
            // Only the event's own properties, not its alarms'.
            _ if depth == 1 => event.as_mut()?.push(l),
            _ => {}
        }
    }
    let event = event?;
    let get = |name: &str| event.iter().find(|l| l.name == name);
    let uid = get("UID").map(|l| text_value(&l.value)).filter(|u| !u.trim().is_empty())?;
    let mut m = Map::new();
    m.insert(
        "method".into(),
        method.unwrap_or_else(|| "PUBLISH".into()).chars().take(40).collect::<String>().into(),
    );
    m.insert("uid".into(), uid.chars().take(1024).collect::<String>().into());
    m.insert("title".into(), get("SUMMARY").map(|l| text_value(&l.value)).unwrap_or_default().into());
    if let Some(loc) = get("LOCATION").map(|l| text_value(&l.value)).filter(|s| !s.trim().is_empty()) {
        m.insert("location".into(), loc.into());
    }
    let start_line = get("DTSTART")?;
    let start = time_value(&start_line.value)?;
    let all_day = start.len() == 10;
    if all_day {
        m.insert("allDay".into(), true.into());
    }
    if let Some(tz) = start_line.param("TZID").filter(|_| !all_day && !start.ends_with('Z')) {
        m.insert("timeZone".into(), tz.chars().take(100).collect::<String>().into());
    }
    m.insert("start".into(), start.clone().into());
    match (get("DTEND").and_then(|l| time_value(&l.value)), get("DURATION")) {
        (Some(end), _) => {
            m.insert("end".into(), end.into());
        }
        (None, Some(d)) => {
            m.insert("duration".into(), d.value.trim().chars().take(40).collect::<String>().into());
        }
        (None, None) => {}
    }
    if let Some(o) = get("ORGANIZER") {
        let mut p = json!({"address": address(&o.value)});
        if let Some(cn) = o.param("CN").filter(|c| !c.trim().is_empty()) {
            p["name"] = text_value(cn).into();
        }
        m.insert("organizer".into(), p);
    }
    if get("RRULE").is_some() {
        m.insert("repeats".into(), true.into());
    }
    if let Some(r) = get("RECURRENCE-ID").and_then(|l| time_value(&l.value)) {
        m.insert("recurrenceId".into(), r.into());
    }
    if let Some(s) = get("STATUS") {
        m.insert(
            "status".into(),
            s.value.trim().to_ascii_uppercase().chars().take(40).collect::<String>().into(),
        );
    }
    // A reply says who answered and how.
    if m["method"] == "REPLY"
        && let Some(a) = get("ATTENDEE")
    {
        let mut p = json!({"address": address(&a.value)});
        if let Some(cn) = a.param("CN") {
            p["name"] = text_value(cn).into();
        }
        if let Some(s) = a.param("PARTSTAT") {
            p["response"] = s.to_ascii_uppercase().into();
        }
        m.insert("attendee".into(), p);
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOGLE: &str = "BEGIN:VCALENDAR\r\n\
PRODID:-//Google Inc//Google Calendar 70.9054//EN\r\n\
VERSION:2.0\r\n\
CALSCALE:GREGORIAN\r\n\
METHOD:REQUEST\r\n\
BEGIN:VTIMEZONE\r\n\
TZID:America/Los_Angeles\r\n\
BEGIN:STANDARD\r\n\
DTSTART:19701101T020000\r\n\
END:STANDARD\r\n\
END:VTIMEZONE\r\n\
BEGIN:VEVENT\r\n\
DTSTART;TZID=America/Los_Angeles:20261211T093000\r\n\
DTEND;TZID=America/Los_Angeles:20261211T100000\r\n\
DTSTAMP:20261201T120000Z\r\n\
ORGANIZER;CN=Ana Silva:mailto:ana@example.com\r\n\
UID:abc123@google.com\r\n\
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=\r\n \
TRUE;CN=you@example.com;X-NUM-GUESTS=0:mailto:you@example.com\r\n\
RRULE:FREQ=WEEKLY;BYDAY=FR\r\n\
LOCATION:Room 4\\, second floor\r\n\
SUMMARY:Design review\r\n\
DESCRIPTION:Bring the mockups.\\nThanks!\r\n\
BEGIN:VALARM\r\n\
DESCRIPTION:Not the event's\r\n\
TRIGGER:-P0DT0H10M0S\r\n\
END:VALARM\r\n\
STATUS:CONFIRMED\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    #[test]
    fn a_google_invitation_is_read() {
        let i = Value::Object(invite_from(GOOGLE).unwrap());
        assert_eq!(
            i,
            json!({
                "method": "REQUEST",
                "uid": "abc123@google.com",
                "title": "Design review",
                "location": "Room 4, second floor",
                "start": "2026-12-11T09:30:00",
                "end": "2026-12-11T10:00:00",
                "timeZone": "America/Los_Angeles",
                "organizer": {"address": "ana@example.com", "name": "Ana Silva"},
                "repeats": true,
                "status": "CONFIRMED",
            })
        );
    }

    #[test]
    fn all_day_utc_and_duration_forms() {
        let all_day = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x\nDTSTART;VALUE=DATE:20261224\nDTEND;VALUE=DATE:20261226\nSUMMARY:Holiday\nEND:VEVENT\nEND:VCALENDAR\n";
        let i = invite_from(all_day).unwrap();
        assert_eq!(
            (i["allDay"].clone(), i["start"].clone(), i["end"].clone()),
            (json!(true), json!("2026-12-24"), json!("2026-12-26"))
        );
        assert_eq!(i["method"], "PUBLISH");

        let utc = "BEGIN:VEVENT\nUID:y\nDTSTART;TZID=Ignored:20261211T173000Z\nDURATION:PT45M\nEND:VEVENT\n";
        let i = invite_from(utc).unwrap();
        assert_eq!(i["start"], "2026-12-11T17:30:00Z");
        assert_eq!(i["duration"], "PT45M");
        assert!(i.get("timeZone").is_none() && i.get("end").is_none());
    }

    #[test]
    fn a_cancellation_and_a_reply() {
        let cancel = "METHOD:CANCEL\nBEGIN:VEVENT\nUID:z\nDTSTART:20261211T173000Z\nRECURRENCE-ID:20261211T173000Z\nSTATUS:CANCELLED\nEND:VEVENT\n";
        let i = invite_from(cancel).unwrap();
        assert_eq!((i["method"].clone(), i["status"].clone()), (json!("CANCEL"), json!("CANCELLED")));
        assert_eq!(i["recurrenceId"], "2026-12-11T17:30:00Z");

        let reply = "METHOD:REPLY\nBEGIN:VEVENT\nUID:r\nDTSTART:20261211T173000Z\nATTENDEE;PARTSTAT=accepted;CN=\"Rui, the builder\":MAILTO:rui@example.com\nEND:VEVENT\n";
        let i = invite_from(reply).unwrap();
        assert_eq!(
            i["attendee"],
            json!({"address": "rui@example.com", "name": "Rui, the builder", "response": "ACCEPTED"})
        );
    }

    #[test]
    fn nonsense_is_no_invite() {
        assert!(invite_from("").is_none());
        assert!(invite_from("hello: there").is_none());
        // No UID, or no start.
        assert!(invite_from("BEGIN:VEVENT\nDTSTART:20261211\nEND:VEVENT\n").is_none());
        assert!(invite_from("BEGIN:VEVENT\nUID:a\nDTSTART:soon\nEND:VEVENT\n").is_none());
        // Deeply nested and huge input stays cheap.
        let deep = "BEGIN:VEVENT\nUID:a\nDTSTART:20261211\n".to_owned() + &"BEGIN:X\n".repeat(100_000);
        assert_eq!(invite_from(&deep).unwrap()["uid"], "a");
    }
}
