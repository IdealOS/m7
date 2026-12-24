//! What maild needs from Google Calendar, as a trait: the real API over HTTPS
//! ([`crate::google`]) or the pretend account ([`crate::fake`]).
//!
//! A calendar is kept as a `Calendar` document and each event as an `Event`
//! (schemas `schemas/Calendar.json` and `schemas/Event.json`), made from
//! Google's `CalendarListEntry` and `Event` JSON by [`calendar_from`] and
//! [`event_from`]. Repeating events come expanded by Google (`singleEvents`),
//! one `Event` for each time, so nothing here reads repeat rules.

use serde_json::{Map, Value, json};

use crate::gmail::{Error, Result};

/// The longest text kept in a field, in characters; notes may be longer.
const MAX_TEXT: usize = 2000;
const MAX_NOTES: usize = 20_000;
/// The most attendees kept for an event.
const MAX_ATTENDEES: usize = 200;

/// What to read of one calendar's events: everything in `from..to` (ms since
/// the Unix epoch), or with `sync` only what changed since that sync token
/// (deleted events too, as `cancelled`), anywhere.
#[derive(Debug, Clone, PartialEq)]
pub struct EventsQuery {
    pub page: Option<String>,
    pub sync: Option<String>,
    pub from: i64,
    pub to: i64,
}

/// One page of events.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EventsPage {
    /// Google's `Event` JSON; a deleted one has `status: cancelled`.
    pub events: Vec<Value>,
    pub next_page: Option<String>,
    /// On the last page: where the next incremental sync starts from.
    pub sync_token: Option<String>,
}

/// Google Calendar, as maild uses it. Methods block, like [`crate::gmail::Gmail`]'s.
pub trait Calendars: Send + Sync {
    /// Every calendar in the account's calendar list (`CalendarListEntry` JSON).
    fn calendar_list(&self) -> Result<Vec<Value>>;
    /// A page of calendar `id`'s events ([`Error::HistoryExpired`] if `q.sync`
    /// is too old).
    fn events(&self, id: &str, q: &EventsQuery) -> Result<EventsPage>;
    /// Make an event in calendar `cal` from `body` ([`event_body`]); Google's `Event`.
    fn insert_event(&self, cal: &str, body: &Value) -> Result<Value>;
    /// Change event `id` of calendar `cal` to `body`'s fields (the user's
    /// change wins over one made at Google meanwhile); Google's `Event`
    /// ([`Error::NotFound`] if it's gone).
    fn patch_event(&self, cal: &str, id: &str, body: &Value) -> Result<Value>;
    /// Delete event `id` of calendar `cal` ([`Error::NotFound`] if it's gone already).
    fn delete_event(&self, cal: &str, id: &str) -> Result<()>;
    /// Answer an invitation to event `id` of calendar `cal` as attendee
    /// `email`: `response` is `accepted`, `tentative` or `declined`. Google
    /// tells the organizer. Google's `Event` ([`Error::NotFound`] if it's gone).
    fn respond(&self, cal: &str, id: &str, email: &str, response: &str) -> Result<Value>;
    /// The events of calendar `cal` with iCalendar UID `uid`: a repeating one
    /// itself, not its times (though those changed on their own are there too).
    /// Unlike [`Self::events`], also invitations Google hides, from senders the
    /// account doesn't know.
    fn events_by_uid(&self, cal: &str, uid: &str) -> Result<Vec<Value>>;
}

/// What to PATCH to answer an invitation as `email`: only that attendee, with
/// `attendeesOmitted` so Google leaves the others alone (and lets an attendee
/// who isn't the organizer change just their own answer).
pub fn response_body(email: &str, response: &str) -> Value {
    json!({"attendeesOmitted": true, "attendees": [{"email": email, "responseStatus": response}]})
}

/// `events.list`'s answer.
pub fn page_from(v: &Value) -> Result<EventsPage> {
    if !v.is_object() {
        return Err(Error::Rejected("Google sent a page of events maild couldn't read".into()));
    }
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let events = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(EventsPage { events, next_page: text("nextPageToken"), sync_token: text("nextSyncToken") })
}

