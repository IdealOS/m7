//! A pretend Gmail account, for development without Google (`maild --fake`) and
//! for tests: a few conversations, labels and a history of changes, answered in
//! Gmail's own JSON shapes so the same reading code runs as for the real thing.
//! Tests can deliver mail, delete it, let the history expire and make Gmail
//! unreachable. It has a few contacts too, answered as the People API answers,
//! and a few calendars, answered as the Calendar API answers.

use std::sync::Mutex;

use serde_json::{Value, json};

use crate::gcal::{self, Calendars, EventsPage, EventsQuery, SampleWhen, sample_event};
use crate::gmail::{Brief, Change, Error, Gmail, HistoryPage, Label, ListPage, Profile, Result};
use crate::message::{base64, unbase64};
use crate::people::{self, People, PeoplePage};

/// When the sample mailbox's newest message came: 2026-11-30 09:00 UTC.
pub const NEWEST: i64 = 1_796_029_200_000;
const HOUR: i64 = 3_600_000;
/// The newsletter's logo, a 64-pixel PNG it shows by `cid:`.
const LOGO: &[u8] = include_bytes!("fake-logo.png");

/// One message.
#[derive(Debug, Clone)]
pub struct Msg {
    pub id: String,
    pub thread_id: String,
    pub labels: Vec<String>,
    pub date: i64,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub message_id: String,
    pub in_reply_to: Option<String>,
    pub text: Option<String>,
    pub html: Option<String>,
    /// Name, MIME type and size.
    pub attachments: Vec<(String, String, u64)>,
    /// Pictures the HTML shows by `cid:`: Content-ID, MIME type and bytes.
    pub inline: Vec<(String, String, Vec<u8>)>,
    /// A meeting invite: its text/calendar part (iCalendar).
    pub calendar: Option<String>,
}

struct State {
    email: String,
    /// Oldest first.
    messages: Vec<Msg>,
    labels: Vec<Label>,
    /// History records: (id, change), oldest first.
    history: Vec<(u64, Change)>,
    history_id: u64,
    /// Asking for history older than this is too old.
    history_from: u64,
    next_id: u64,
    failing: Option<Error>,
    /// Contacts: Google's `Person` JSON (with its `etag`), when each last
    /// changed, and whether it's deleted (kept, for incremental syncs).
    contacts: Vec<(Value, u64, bool)>,
    contacts_change: u64,
    /// Sync tokens older than this have expired.
    contacts_from: u64,
    contacts_page: usize,
}

impl State {
    fn record(&mut self, change: Change) {
        self.history_id += 1;
        self.history.push((self.history_id, change));
    }

    fn brief(m: &Msg) -> Brief {
        Brief { id: m.id.clone(), thread_id: m.thread_id.clone(), labels: m.labels.clone() }
    }

    fn check(&self) -> Result<()> {
        self.failing.clone().map_or(Ok(()), Err)
    }
}

/// The pretend account.
pub struct Fake {
    state: Mutex<State>,
    /// What time maild says it is with this account: the real time, or a set one
    /// (pictures of the app that look the same every time).
    clock: Mutex<Option<i64>>,
    /// How many more messages may be fetched before Gmail stops answering
    /// (none: no end), and how many have been.
    fetches: Mutex<(Option<u32>, u32)>,
    calendar: Mutex<FakeCalendar>,
}

/// The pretend account's calendars.
#[derive(Default)]
struct FakeCalendar {
    /// `CalendarListEntry` JSON, and whether it's been removed.
    calendars: Vec<(Value, bool)>,
    /// Events: the calendar, Google's `Event` JSON, when it last changed, and
    /// whether it's cancelled (kept, for incremental syncs).
    events: Vec<(String, Value, u64, bool)>,
    change: u64,
    /// Sync tokens older than this have expired.
    from: u64,
    page: usize,
    /// The queries `events` was asked, in order.
    queries: Vec<EventsQuery>,
    /// Invitations answered: calendar, event, attendee and answer, in order.
    responses: Vec<[String; 4]>,
    /// Events Google hides: invitations from senders the account doesn't know.
    hidden: Vec<String>,
    /// The sample calendars wait to be made until first asked for, so their
    /// days are around the clock as it is set by then.
    sample: bool,
}

impl Fake {
    /// An empty account for `email`.
    pub fn new(email: &str) -> Fake {
        let system = ["INBOX", "SENT", "DRAFT", "SPAM", "TRASH", "STARRED", "IMPORTANT", "UNREAD"];
        let labels = system
            .iter()
            .map(|id| Label { id: (*id).into(), name: (*id).into(), kind: "system".into(), color: None })
            .collect();
        Fake {
            state: Mutex::new(State {
                email: email.into(),
                messages: Vec::new(),
                labels,
                history: Vec::new(),
                history_id: 1000,
                history_from: 0,
                next_id: 1,
                failing: None,
                contacts: Vec::new(),
                contacts_change: 0,
                contacts_from: 0,
                contacts_page: 100,
            }),
            clock: Mutex::new(None),
            fetches: Mutex::new((None, 0)),
            calendar: Mutex::new(FakeCalendar { page: 250, ..FakeCalendar::default() }),
        }
    }

    /// Say it's always `ms` (milliseconds since the Unix epoch) from now on.
    pub fn set_clock(&self, ms: i64) {
        *self.clock.lock().unwrap() = Some(ms);
    }

    /// The time, as this account has it.
    pub fn now(&self) -> i64 {
        self.clock.lock().unwrap().unwrap_or_else(crate::sync::now_ms)
    }

    /// `you@example.com`'s mailbox: a dozen conversations over ten days, a few
    /// unread, one starred, two labels of the user's, an attachment, a reply
    /// sent, and a newsletter with only HTML.
    pub fn sample() -> Fake {
        let fake = Fake::new("you@example.com");
        fake.add_label("Label_1", "Receipts", Some("#16a766"));
        fake.add_label("Label_2", "Travel", Some("#4a86e8"));
        let at = |hours_ago: i64| NEWEST - hours_ago * HOUR;
        let lunch = fake.deliver_at(
            "Rosa Mendes <rosa@example.com>",
            "Lunch on Friday?",
            "Hi!\n\nAre you free for lunch on Friday? There's a new place by the river that does grilled sardines.\n\nRosa",
            at(50),
            &["INBOX"],
            None,
        );
        fake.reply_from_you(&lunch, "Friday works. Half past twelve?", at(49));
        fake.deliver_at(
            "Rosa Mendes <rosa@example.com>",
            "Re: Lunch on Friday?",
            "Perfect, see you there. I'll book a table by the window.",
            at(2),
            &["INBOX", "UNREAD"],
            Some(&lunch),
        );
        fake.deliver_at(
            "Theo Park <theo@example.org>",
            "Photos from the hike",
            "Here are the photos from Saturday. The one from the ridge came out really well.\n\nTheo",
            at(5),
            &["INBOX", "UNREAD", "IMPORTANT"],
            None,
        );
        fake.set_attachments_of_last(vec![
            ("ridge.jpg".into(), "image/jpeg".into(), 2_480_133),
            ("trail-map.pdf".into(), "application/pdf".into(), 1_204),
        ]);
        fake.deliver_html_at(
            "Lisbon Tram Co <news@example.net>",
            "Winter timetable",
            "<html><head><style>p{margin:0 0 12px} .btn{background:#d9480f;color:#fff;padding:8px 16px;\
             border-radius:4px;text-decoration:none;display:inline-block}\
             @media (max-width:480px){.wide{width:100%!important}}</style></head>\
             <body style=\"margin:0;background:#f4f1ea;font-family:Helvetica,Arial,sans-serif\">\
             <table class=\"wide\" width=\"560\" align=\"center\" cellpadding=\"0\" cellspacing=\"0\" bgcolor=\"#ffffff\">\
             <tr><td style=\"padding:24px\"><img src=\"cid:logo@tram\" width=\"48\" height=\"48\" alt=\"Tram Co\" \
             style=\"display:block;margin:0 0 12px\"><h1 style=\"color:#d9480f;margin:0 0 12px\">Winter timetable</h1>\
             <img src=\"https://example.net/img/winter-trams.jpg\" width=\"512\" height=\"200\" \
             alt=\"Trams in the snow on Rua da Graça\" style=\"display:block;margin:0 0 12px\">\
             <p>From December the 28 runs every <b>12 minutes</b>.</p>\
             <table width=\"100%\" cellpadding=\"6\" style=\"border-collapse:collapse;margin-bottom:12px\">\
             <tr style=\"background:#fbe9e0\"><th align=\"left\">Tram</th><th align=\"left\">First</th><th align=\"left\">Last</th></tr>\
             <tr><td>28</td><td>06:10</td><td>23:40</td></tr><tr><td>15</td><td>05:55</td><td>00:20</td></tr></table>\
             <p><a class=\"btn\" href=\"https://example.net/timetable\">See the full timetable</a></p>\
             <p style=\"color:#666;font-size:13px\">Thank you for riding with us &mdash; the Tram Co team. \
             <a href=\"https://example.net/unsubscribe\">Unsubscribe</a></p></td></tr></table></body></html>",
            at(20),
            &["INBOX"],
        );
        fake.set_inline_of_last(vec![("logo@tram".into(), "image/png".into(), LOGO.to_vec())]);
        fake.deliver_at(
            "The Corner Bookshop <orders@example.com>",
            "Your order has shipped",
            "Order 4471: \"The Lighthouse Keeper\" and \"Field Notes\" are on their way.\nThey should arrive on Wednesday.",
            at(30),
            &["INBOX", "Label_1"],
            None,
        );
        fake.deliver_at(
            "Priya Shah <priya@example.com>",
            "Book club: next pick",
            "I vote for something short this month, we all fell behind last time. Any ideas?",
            at(72),
            &["INBOX", "STARRED"],
            None,
        );
        fake.deliver_at(
            "Ben Okafor <ben@example.org>",
            "Flat keys",
            "I left the spare keys with the neighbour at number 14, just in case.",
            at(96),
            &["INBOX"],
            None,
        );
        fake.deliver_at(
            "Air Portugal <noreply@example.net>",
            "Booking confirmed: Lisbon, 12 December",
            "Your flight on 12 December is confirmed. Seat 14A. Check-in opens 24 hours before departure.",
            at(120),
            &["Label_2", "Label_1"],
            None,
        );
        fake.deliver_at(
            "Mara Quinn <mara@example.com>",
            "Gig on Thursday",
            "We're playing at the Blue Hour on Thursday, doors at eight. Would be great to see you.",
            at(150),
            &["INBOX"],
            None,
        );
        fake.deliver_at(
            "Theo Park <theo@example.org>",
            "Saturday hike",
            "Meet at the station at 8? Bring water, it's a long one.",
            at(200),
            &["INBOX"],
            None,
        );
        fake.deliver_at(
            "Water Utility <billing@example.com>",
            "Your November bill",
            "Your bill for November is ready: 23.40. It will be paid by direct debit on the 5th.",
            at(230),
            &["Label_1"],
            None,
        );
        fake.add_contact(json!({
            "names": [{"givenName": "Rosa", "familyName": "Mendes"}],
            "emailAddresses": [{"value": "rosa@example.com", "type": "home"}],
            "phoneNumbers": [{"value": "+351 912 345 678", "type": "mobile"}],
            "addresses": [{
                "formattedValue": "Rua Augusta 1\n1100-048 Lisboa\nPortugal", "type": "home",
                "streetAddress": "Rua Augusta 1", "postalCode": "1100-048", "city": "Lisboa",
                "country": "Portugal", "countryCode": "PT"
            }],
            "birthdays": [{"date": {"month": 4, "day": 12}}],
            "biographies": [{"value": "Planning the Lisbon trip.", "contentType": "TEXT_PLAIN"}]
        }));
        fake.add_contact(json!({
            "names": [{"givenName": "Sam", "familyName": "Okafor"}],
            "emailAddresses": [{"value": "sam@example.com", "type": "work"}],
            "organizations": [{"name": "Example Builders", "title": "Site manager"}]
        }));
        fake.add_contact(json!({
            "names": [{"givenName": "Priya", "familyName": "Natarajan"}],
            "emailAddresses": [{"value": "priya@example.org", "type": "home"}, {"value": "priya@work.example", "type": "work"}],
            "phoneNumbers": [{"value": "+44 20 7946 0958", "type": "work"}],
            "urls": [{"value": "https://priya.example.org"}]
        }));
        fake.calendar.lock().unwrap().sample = true;
        // The history so far is where a new account starts: nothing to replay.
        let mut s = fake.state.lock().unwrap();
        s.history.clear();
        s.history_from = s.history_id;
        drop(s);
        fake
    }

    pub fn add_label(&self, id: &str, name: &str, color: Option<&str>) {
        let mut s = self.state.lock().unwrap();
        s.labels.push(Label {
            id: id.into(),
            name: name.into(),
            kind: "user".into(),
            color: color.map(Into::into),
        });
    }

    fn insert(&self, mut m: Msg) -> Msg {
        let mut s = self.state.lock().unwrap();
        m.id = format!("m{:04}", s.next_id);
        if m.message_id.is_empty() {
            m.message_id = format!("<{}@mail.example.com>", m.id);
        }
        if m.thread_id.is_empty() {
            m.thread_id = format!("t{:04}", s.next_id);
        }
        s.next_id += 1;
        let brief = State::brief(&m);
        s.messages.push(m.clone());
        s.messages.sort_by_key(|m| m.date);
        s.record(Change::Added(brief));
        m
    }