fn cut(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n').take(max).collect()
}

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// Whether to keep this calendar: the primary one, and those the user shows in
/// Google Calendar (`selected`), not ones they've hidden there.
pub fn wanted(entry: &Value) -> bool {
    let flag = |k: &str| entry.get(k).and_then(Value::as_bool) == Some(true);
    (flag("primary") || flag("selected")) && !flag("deleted") && !flag("hidden")
}

/// A `Calendar` document's fields from Google's `CalendarListEntry`.
pub fn calendar_from(entry: &Value) -> Option<Map<String, Value>> {
    let id = str_at(entry, "id")?;
    let name = str_at(entry, "summaryOverride").or_else(|| str_at(entry, "summary")).unwrap_or(id);
    let mut m = Map::new();
    m.insert("calendarId".into(), cut(id, MAX_TEXT).into());
    m.insert("name".into(), cut(name, MAX_TEXT).into());
    for (ours, theirs) in
        [("color", "backgroundColor"), ("textColor", "foregroundColor"), ("timeZone", "timeZone")]
    {
        if let Some(v) = str_at(entry, theirs) {
            m.insert(ours.into(), cut(v, 100).into());
        }
    }
    if let Some(role) = str_at(entry, "accessRole") {
        m.insert("access".into(), cut(role, 40).into());
    }
    if entry.get("primary").and_then(Value::as_bool) == Some(true) {
        m.insert("primary".into(), true.into());
    }
    Some(m)
}

/// Whether an event was deleted (an incremental page lists it so).
pub fn is_cancelled(event: &Value) -> bool {
    str_at(event, "status") == Some("cancelled")
}

/// An event's id, if it has one.
pub fn id_of(event: &Value) -> Option<&str> {
    str_at(event, "id")
}

/// When an event starts or ends (Google's `start` / `end`): the text kept in
/// the document (`2026-12-24` all day, or the RFC 3339 time as Google gave it),
/// ms since the Unix epoch (an all-day date at midnight UTC), and the zone.
fn when(v: &Value) -> Option<(String, i64, Option<String>, bool)> {
    let zone = str_at(v, "timeZone").map(|z| cut(z, 100));
    if let Some(date) = str_at(v, "date") {
        let ms = date_ms(date)?;
        return Some((date.to_owned(), ms, zone, true));
    }
    let t = str_at(v, "dateTime")?;
    Some((t.to_owned(), rfc3339_ms(t)?, zone, false))
}

/// An `Event` document's fields from Google's `Event` in calendar `calendar`;
/// none for one with no id or no times maild can read.
pub fn event_from(event: &Value, calendar: &str) -> Option<Map<String, Value>> {
    let id = id_of(event)?;
    let (start, start_ms, zone, all_day) = when(event.get("start")?)?;
    let (end, end_ms, _, _) = when(event.get("end")?)?;
    let mut m = Map::new();
    m.insert("calendar".into(), calendar.into());
    m.insert("eventId".into(), cut(id, 1024).into());
    let title = str_at(event, "summary").map(|t| cut(t, MAX_TEXT)).unwrap_or_default();
    m.insert("title".into(), title.into());
    m.insert("start".into(), start.into());
    m.insert("end".into(), end.into());
    m.insert("startMs".into(), start_ms.into());
    m.insert("endMs".into(), end_ms.max(start_ms).into());
    if all_day {
        m.insert("allDay".into(), true.into());
    }
    if let Some(z) = zone {
        m.insert("timeZone".into(), z.into());
    }
    for (ours, theirs, max) in [
        ("location", "location", MAX_TEXT),
        ("notes", "description", MAX_NOTES),
        ("status", "status", 40),
        ("link", "htmlLink", MAX_TEXT),
        ("videoLink", "hangoutLink", MAX_TEXT),
        ("recurringEventId", "recurringEventId", 1024),
        ("uid", "iCalUID", 1024),
        ("etag", "etag", 200),
    ] {
        if let Some(v) = str_at(event, theirs) {
            m.insert(ours.into(), cut(v, max).into());
        }
    }
    if let Some(ms) = str_at(event, "updated").and_then(rfc3339_ms) {
        m.insert("updated".into(), ms.into());
    }
    if let Some(o) = event.get("organizer").and_then(person) {
        m.insert("organizer".into(), o);
    }
    let attendees: Vec<Value> = event
        .get("attendees")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(person)
        .take(MAX_ATTENDEES)
        .collect();
    if !attendees.is_empty() {
        m.insert("attendees".into(), attendees.into());
    }
    Some(m)
}