    /// A message arrives from `from`, in `reply_to`'s thread if given.
    pub fn deliver_at(
        &self,
        from: &str,
        subject: &str,
        text: &str,
        date: i64,
        labels: &[&str],
        reply_to: Option<&Msg>,
    ) -> Msg {
        let to = self.state.lock().unwrap().email.clone();
        self.insert(Msg {
            id: String::new(),
            thread_id: reply_to.map(|r| r.thread_id.clone()).unwrap_or_default(),
            labels: labels.iter().map(|l| (*l).into()).collect(),
            date,
            from: from.into(),
            to,
            subject: subject.into(),
            message_id: String::new(),
            in_reply_to: reply_to.map(|r| r.message_id.clone()),
            text: Some(text.into()),
            html: None,
            attachments: Vec::new(),
            inline: Vec::new(),
            calendar: None,
        })
    }

    /// A new unread message in the inbox, now-ish (after the newest).
    pub fn deliver(&self, from: &str, subject: &str, text: &str) -> Msg {
        let newest = self.state.lock().unwrap().messages.last().map_or(NEWEST, |m| m.date);
        self.deliver_at(from, subject, text, newest + 60_000, &["INBOX", "UNREAD"], None)
    }

    pub fn deliver_html_at(&self, from: &str, subject: &str, html: &str, date: i64, labels: &[&str]) -> Msg {
        let m = self.deliver_at(from, subject, "", date, labels, None);
        let mut s = self.state.lock().unwrap();
        let stored = s.messages.iter_mut().find(|x| x.id == m.id).expect("just added");
        stored.text = None;
        stored.html = Some(html.into());
        stored.clone()
    }

    fn set_inline_of_last(&self, inline: Vec<(String, String, Vec<u8>)>) {
        let mut s = self.state.lock().unwrap();
        let id = format!("m{:04}", s.next_id - 1);
        if let Some(m) = s.messages.iter_mut().find(|m| m.id == id) {
            m.inline = inline;
        }
    }

    /// Deliver an invitation to the sample calendar's design review (see
    /// seed_calendars), unread in the inbox: for app-shot's Mail picture, as the
    /// sample mailbox's tests count its mail. Its event is on the day after
    /// NEWEST's at 15:00 UTC, as the sample calendar has it when the clock is on
    /// NEWEST's day.
    pub fn deliver_sample_invite(&self) {
        self.deliver_at(
            "Sam Okafor <sam@example.com>",
            "Invitation: Design review: Calendar",
            "Sam Okafor has invited you to Design review: Calendar.\n\nAgenda:\n1. Month view\n2. Agenda list\n3. What's next",
            NEWEST - HOUR,
            &["INBOX", "UNREAD"],
            None,
        );
        let at =
            |h: i64| gcal::utc_text(gcal::day_start(NEWEST) + 24 * HOUR + h * HOUR).replace(['-', ':'], "");
        self.set_calendar_of_last(format!(
            "BEGIN:VCALENDAR\r\nPRODID:-//Google Inc//Google Calendar 70.9054//EN\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\n\
             BEGIN:VEVENT\r\nDTSTART:{}\r\nDTEND:{}\r\nORGANIZER;CN=Sam Okafor:mailto:sam@example.com\r\n\
             UID:review@google.com\r\nSUMMARY:Design review: Calendar\r\nLOCATION:Meeting room 2\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            at(15),
            at(16)
        ));
    }

    fn set_calendar_of_last(&self, ics: String) {
        let mut s = self.state.lock().unwrap();
        let id = format!("m{:04}", s.next_id - 1);
        if let Some(m) = s.messages.iter_mut().find(|m| m.id == id) {
            m.calendar = Some(ics);
        }
    }

    fn set_attachments_of_last(&self, attachments: Vec<(String, String, u64)>) {
        let mut s = self.state.lock().unwrap();
        let id = format!("m{:04}", s.next_id - 1);
        if let Some(m) = s.messages.iter_mut().find(|m| m.id == id) {
            m.attachments = attachments;
        }
    }

    fn reply_from_you(&self, to: &Msg, text: &str, date: i64) -> Msg {
        let me = self.state.lock().unwrap().email.clone();
        let mut m = self.deliver_at(&me, &format!("Re: {}", to.subject), text, date, &["SENT"], Some(to));
        let mut s = self.state.lock().unwrap();
        let stored = s.messages.iter_mut().find(|x| x.id == m.id).expect("just added");
        stored.to = to.from.clone();
        m.to = to.from.clone();
        m
    }

    /// Message `id` is deleted for good.
    pub fn delete(&self, id: &str) {
        let mut s = self.state.lock().unwrap();
        s.messages.retain(|m| m.id != id);
        s.record(Change::Deleted(id.into()));
    }

    /// Gmail forgets its history up to now: syncing from before needs a full sync.
    pub fn expire_history(&self) {
        let mut s = self.state.lock().unwrap();
        s.history.clear();
        s.history_from = s.history_id;
    }

    /// Every call fails with `error` until called again with None.
    pub fn set_failing(&self, error: Option<Error>) {
        self.state.lock().unwrap().failing = error;
    }

    /// Let only `n` more messages be fetched (none: any number), as Gmail's
    /// quota does when it runs out.
    pub fn limit_fetches(&self, n: Option<u32>) {
        self.fetches.lock().unwrap().0 = n;
    }

    /// How many messages have been fetched.
    pub fn fetched(&self) -> u32 {
        self.fetches.lock().unwrap().1
    }

    /// The messages, oldest first.
    pub fn messages(&self) -> Vec<Msg> {
        self.state.lock().unwrap().messages.clone()
    }

    fn json(m: &Msg, full: bool) -> Value {
        let mut v = json!({
            "id": m.id, "threadId": m.thread_id, "labelIds": m.labels,
            "internalDate": m.date.to_string(),
        });
        if !full {
            return v;
        }
        let snippet: String = m
            .text
            .clone()
            .or_else(|| m.html.as_deref().map(crate::message::html_to_text))
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(100)
            .collect();
        v["snippet"] = snippet.replace('\'', "&#39;").into();
        let mut headers = vec![
            json!({"name": "From", "value": m.from}),
            json!({"name": "To", "value": m.to}),
            json!({"name": "Subject", "value": m.subject}),
            json!({"name": "Message-ID", "value": m.message_id}),
        ];
        if let Some(r) = &m.in_reply_to {
            headers.push(json!({"name": "In-Reply-To", "value": r}));
        }
        let body = |mime: &str, text: &str| {
            json!({"mimeType": mime, "headers": [{"name": "Content-Type", "value": format!("{mime}; charset=UTF-8")}],
                   "body": {"size": text.len(), "data": base64(text.as_bytes(), true)}})
        };
        let mut parts: Vec<Value> = Vec::new();
        if let Some(t) = &m.text {
            parts.push(body("text/plain", t));
        }
        if let Some(h) = &m.html {
            parts.push(body("text/html", h));
        }
        if let Some(c) = &m.calendar {
            // Named, as Google Calendar's own are, so Gmail leaves its bytes out.
            parts.push(json!({"mimeType": "text/calendar", "filename": "invite.ics",
                "headers": [{"name": "Content-Type", "value": "text/calendar; charset=\"UTF-8\"; method=REQUEST"}],
                "body": {"attachmentId": format!("{}-ics", m.id), "size": c.len()}}));
        }
        let mut content = if parts.len() == 1 {
            parts.remove(0)
        } else {
            json!({"mimeType": "multipart/alternative", "parts": parts})
        };
        if !m.inline.is_empty() {
            // The HTML and its pictures, as multipart/related.
            let mut related = vec![content];
            for (i, (cid, mime, bytes)) in m.inline.iter().enumerate() {
                related.push(json!({"mimeType": mime, "filename": format!("image{i}"),
                    "headers": [{"name": "Content-ID", "value": format!("<{cid}>")},
                                {"name": "Content-Disposition", "value": "inline"}],
                    "body": {"attachmentId": format!("{}-cid{i}", m.id), "size": bytes.len()}}));
            }
            content = json!({"mimeType": "multipart/related", "parts": related});
        }
        let payload = if m.attachments.is_empty() {
            content
        } else {
            let mut all = vec![content];
            for (i, (name, mime, size)) in m.attachments.iter().enumerate() {
                all.push(json!({"mimeType": mime, "filename": name,
                                "body": {"attachmentId": format!("{}-att{i}", m.id), "size": size}}));
            }
            json!({"mimeType": "multipart/mixed", "parts": all})
        };
        let mut payload = payload;
        let mut all_headers = headers;
        if let Some(h) = payload.get("headers").and_then(Value::as_array) {
            all_headers.extend(h.iter().cloned());
        }
        payload["headers"] = all_headers.into();
        v["payload"] = payload;
        v
    }

    /// Add a contact (Google's `Person` JSON, without a resource name); its
    /// resource name.
    pub fn add_contact(&self, person: Value) -> String {
        let mut s = self.state.lock().unwrap();
        s.contacts_change += 1;
        let resource = format!("people/c{}", s.contacts.len() + 1);
        let p = Fake::stamped(person, &resource, s.contacts_change);
        let change = s.contacts_change;
        s.contacts.push((p, change, false));
        resource
    }

    /// Change a contact as if on another device.
    pub fn edit_contact(&self, resource: &str, edit: impl FnOnce(&mut Value)) {
        let mut s = self.state.lock().unwrap();
        s.contacts_change += 1;
        let change = s.contacts_change;
        if let Some(c) = s.contacts.iter_mut().find(|c| c.0["resourceName"] == resource) {
            edit(&mut c.0);
            c.0["etag"] = format!("e{change}").into();
            c.1 = change;
        }
    }

    /// Delete a contact as if on another device.
    pub fn remove_contact(&self, resource: &str) {
        let mut s = self.state.lock().unwrap();
        s.contacts_change += 1;
        let change = s.contacts_change;
        if let Some(c) = s.contacts.iter_mut().find(|c| c.0["resourceName"] == resource) {
            (c.1, c.2) = (change, true);
        }
    }

    /// The contacts as Google has them now (not deleted ones).
    pub fn contacts(&self) -> Vec<Value> {
        self.state.lock().unwrap().contacts.iter().filter(|c| !c.2).map(|c| c.0.clone()).collect()
    }

    /// Expire every sync token given so far.
    pub fn expire_contacts_sync(&self) {
        let mut s = self.state.lock().unwrap();
        s.contacts_from = s.contacts_change + 1;
    }

    /// Answer `n` contacts a page.
    pub fn set_contacts_page(&self, n: usize) {
        self.state.lock().unwrap().contacts_page = n.max(1);
    }

    /// `person` with its resource name, etag and display name, as Google fills them in.
    fn stamped(mut person: Value, resource: &str, change: u64) -> Value {
        person["resourceName"] = resource.into();
        person["etag"] = format!("e{change}").into();
        if let Some(n) = person.pointer_mut("/names/0") {
            let given = n.get("givenName").and_then(Value::as_str).unwrap_or("");
            let family = n.get("familyName").and_then(Value::as_str).unwrap_or("");
            let plain = n.get("unstructuredName").and_then(Value::as_str).unwrap_or("");
            let display = format!("{given} {family}").trim().to_owned();
            n["displayName"] = if display.is_empty() { plain.into() } else { display.into() };
        }
        person
    }

    /// Add a calendar to the calendar list (`CalendarListEntry` JSON).
    pub fn add_calendar(&self, entry: Value) {
        self.calendar.lock().unwrap().calendars.push((entry, false));
    }

    /// Take calendar `id` off the calendar list, as if unsubscribed elsewhere.
    pub fn remove_calendar(&self, id: &str) {
        let mut c = self.calendar.lock().unwrap();
        for entry in c.calendars.iter_mut().filter(|e| e.0["id"] == id) {
            entry.1 = true;
        }
    }

    /// Add `event` (Google's `Event` JSON, with its `id`) to calendar `cal`, or
    /// change the one with its id, as if on another device.
    pub fn put_event(&self, cal: &str, mut event: Value) {
        let mut c = self.calendar.lock().unwrap();
        c.change += 1;
        let change = c.change;
        event["etag"] = format!("\"{change}\"").into();
        let id = event["id"].clone();
        match c.events.iter_mut().find(|e| e.0 == cal && e.1["id"] == id) {
            Some(e) => (e.1, e.2, e.3) = (event, change, false),
            None => c.events.push((cal.into(), event, change, false)),
        }
    }

    /// Cancel (delete) event `id` of calendar `cal`, as if on another device.
    pub fn cancel_event(&self, cal: &str, id: &str) {
        let mut c = self.calendar.lock().unwrap();
        c.change += 1;
        let change = c.change;
        if let Some(e) = c.events.iter_mut().find(|e| e.0 == cal && e.1["id"] == id) {
            (e.2, e.3) = (change, true);
        }
    }

    /// Expire every events sync token given so far.
    pub fn expire_events_sync(&self) {
        let mut c = self.calendar.lock().unwrap();
        c.from = c.change + 1;
    }