/// What to send Google for an `Event` document an app wrote: its title,
/// times, location and notes (attendees and the rest stay as Google has them).
/// For `patch`, a field the app left out is cleared, and the other kind of
/// time (`date` or `dateTime`) is sent as null so Google drops it. Refused
/// for times maild can't read or an end before the start.
pub fn event_body(d: &Map<String, Value>, patch: bool) -> std::result::Result<Value, String> {
    let s = |k: &str| d.get(k).and_then(Value::as_str);
    let all_day = d.get("allDay").and_then(Value::as_bool) == Some(true);
    let (Some(start), Some(end)) = (s("start"), s("end")) else {
        return Err("it needs a start and an end".into());
    };
    let ms = |t: &str| if all_day { date_ms(t) } else { rfc3339_ms(t) };
    let (Some(a), Some(b)) = (ms(start), ms(end)) else {
        let kind =
            if all_day { "dates (2026-12-24)" } else { "times with an offset (2026-12-11T09:30:00-08:00)" };
        return Err(format!("{start:?} to {end:?} aren't {kind}"));
    };
    if b < a || (all_day && b == a) {
        return Err("it ends before it starts".into());
    }
    let when = |t: &str| {
        let mut m = Map::new();
        if all_day {
            m.insert("date".into(), t.into());
            m.insert("dateTime".into(), Value::Null);
            m.insert("timeZone".into(), Value::Null);
        } else {
            m.insert("dateTime".into(), t.into());
            m.insert("date".into(), Value::Null);
            if let Some(z) = s("timeZone") {
                m.insert("timeZone".into(), z.into());
            }
        }
        if !patch {
            m.retain(|_, v| !v.is_null());
        }
        Value::Object(m)
    };
    let mut body = json!({
        "summary": s("title").unwrap_or_default(),
        "start": when(start),
        "end": when(end),
    });
    for (ours, theirs) in [("location", "location"), ("notes", "description")] {
        match s(ours) {
            Some(v) if !v.is_empty() => body[theirs] = v.into(),
            _ if patch => body[theirs] = "".into(),
            _ => {}
        }
    }
    Ok(body)
}

/// An organizer or attendee: `email`, and where Google says, `name`,
/// `response`, `self`, `organizer` and `optional`.
fn person(p: &Value) -> Option<Value> {
    let email = str_at(p, "email")?;
    let mut m = Map::new();
    m.insert("email".into(), cut(email, 320).into());
    if let Some(n) = str_at(p, "displayName") {
        m.insert("name".into(), cut(n, MAX_TEXT).into());
    }
    if let Some(r) = str_at(p, "responseStatus") {
        m.insert("response".into(), cut(r, 40).into());
    }
    for flag in ["self", "organizer", "optional"] {
        if p.get(flag).and_then(Value::as_bool) == Some(true) {
            m.insert(flag.into(), true.into());
        }
    }
    Some(Value::Object(m))
}

/// Days since the Unix epoch of a civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day since the Unix epoch.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

const DAY_MS: i64 = 86_400_000;

/// Midnight UTC of a date (`2026-12-24`), in ms since the Unix epoch.
pub fn date_ms(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| date.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d) * DAY_MS)
}