    /// Answer `n` events a page.
    pub fn set_events_page(&self, n: usize) {
        self.calendar.lock().unwrap().page = n.max(1);
    }

    /// The queries `events` has been asked since the last clear.
    pub fn event_queries(&self) -> Vec<EventsQuery> {
        self.calendar.lock().unwrap().queries.clone()
    }

    pub fn clear_event_queries(&self) {
        self.calendar.lock().unwrap().queries.clear();
    }

    /// Make the sample calendars, around today as the clock has it, if they're
    /// still to make: a primary one and a family one shown, and holidays not.
    fn seed_calendars(&self) {
        if !std::mem::take(&mut self.calendar.lock().unwrap().sample) {
            return;
        }
        let today = gcal::day_start(self.now());
        let day = |n: i64| today + n * 24 * HOUR;
        let at = |n: i64, h: i64, m: i64| day(n) + h * HOUR + m * 60_000;
        let me = "you@example.com";
        let family = "family1@group.calendar.google.com";
        self.add_calendar(
            json!({"id": me, "summary": me, "primary": true, "selected": true, "accessRole": "owner",
            "backgroundColor": "#4f8fe8", "foregroundColor": "#000000", "timeZone": "UTC"}),
        );
        self.add_calendar(json!({"id": family, "summary": "Family", "selected": true, "accessRole": "owner",
            "backgroundColor": "#e8a13a", "foregroundColor": "#000000", "timeZone": "UTC"}));
        self.add_calendar(json!({"id": "en.usa#holiday@group.v.calendar.google.com", "summary": "Holidays",
            "accessRole": "reader", "backgroundColor": "#16a765"}));
        let timed = |id: &str, title: &str, start_ms: i64, minutes: i64| {
            sample_event(id, title, SampleWhen::At { start_ms, minutes })
        };
        // A standup each weekday, as Google expands a repeating event.
        for n in -14..=21 {
            let weekday = (today / (24 * HOUR) + n + 3).rem_euclid(7); // 0 is Monday
            if weekday < 5 {
                let mut e = timed(&format!("standup_{n}"), "Standup", at(n, 9, 30), 15);
                e["recurringEventId"] = "standup".into();
                e["hangoutLink"] = "https://meet.google.com/abc-defg-hij".into();
                self.put_event(me, e);
            }
        }
        let mut lunch = timed("lunch", "Lunch with Rosa", at(0, 12, 30), 60);
        lunch["location"] = "Café Lisboa, Rua Augusta 1".into();
        self.put_event(me, lunch);
        let mut review = timed("review", "Design review: Calendar", at(1, 15, 0), 60);
        review["description"] = "Agenda:\n1. Month view\n2. Agenda list\n3. What's next".into();
        review["organizer"] = json!({"email": "sam@example.com", "displayName": "Sam Okafor"});
        review["attendees"] = json!([
            {"email": me, "self": true, "responseStatus": "accepted"},
            {"email": "sam@example.com", "displayName": "Sam Okafor", "organizer": true, "responseStatus": "accepted"},
            {"email": "priya@example.org", "displayName": "Priya Natarajan", "responseStatus": "tentative"}
        ]);
        review["hangoutLink"] = "https://meet.google.com/xyz-abcd-efg".into();
        // The invitation in the sample mail is to it.
        review["iCalUID"] = "review@google.com".into();
        self.put_event(me, review);
        self.put_event(me, timed("dentist", "Dentist", at(2, 10, 0), 45));
        self.put_event(me, timed("planning", "Quarter planning", at(-2, 14, 0), 90));
        self.put_event(me, timed("haircut", "Haircut", at(-6, 17, 30), 30));
        self.put_event(
            me,
            sample_event("trip", "Lisbon trip", SampleWhen::AllDay { date_ms: day(5), days: 3 }),
        );
        self.put_event(me, timed("concert", "Concert", at(12, 19, 30), 150));
        self.put_event(family, timed("dinner", "Dinner at home", at(0, 18, 30), 90));
        self.put_event(
            family,
            sample_event("bday", "Sam's birthday", SampleWhen::AllDay { date_ms: day(3), days: 1 }),
        );
        self.put_event(family, timed("soccer", "Soccer practice", at(7, 10, 0), 60));
        self.put_event(family, timed("market", "Farmers market", at(-1, 9, 0), 120));
        self.put_event(
            "en.usa#holiday@group.v.calendar.google.com",
            sample_event("h1", "A holiday", SampleWhen::AllDay { date_ms: day(4), days: 1 }),
        );
    }

    fn change_labels(s: &mut State, id: &str, add: &[String], remove: &[String]) -> Result<Brief> {
        if let Some(l) = add.iter().find(|l| !s.labels.iter().any(|x| &x.id == *l)) {
            return Err(Error::Rejected(format!("400: Invalid label: {l}")));
        }
        let m = s.messages.iter_mut().find(|m| m.id == id).ok_or(Error::NotFound)?;
        let before = m.labels.clone();
        m.labels.retain(|l| !remove.contains(l));
        for l in add {
            if !m.labels.contains(l) {
                m.labels.push(l.clone());
            }
        }
        let brief = State::brief(m);
        if brief.labels != before {
            s.record(Change::Labels(brief.clone()));
        }
        Ok(brief)
    }
}

impl People for Fake {
    fn connections(&self, page: Option<&str>, sync: Option<&str>) -> Result<PeoplePage> {
        let s = self.state.lock().unwrap();
        s.check()?;
        let since = match sync {
            None => None,
            Some(t) => {
                let n: u64 = t.strip_prefix('s').and_then(|n| n.parse().ok()).ok_or(Error::HistoryExpired)?;
                if n < s.contacts_from {
                    return Err(Error::HistoryExpired);
                }
                Some(n)
            }
        };
        let all: Vec<Value> = s
            .contacts
            .iter()
            .filter(|(_, changed, deleted)| match since {
                Some(n) => *changed > n,
                None => !deleted,
            })
            .map(|(p, _, deleted)| {
                if *deleted {
                    json!({"resourceName": p["resourceName"], "etag": p["etag"], "metadata": {"deleted": true}})
                } else {
                    p.clone()
                }
            })
            .collect();
        let start: usize = page.and_then(|p| p.strip_prefix('p')).and_then(|n| n.parse().ok()).unwrap_or(0);
        let end = (start + s.contacts_page).min(all.len());
        let last = end >= all.len();
        Ok(PeoplePage {
            people: all.get(start..end).unwrap_or_default().to_vec(),
            next_page: (!last).then(|| format!("p{end}")),
            sync_token: last.then(|| format!("s{}", s.contacts_change)),
        })
    }

    fn person(&self, resource: &str) -> Result<Value> {
        let s = self.state.lock().unwrap();
        s.check()?;
        s.contacts
            .iter()
            .find(|c| c.0["resourceName"] == resource && !c.2)
            .map(|c| c.0.clone())
            .ok_or(Error::NotFound)
    }

    fn create(&self, person: &Value) -> Result<Value> {
        self.state.lock().unwrap().check()?;
        let mut p = person.clone();
        if let Some(o) = p.as_object_mut() {
            o.remove("etag");
        }
        let resource = self.add_contact(p);
        self.person(&resource)
    }

    fn update(&self, resource: &str, person: &Value) -> Result<Value> {
        let mut s = self.state.lock().unwrap();
        s.check()?;
        s.contacts_change += 1;
        let change = s.contacts_change;
        let c =
            s.contacts.iter_mut().find(|c| c.0["resourceName"] == resource && !c.2).ok_or(Error::NotFound)?;
        if person.get("etag") != Some(&c.0["etag"]) {
            return Err(Error::Conflict);
        }
        for field in people::UPDATE_FIELDS.split(',') {
            c.0[field] = person.get(field).cloned().unwrap_or(json!([]));
        }
        let updated = Fake::stamped(c.0.clone(), resource, change);
        c.0 = updated.clone();
        c.1 = change;
        Ok(updated)
    }

    fn delete(&self, resource: &str) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        s.check()?;
        s.contacts_change += 1;
        let change = s.contacts_change;
        let c =
            s.contacts.iter_mut().find(|c| c.0["resourceName"] == resource && !c.2).ok_or(Error::NotFound)?;
        (c.1, c.2) = (change, true);
        Ok(())
    }
}

impl Calendars for Fake {
    fn calendar_list(&self) -> Result<Vec<Value>> {
        self.state.lock().unwrap().check()?;
        self.seed_calendars();
        Ok(self.calendar.lock().unwrap().calendars.iter().filter(|c| !c.1).map(|c| c.0.clone()).collect())
    }

    fn events(&self, id: &str, q: &EventsQuery) -> Result<EventsPage> {
        self.state.lock().unwrap().check()?;
        self.seed_calendars();
        let mut c = self.calendar.lock().unwrap();
        c.queries.push(q.clone());
        let since = match &q.sync {
            None => None,
            Some(t) => {
                let n: u64 = t.strip_prefix('s').and_then(|n| n.parse().ok()).ok_or(Error::HistoryExpired)?;
                if n < c.from {
                    return Err(Error::HistoryExpired);
                }
                Some(n)
            }
        };
        // Google matches a window by overlap: ends after `from`, starts before `to`.
        let ms = |e: &Value, k: &str| {
            let w = &e[k];
            w["dateTime"]
                .as_str()
                .and_then(gcal::rfc3339_ms)
                .or_else(|| w["date"].as_str().and_then(gcal::date_ms))
        };
        let all: Vec<Value> = c
            .events
            .iter()
            .filter(|(cal, e, changed, cancelled)| {
                cal == id
                    && !c.hidden.iter().any(|h| e["id"] == h.as_str())
                    && match since {
                        Some(n) => *changed > n,
                        None => {
                            !cancelled
                                && ms(e, "end").is_some_and(|t| t > q.from)
                                && ms(e, "start").is_some_and(|t| t < q.to)
                        }
                    }
            })
            .map(
                |(_, e, _, cancelled)| {
                    if *cancelled { json!({"id": e["id"], "status": "cancelled"}) } else { e.clone() }
                },
            )
            .collect();
        let start: usize =
            q.page.as_deref().and_then(|p| p.strip_prefix('p')).and_then(|n| n.parse().ok()).unwrap_or(0);
        let end = (start + c.page).min(all.len());
        let last = end >= all.len();
        Ok(EventsPage {
            events: all.get(start..end).unwrap_or_default().to_vec(),
            next_page: (!last).then(|| format!("p{end}")),
            sync_token: last.then(|| format!("s{}", c.change)),
        })
    }

    fn insert_event(&self, cal: &str, body: &Value) -> Result<Value> {
        self.state.lock().unwrap().check()?;
        self.seed_calendars();
        self.writable(cal)?;
        let id = format!("new{}", self.calendar.lock().unwrap().change + 1);
        let mut event = body.clone();
        event["id"] = id.clone().into();
        event["status"] = "confirmed".into();
        event["htmlLink"] = format!("https://calendar.google.com/event?eid={id}").into();
        self.put_event(cal, event);
        self.event(cal, &id).ok_or(Error::NotFound)
    }

    fn patch_event(&self, cal: &str, id: &str, body: &Value) -> Result<Value> {
        self.state.lock().unwrap().check()?;
        self.seed_calendars();
        self.writable(cal)?;
        let mut event = self.event(cal, id).ok_or(Error::NotFound)?;
        // A merge: null removes a field, as Google's patch does.
        for (k, v) in body.as_object().into_iter().flatten() {
            match (v, k.as_str()) {
                (Value::Object(when), "start" | "end") => {
                    for (wk, wv) in when {
                        if wv.is_null() {
                            event[k].as_object_mut().map(|o| o.remove(wk));
                        } else {
                            event[k][wk] = wv.clone();
                        }
                    }
                }
                (Value::Null, _) => {
                    event.as_object_mut().map(|o| o.remove(k));
                }
                _ => event[k] = v.clone(),
            }
        }
        self.put_event(cal, event);
        self.event(cal, id).ok_or(Error::NotFound)
    }

    fn delete_event(&self, cal: &str, id: &str) -> Result<()> {
        self.state.lock().unwrap().check()?;
        self.seed_calendars();
        self.writable(cal)?;
        self.event(cal, id).ok_or(Error::NotFound)?;
        self.cancel_event(cal, id);
        Ok(())
    }

    fn respond(&self, cal: &str, id: &str, email: &str, response: &str) -> Result<Value> {
        self.state.lock().unwrap().check()?;
        self.seed_calendars();
        // The event, or for a repeating one (which the fake keeps only as its
        // times) every time of it.
        let times: Vec<Value> = {
            let c = self.calendar.lock().unwrap();
            c.events
                .iter()
                .filter(|e| e.0 == cal && !e.3 && (e.1["id"] == id || e.1["recurringEventId"] == id))
                .map(|e| e.1.clone())
                .collect()
        };
        if times.is_empty() {
            return Err(Error::NotFound);
        }
        for mut event in times.clone() {
            let attendees = event["attendees"].as_array().cloned().unwrap_or_default();
            let mut found = false;
            let mut list: Vec<Value> = attendees
                .into_iter()
                .map(|mut a| {
                    if a["email"] == email {
                        a["responseStatus"] = response.into();
                        found = true;
                    }
                    a
                })
                .collect();
            if !found {
                list.push(json!({"email": email, "self": true, "responseStatus": response}));
            }
            event["attendees"] = list.into();
            self.put_event(cal, event);
        }
        {
            let mut c = self.calendar.lock().unwrap();
            c.responses.push([cal.into(), id.into(), email.into(), response.into()]);
            c.hidden.retain(|h| h != id);
        }
        let first = times[0]["id"].as_str().unwrap_or(id).to_owned();
        self.event(cal, &first).ok_or(Error::NotFound)
    }