/// Milliseconds since the Unix epoch from an RFC 3339 time, in UTC (`Z`) or
/// with an offset (`2026-12-11T09:30:00-08:00`), with or without a fraction.
pub fn rfc3339_ms(t: &str) -> Option<i64> {
    let b = t.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') || b[13] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let day = date_ms(t.get(0..10)?)?;
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let rest = t.get(19..)?;
    let (frac, zone) = match rest.strip_prefix('.') {
        Some(r) => {
            let n = r.bytes().take_while(u8::is_ascii_digit).count();
            (&r[..n], &r[n..])
        }
        None => ("", rest),
    };
    let ms = if frac.is_empty() { 0 } else { format!("{frac:0<3}")[..3].parse::<i64>().ok()? };
    let offset = match zone {
        "Z" | "z" => 0,
        z if z.len() == 6 && matches!(&z[..1], "+" | "-") && &z[3..4] == ":" => {
            let mins = z[1..3].parse::<i64>().ok()? * 60 + z[4..6].parse::<i64>().ok()?;
            if z.starts_with('-') { -mins } else { mins }
        }
        _ => return None,
    };
    Some(day + ((h * 60 + mi - offset) * 60 + s) * 1000 + ms)
}

/// `ms` as an RFC 3339 time in UTC, to the second (`2026-12-11T17:30:00Z`).
pub fn utc_text(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    let secs = ms.rem_euclid(DAY_MS) / 1000;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs / 60 % 60, secs % 60)
}