    fn events_by_uid(&self, cal: &str, uid: &str) -> Result<Vec<Value>> {
        self.state.lock().unwrap().check()?;
        self.seed_calendars();
        let c = self.calendar.lock().unwrap();
        Ok(c.events
            .iter()
            .filter(|e| e.0 == cal && !e.3 && e.1["iCalUID"] == uid)
            .map(|e| e.1.clone())
            .collect())
    }
}

impl Fake {
    /// Hide event `id`, as Google does an invitation from a sender the account
    /// doesn't know, until it's answered.
    pub fn hide_event(&self, id: &str) {
        self.calendar.lock().unwrap().hidden.push(id.into());
    }

    /// The invitations answered so far: calendar, event, attendee and answer.
    pub fn responses(&self) -> Vec<[String; 4]> {
        self.calendar.lock().unwrap().responses.clone()
    }
}

impl Fake {
    /// Event `id` of calendar `cal` as Google has it, unless it's cancelled.
    pub fn event(&self, cal: &str, id: &str) -> Option<Value> {
        let c = self.calendar.lock().unwrap();
        c.events.iter().find(|e| e.0 == cal && e.1["id"] == id && !e.3).map(|e| e.1.clone())
    }

    /// Refused, as Google does, for a calendar the account may only read.
    fn writable(&self, cal: &str) -> Result<()> {
        let c = self.calendar.lock().unwrap();
        let entry = c.calendars.iter().find(|e| e.0["id"] == cal && !e.1).ok_or(Error::NotFound)?;
        match entry.0["accessRole"].as_str() {
            None | Some("owner" | "writer") => Ok(()),
            Some(_) => Err(Error::Rejected("403: You need to have writer access to this calendar.".into())),
        }
    }
}

impl Gmail for Fake {
    fn profile(&self) -> Result<Profile> {
        let s = self.state.lock().unwrap();
        s.check()?;
        Ok(Profile { email: s.email.clone(), history_id: s.history_id.to_string() })
    }

    fn labels(&self) -> Result<Vec<Label>> {
        let s = self.state.lock().unwrap();
        s.check()?;
        Ok(s.labels.clone())
    }

    fn list(&self, page: Option<&str>, max: u32, query: Option<&str>) -> Result<ListPage> {
        let s = self.state.lock().unwrap();
        s.check()?;
        let from: usize = page.and_then(|p| p.parse().ok()).unwrap_or(0);
        // The searches maild makes: a message by its Message-ID, the inbox,
        // those with an invite, and by date (`before:` and `after:` in seconds since the epoch, as Gmail
        // takes them).
        let mut msgid = None;
        let mut inbox = false;
        let mut ics = false;
        let (mut before, mut after) = (i64::MAX, i64::MIN);
        for term in query.unwrap_or("").split_whitespace() {
            let secs = |v: &str| v.parse::<i64>().map(|s| s * 1000).ok();
            if let Some(v) = term.strip_prefix("rfc822msgid:") {
                msgid = Some(v);
            } else if term == "in:inbox" {
                inbox = true;
            } else if term == "filename:ics" {
                ics = true;
            } else if let Some(t) = term.strip_prefix("before:").and_then(secs) {
                before = t;
            } else if let Some(t) = term.strip_prefix("after:").and_then(secs) {
                after = t;
            }
        }
        let newest_first: Vec<&Msg> = s
            .messages
            .iter()
            .rev()
            .filter(|m| match msgid {
                Some(w) => m.message_id == w,
                None => {
                    !m.labels.iter().any(|l| l == "TRASH" || l == "SPAM")
                        && (!inbox || m.labels.iter().any(|l| l == "INBOX"))
                        && (!ics || m.calendar.is_some())
                        && m.date < before
                        && m.date >= after
                }
            })
            .collect();
        let to = (from + max as usize).min(newest_first.len());
        Ok(ListPage {
            ids: newest_first[from.min(to)..to].iter().map(|m| m.id.clone()).collect(),
            next: (to < newest_first.len()).then(|| to.to_string()),
        })
    }

    fn attachment(&self, message: &str, part: &str) -> Result<Vec<u8>> {
        let s = self.state.lock().unwrap();
        s.check()?;
        let m = s.messages.iter().find(|m| m.id == message).ok_or(Error::NotFound)?;
        let index = |prefix: &str| part.strip_prefix(&format!("{}-{prefix}", m.id))?.parse::<usize>().ok();
        if let Some(i) = index("cid") {
            return m.inline.get(i).map(|x| x.2.clone()).ok_or(Error::NotFound);
        }
        if part == format!("{}-ics", m.id) {
            return m.calendar.as_ref().map(|c| c.clone().into_bytes()).ok_or(Error::NotFound);
        }
        // A PDF's bytes are a small PDF of one page that names it, so it can
        // be opened; any other attachment's are only its size, in zeros.
        let i = index("att").ok_or(Error::NotFound)?;
        let (name, mime, size) = m.attachments.get(i).ok_or(Error::NotFound)?;
        if mime == "application/pdf" {
            return Ok(one_page_pdf(name));
        }
        Ok(vec![0; (*size).min(1 << 20) as usize])
    }

    fn message(&self, id: &str, full: bool) -> Result<Value> {
        let s = self.state.lock().unwrap();
        s.check()?;
        let mut f = self.fetches.lock().unwrap();
        match &mut f.0 {
            Some(0) => return Err(Error::Unreachable("pretend quota used up".into())),
            Some(n) => *n -= 1,
            None => {}
        }
        f.1 += 1;
        s.messages.iter().find(|m| m.id == id).map(|m| Fake::json(m, full)).ok_or(Error::NotFound)
    }

    fn history(&self, start: &str, page: Option<&str>) -> Result<HistoryPage> {
        let s = self.state.lock().unwrap();
        s.check()?;
        let start: u64 = start.parse().map_err(|_| Error::Rejected("bad history id".into()))?;
        if start < s.history_from {
            return Err(Error::HistoryExpired);
        }
        const PAGE: usize = 3;
        let after: Vec<&(u64, Change)> = s.history.iter().filter(|(id, _)| *id > start).collect();
        let from: usize = page.and_then(|p| p.parse().ok()).unwrap_or(0);
        let to = (from + PAGE).min(after.len());
        Ok(HistoryPage {
            changes: after[from.min(to)..to].iter().map(|(_, c)| c.clone()).collect(),
            next: (to < after.len()).then(|| to.to_string()),
            history_id: s.history_id.to_string(),
        })
    }