/// The date of `ms` in UTC (`2026-12-11`).
pub fn utc_date(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Midnight UTC at the start of the day `ms` falls in.
pub fn day_start(ms: i64) -> i64 {
    ms.div_euclid(DAY_MS) * DAY_MS
}

/// Google's JSON for an event (tests and the pretend account): an all-day one
/// for `date` and `days` days, or one at `start` for `minutes`.
pub fn sample_event(id: &str, title: &str, when: SampleWhen) -> Value {
    let (start, end) = match when {
        SampleWhen::AllDay { date_ms: d, days } => {
            (json!({"date": utc_date(d)}), json!({"date": utc_date(d + days * DAY_MS)}))
        }
        SampleWhen::At { start_ms: s, minutes } => (
            json!({"dateTime": utc_text(s), "timeZone": "UTC"}),
            json!({"dateTime": utc_text(s + minutes * 60_000), "timeZone": "UTC"}),
        ),
    };
    json!({"id": id, "status": "confirmed", "summary": title, "start": start, "end": end})
}

/// When a [`sample_event`] is.
#[derive(Debug, Clone, Copy)]
pub enum SampleWhen {
    AllDay { date_ms: i64, days: i64 },
    At { start_ms: i64, minutes: i64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_with_offsets_fractions_and_dates() {
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_ms("2026-11-30T09:00:00.123Z"), Some(1_796_029_200_123));
        assert_eq!(rfc3339_ms("2026-11-30T01:00:00-08:00"), Some(1_796_029_200_000));
        assert_eq!(rfc3339_ms("2026-11-30T14:30:00+05:30"), Some(1_796_029_200_000));
        assert_eq!(rfc3339_ms("2026-11-30 09:00"), None);
        assert_eq!(date_ms("2026-11-30"), Some(1_795_996_800_000));
        assert_eq!(date_ms("2026-13-01"), None);
        assert_eq!(utc_text(1_796_029_200_123), "2026-11-30T09:00:00Z");
        assert_eq!(utc_date(-1), "1969-12-31");
        for days in [-800_000, -1, 0, 1, 20_000, 2_000_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn an_event_keeps_its_times_people_and_links() {
        let g = json!({
            "id": "ev1_20261211", "status": "confirmed", "etag": "\"3\"",
            "summary": "Design review", "description": "Agenda:\n1. Calendar",
            "location": "Room 4", "htmlLink": "https://www.google.com/calendar/event?eid=x",
            "hangoutLink": "https://meet.google.com/abc", "recurringEventId": "ev1",
            "updated": "2026-12-01T10:00:00.000Z",
            "start": {"dateTime": "2026-12-11T09:30:00-08:00", "timeZone": "America/Los_Angeles"},
            "end": {"dateTime": "2026-12-11T10:00:00-08:00", "timeZone": "America/Los_Angeles"},
            "organizer": {"email": "sam@example.com", "displayName": "Sam"},
            "attendees": [
                {"email": "you@example.com", "self": true, "responseStatus": "accepted"},
                {"email": "rosa@example.com", "responseStatus": "needsAction", "optional": true},
                {"displayName": "No address"}
            ]
        });
        let e = Value::Object(event_from(&g, "primary").unwrap());
        assert_eq!(e["calendar"], "primary");
        assert_eq!(e["title"], "Design review");
        assert_eq!(e["start"], "2026-12-11T09:30:00-08:00");
        assert_eq!(e["startMs"], rfc3339_ms("2026-12-11T17:30:00Z").unwrap());
        assert_eq!(e["endMs"].as_i64().unwrap() - e["startMs"].as_i64().unwrap(), 30 * 60_000);
        assert_eq!(e["timeZone"], "America/Los_Angeles");
        assert!(e.get("allDay").is_none());
        assert_eq!(e["notes"], "Agenda:\n1. Calendar");
        assert_eq!(e["videoLink"], "https://meet.google.com/abc");
        assert_eq!(e["organizer"], json!({"email": "sam@example.com", "name": "Sam"}));
        assert_eq!(
            e["attendees"],
            json!([
                {"email": "you@example.com", "self": true, "response": "accepted"},
                {"email": "rosa@example.com", "response": "needsAction", "optional": true}
            ])
        );
    }

    #[test]
    fn an_all_day_event_is_dates_and_odd_ones_are_skipped() {
        let g = json!({"id": "h", "summary": "Holiday", "start": {"date": "2026-12-24"}, "end": {"date": "2026-12-26"}});
        let e = Value::Object(event_from(&g, "c").unwrap());
        assert_eq!(
            (e["start"].as_str(), e["end"].as_str(), e["allDay"].as_bool()),
            (Some("2026-12-24"), Some("2026-12-26"), Some(true))
        );
        assert_eq!(e["endMs"].as_i64().unwrap() - e["startMs"].as_i64().unwrap(), 2 * DAY_MS);
        assert!(event_from(&json!({"id": "x", "start": {"date": "soon"}, "end": {}}), "c").is_none());
        assert!(
            event_from(&json!({"start": {"date": "2026-12-24"}, "end": {"date": "2026-12-25"}}), "c")
                .is_none()
        );
        assert_eq!(
            Value::Object(
                event_from(
                    &json!({"id": "u", "start": {"date": "2026-12-24"}, "end": {"date": "2026-12-25"}}),
                    "c"
                )
                .unwrap()
            )["title"],
            ""
        );
    }

    #[test]
    fn calendars_shown_in_google_are_kept_with_their_colors() {
        let primary = json!({"id": "you@example.com", "summary": "you@example.com", "primary": true, "backgroundColor": "#9fe1e7", "foregroundColor": "#000000", "accessRole": "owner", "timeZone": "Europe/Lisbon"});
        let c = Value::Object(calendar_from(&primary).unwrap());
        assert_eq!(
            c,
            json!({"calendarId": "you@example.com", "name": "you@example.com", "color": "#9fe1e7", "textColor": "#000000", "timeZone": "Europe/Lisbon", "access": "owner", "primary": true})
        );
        assert!(wanted(&primary));
        let renamed = json!({"id": "x@group.calendar.google.com", "summary": "Family", "summaryOverride": "Home", "selected": true});
        assert_eq!(calendar_from(&renamed).unwrap()["name"], "Home");
        assert!(wanted(&renamed));
        assert!(!wanted(&json!({"id": "h", "summary": "Holidays"})), "not shown in Google Calendar");
        assert!(!wanted(&json!({"id": "h", "selected": true, "hidden": true})));
    }
}