    fn modify(&self, ids: &[String], add: &[String], remove: &[String]) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        s.check()?;
        for id in ids {
            Fake::change_labels(&mut s, id, add, remove)?;
        }
        Ok(())
    }

    fn trash(&self, id: &str) -> Result<Brief> {
        let mut s = self.state.lock().unwrap();
        s.check()?;
        Fake::change_labels(&mut s, id, &["TRASH".into()], &["INBOX".into()])
    }

    fn untrash(&self, id: &str) -> Result<Brief> {
        let mut s = self.state.lock().unwrap();
        s.check()?;
        Fake::change_labels(&mut s, id, &[], &["TRASH".into()])
    }

    fn send(&self, raw: &[u8], thread: Option<&str>) -> Result<Brief> {
        let (me, thread_ok) = {
            let s = self.state.lock().unwrap();
            s.check()?;
            (s.email.clone(), thread.is_none_or(|t| s.messages.iter().any(|m| m.thread_id == t)))
        };
        if !thread_ok {
            return Err(Error::Rejected("no such thread".into()));
        }
        let text = String::from_utf8_lossy(raw);
        let (head, body) = text.split_once("\r\n\r\n").ok_or(Error::Rejected("no body".into()))?;
        let field = |name: &str| {
            head.split("\r\n").find_map(|l| {
                l.split_once(": ").filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.to_owned())
            })
        };
        let decode = |b: &str| unbase64(&b.split_whitespace().collect::<String>()).unwrap_or_default();
        let as_text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
        // With files, a multipart/mixed message: its text, then each file.
        let mut attachments = Vec::new();
        let boundary = field("Content-Type")
            .and_then(|t| t.split_once("boundary=\"").map(|(_, b)| b.trim_end_matches('"').to_owned()));
        let body = match boundary {
            None => as_text(&decode(body)),
            Some(b) => {
                let mut text = String::new();
                for part in body.split(&format!("--{b}")).skip(1) {
                    let Some((head, bytes)) = part.split_once("\r\n\r\n") else { continue };
                    let kind = head.lines().find_map(|l| l.strip_prefix("Content-Type: ")).unwrap_or("");
                    let name = head.split("filename=\"").nth(1).and_then(|n| n.split('"').next());
                    match name {
                        Some(n) => attachments.push((
                            n.to_owned(),
                            kind.split(';').next().unwrap_or("").to_owned(),
                            decode(bytes).len() as u64,
                        )),
                        None => text = as_text(&decode(bytes)),
                    }
                }
                text
            }
        };
        let to = field("To").unwrap_or_default();
        let mut labels = vec!["SENT".to_string()];
        if to.contains(&me) {
            labels.extend(["INBOX".to_string(), "UNREAD".to_string()]);
        }
        let newest = self.state.lock().unwrap().messages.last().map_or(NEWEST, |m| m.date);
        let m = self.insert(Msg {
            id: String::new(),
            thread_id: thread.unwrap_or_default().into(),
            labels,
            date: newest + 60_000,
            from: me,
            to,
            subject: field("Subject").unwrap_or_default(),
            message_id: field("Message-ID").unwrap_or_default(),
            in_reply_to: field("In-Reply-To"),
            text: Some(body),
            html: None,
            attachments,
            inline: Vec::new(),
            calendar: None,
        });
        Ok(State::brief(&m))
    }
}

/// A PDF of one US Letter page with `title` on it, written out by hand (its
/// cross-reference table needs each object's offset).
fn one_page_pdf(title: &str) -> Vec<u8> {
    let text: String = title
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .filter(|c| !"()\\".contains(*c))
        .collect();
    let content = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_owned(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for at in offsets {
        out.extend(format!("{at:010} 00000 n \n").bytes());
    }
    out.extend(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_mailbox_reads_like_gmail() {
        let g = Fake::sample();
        let all = g.messages();
        assert_eq!(all.len(), 12);
        let page = g.list(None, 5, None).unwrap();
        assert_eq!(page.ids.len(), 5);
        assert_eq!(page.ids[0], all.last().unwrap().id, "newest first");
        let rest = g.list(page.next.as_deref(), 100, None).unwrap();
        assert_eq!((rest.ids.len(), rest.next), (7, None));

        // Each message reads as an email, threads and attachments included.
        for m in &all {
            let e = crate::message::email_from(&g.message(&m.id, true).unwrap()).unwrap();
            assert_eq!(e["threadId"], m.thread_id.as_str());
        }
        let lunch: Vec<_> = all.iter().filter(|m| m.subject.contains("Lunch")).collect();
        assert_eq!(lunch.len(), 3);
        assert!(lunch.iter().all(|m| m.thread_id == lunch[0].thread_id));
        let photos = all.iter().find(|m| m.subject == "Photos from the hike").unwrap();
        let e = crate::message::email_from(&g.message(&photos.id, true).unwrap()).unwrap();
        assert_eq!(e["attachments"][0]["name"], "ridge.jpg");
        let news = all.iter().find(|m| m.subject == "Winter timetable").unwrap();
        let e = crate::message::email_from(&g.message(&news.id, true).unwrap()).unwrap();
        assert!(
            e["text"].as_str().unwrap().starts_with("Winter timetable\n\nFrom December"),
            "{}",
            e["text"]
        );
        assert_eq!(e.get("html"), None, "an HTML-only email keeps its text, not its HTML");
    }

    #[test]
    fn changes_go_in_the_history_which_can_expire() {
        let g = Fake::sample();
        let start = g.profile().unwrap().history_id;
        assert_eq!(g.history(&start, None).unwrap().changes, []);
        let m = g.deliver("Ada <ada@example.com>", "Hello", "Hi");
        g.modify(std::slice::from_ref(&m.id), &[], &["UNREAD".into()]).unwrap();
        g.modify(std::slice::from_ref(&m.id), &[], &["UNREAD".into()]).unwrap();
        g.delete(&m.id);
        let page = g.history(&start, None).unwrap();
        assert!(
            matches!(&page.changes[..], [Change::Added(_), Change::Labels(b), Change::Deleted(_)] if b.labels == ["INBOX"]),
            "{page:?}"
        );
        g.expire_history();
        assert_eq!(g.history(&start, None), Err(Error::HistoryExpired));
        g.set_failing(Some(Error::Unreachable("offline".into())));
        assert!(matches!(g.profile(), Err(Error::Unreachable(_))));
    }
}
