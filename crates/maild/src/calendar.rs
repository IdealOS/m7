//! Keeping the account's Google calendars as `Calendar` and `Event` documents,
//! both ways.
//!
//! Each calendar the user shows in Google Calendar (and the primary one) is a
//! `Calendar` document, and each of its events from [`PAST_DAYS`] days back to
//! [`AHEAD_DAYS`] days ahead an `Event`, repeating ones expanded by Google into
//! one `Event` for each time. The first sync of a calendar reads that window;
//! after that Google's sync token gives only what changed (deletions too). The
//! window moves with the clock, so on a new day the calendar is read in full
//! again (a sync token doesn't move it), and events that have left it go. An
//! expired token means reading it in full too. A calendar keeps its sync token
//! and the day its window starts (`syncToken`, `window`), and an error Google
//! gave for it alone (`error`); the whole sync's outcome is in
//! `MailAccount.calendar` (`count`, `synced`, `error`).
//!
//! Apps may set `hidden` on a `Calendar` to stop showing it; a sync leaves that
//! alone.
//!
//! **From apps**, as with contacts: an app writes an `Event` and sets `pending:
//! true`; maild writes its title, times, location and notes to Google
//! ([`gcal::event_body`]) and the document becomes Google's copy. An Event
//! without an `eventId` is made at Google; one marked `deleted` is deleted
//! there and then here. A time of a repeating event is changed or deleted on
//! its own (Google's "this event"). The user's change wins over one made at
//! Google meanwhile, and an event deleted at Google meanwhile is made again.
//! A change Google refuses (a calendar the account may only read) gets
//! `syncError` and stops being pending; with no network it waits. A sync
//! leaves pending events alone.
//!
//! **Answering an invitation** (Mail's Accept, Maybe and Decline): an app sets
//! `reply` (`accepted`, `tentative` or `declined`) and `pending` on the
//! invitation's `Event`, and `replySeries` to answer for every time of a
//! repeating one. maild sends only that answer, as the account's attendee
//! ([`gcal::response_body`]), and Google emails the organizer. Nothing else
//! of the event is written: an attendee may not change it. The answer then
//! shows in the document's `attendees`; a sync brings the rest.
//!
//! Google hides an invitation from a sender the account doesn't know until it's
//! answered, so a sync brings no `Event` for it. To answer one, an app makes an
//! `Event` in calendar [`PRIMARY`] with the invite's `uid`, no `eventId`, and
//! `reply`: maild finds the invitation by that UID, answers it, and the document
//! becomes Google's copy.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use protocol::db::{Doc, Query};
use serde_json::{Map, Value, json};

use crate::docs::{Docs, replacing};
use crate::gcal::{self, Calendars, EventsQuery};
use crate::gmail;
use crate::sync::{Error, Result, note, now_ms, settle_synced};

/// The documents' types.
pub const CALENDAR: &str = "Calendar";
pub const EVENT: &str = "Event";
/// The `calendar` of an Event an app makes only to answer an invitation: maild
/// puts it in the account's own calendar.
pub const PRIMARY: &str = "primary";
/// How far back and ahead events are kept, in days.
pub const PAST_DAYS: i64 = 30;
pub const AHEAD_DAYS: i64 = 90;
const DAY_MS: i64 = 86_400_000;

/// A Calendar's fields that aren't Google's: apps' and maild's bookkeeping. A
/// sync from Google leaves them alone.
const CALENDAR_OURS: &[&str] = &["hidden", "syncToken", "window", "synced", "error"];
/// An Event's fields only apps set.
const EVENT_OURS: &[&str] = &["pending", "deleted", "syncError", "reply", "replySeries"];
/// The answers an app may give an invitation (Google's `responseStatus`).
const REPLIES: &[&str] = &["accepted", "tentative", "declined"];

pub struct Calendar<D> {
    docs: D,
    google: Arc<dyn Calendars>,
    clock: Box<dyn Fn() -> i64>,
}

fn text<'a>(d: &'a Doc, key: &str) -> Option<&'a str> {
    d.data.get(key).and_then(Value::as_str)
}

fn object(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

/// What to tell the user about a calendar error.
fn plain(e: &Error) -> String {
    let said = e.to_string();
    if said.contains("insufficient authentication scopes") || said.contains("Insufficient Permission") {
        "maild may not read calendars yet: sign in again (osctl mail login) and allow calendars".into()
    } else if said.contains("Calendar API has not been used") || said.contains("SERVICE_DISABLED") {
        "the Google Calendar API is off for this Google Cloud project: enable it, then sync again".into()
    } else {
        // It's Google Calendar (or maild) that refused, not Gmail.
        said.strip_prefix("Gmail refused: ").map(str::to_owned).unwrap_or(said)
    }
}

/// Whether `e` means Google can't be reached now, so the rest should wait.
fn unreachable(e: &Error) -> bool {
    matches!(e, Error::Gmail(gmail::Error::Unreachable(_)))
}

impl<D: Docs> Calendar<D> {
    pub fn new(docs: D, google: Arc<dyn Calendars>) -> Calendar<D> {
        Calendar { docs, google, clock: Box::new(now_ms) }
    }

    pub fn with_clock(mut self, clock: impl Fn() -> i64 + 'static) -> Calendar<D> {
        self.clock = Box::new(clock);
        self
    }

    async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Calendars) -> gmail::Result<T> + Send + 'static,
    ) -> Result<T> {
        let g = self.google.clone();
        tokio::task::spawn_blocking(move || f(&*g))
            .await
            .map_err(|e| Error::Gmail(gmail::Error::Unreachable(e.to_string())))?
            .map_err(Error::Gmail)
    }

    /// Every document of `doc_type` matching `filter`, by page.
    async fn all(&self, doc_type: &str, filter: Value) -> Result<Vec<Doc>> {
        let mut out = Vec::new();
        loop {
            let q = Query {
                filter: object(filter.clone()),
                limit: Some(1000),
                offset: Some(out.len() as u32),
                ..Query::all(doc_type)
            };
            let page = self.docs.query(q).await?;
            let done = page.len() < 1000;
            out.extend(page);
            if done {
                return Ok(out);
            }
        }
    }

    /// The window events are kept in now: from midnight UTC [`PAST_DAYS`] ago
    /// to the end of the day [`AHEAD_DAYS`] ahead.
    fn window(&self) -> (i64, i64) {
        let today = gcal::day_start((self.clock)());
        (today - PAST_DAYS * DAY_MS, today + (AHEAD_DAYS + 1) * DAY_MS)
    }

    /// Bring the documents up to date with Google; how many events there are.
    /// The outcome goes in `MailAccount.calendar`.
    pub async fn sync(&self) -> Result<usize> {
        let result = self.sync_inner().await;
        let fields = match &result {
            Ok(count) => json!({"calendar": {"count": count, "synced": (self.clock)(), "error": null}}),
            Err(e) => json!({"calendar": {"error": plain(e)}}),
        };
        note(&self.docs, fields).await?;
        result
    }

    async fn sync_inner(&self) -> Result<usize> {
        let entries = self.call(|g| g.calendar_list()).await?;
        let mut have: HashMap<String, Doc> = self
            .all(CALENDAR, json!({}))
            .await?
            .into_iter()
            .filter_map(|d| Some((text(&d, "calendarId")?.to_owned(), d)))
            .collect();
        let mut count = 0;
        let mut kept = HashSet::new();
        for entry in entries.iter().filter(|e| gcal::wanted(e)) {
            let Some(data) = gcal::calendar_from(entry) else { continue };
            let id = text_of(&data, "calendarId").to_owned();
            if !kept.insert(id.clone()) {
                continue;
            }
            let doc = self.save_calendar(have.remove(&id), data).await?;
            match self.sync_events(&doc).await {
                Ok(n) => count += n,
                Err(e) if unreachable(&e) => return Err(e),
                // One calendar Google won't give (a shared one gone private)
                // says so, and the rest go on.
                Err(e) => {
                    let patch = json!({"error": plain(&e)});
                    self.docs.update(&doc.id, object(patch)).await?;
                }
            }
        }
        // Calendars no longer in the list, or hidden in Google Calendar, go,
        // with their events.
        for (id, doc) in have {
            for e in self.all(EVENT, json!({"calendar": id})).await? {
                self.docs.delete(&e.id).await?;
            }
            self.docs.delete(&doc.id).await?;
        }
        Ok(count)
    }

    /// Make `doc` (or a new Calendar) hold Google's `data`; the document now.
    async fn save_calendar(&self, doc: Option<Doc>, data: Map<String, Value>) -> Result<Doc> {
        match doc {
            Some(d) => {
                let mut google = d.data.clone();
                google.retain(|k, _| !CALENDAR_OURS.contains(&k.as_str()));
                let patch = replacing(&google, &data);
                if patch.is_empty() { Ok(d) } else { Ok(self.docs.update(&d.id, patch).await?) }
            }
            None => Ok(self.docs.create(CALENDAR, data).await?),
        }
    }

    /// Bring one calendar's events up to date; how many it has.
    async fn sync_events(&self, cal: &Doc) -> Result<usize> {
        let id = text(cal, "calendarId").unwrap_or_default().to_owned();
        let (from, to) = self.window();
        let window = gcal::utc_date(from);
        // A token from a window that started on another day doesn't move it.
        let token = text(cal, "syncToken").filter(|_| text(cal, "window") == Some(window.as_str()));
        let token = match token {
            Some(t) => match self.read(&id, Some(t), from, to).await {
                Err(Error::Gmail(gmail::Error::HistoryExpired)) => self.read(&id, None, from, to).await?,
                other => other?,
            },
            None => self.read(&id, None, from, to).await?,
        };
        let patch = json!({"syncToken": token, "window": window, "synced": (self.clock)(), "error": null});
        let mut now = cal.data.clone();
        now.retain(|k, _| ["syncToken", "window", "synced", "error"].contains(&k.as_str()));
        let mut patch = object(patch);
        settle_synced(&now, &mut patch);
        let patch = replacing(&now, &patch);
        if !patch.is_empty() {
            self.docs.update(&cal.id, patch).await?;
        }
        Ok(self.all(EVENT, json!({"calendar": id})).await?.len())
    }

    /// Read every page of calendar `id`'s events (since `sync`, or all in
    /// `from..to`) into the documents; the next sync token.
    async fn read(&self, id: &str, sync: Option<&str>, from: i64, to: i64) -> Result<String> {
        let mut docs: HashMap<String, Doc> = self
            .all(EVENT, json!({"calendar": id}))
            .await?
            .into_iter()
            .filter_map(|d| Some((text(&d, "eventId")?.to_owned(), d)))
            .collect();
        let mut seen = HashSet::new();
        let mut page: Option<String> = None;
        let token = loop {
            let q = EventsQuery { page: page.clone(), sync: sync.map(str::to_owned), from, to };
            let cal = id.to_owned();
            let got = self.call(move |g| g.events(&cal, &q)).await?;
            for event in &got.events {
                let Some(eid) = gcal::id_of(event) else { continue };
                let data = (!gcal::is_cancelled(event)).then(|| gcal::event_from(event, id)).flatten();
                // Kept only in the window: an incremental page tells of changes
                // anywhere.
                let inside = |d: &Map<String, Value>| {
                    let ms = |k: &str| d.get(k).and_then(Value::as_i64).unwrap_or(0);
                    ms("endMs") > from && ms("startMs") < to
                };
                match data.filter(inside) {
                    Some(data) => {
                        seen.insert(eid.to_owned());
                        self.save_event(docs.get(eid), data).await?;
                    }
                    None => {
                        if let Some(d) = docs.remove(eid).filter(|d| !is_true(d, "pending")) {
                            self.docs.delete(&d.id).await?;
                        }
                    }
                }
            }
            match got.next_page {
                Some(next) => page = Some(next),
                None => break got.sync_token.unwrap_or_default(),
            }
        };
        // Read in full, an event not seen is gone from the window (but not one
        // an app is still changing).
        if sync.is_none() {
            for (eid, d) in &docs {
                if !seen.contains(eid) && !is_true(d, "pending") {
                    self.docs.delete(&d.id).await?;
                }
            }
        }
        Ok(token)
    }

    /// Write what apps changed to Google. Unreachable Google stops it (the rest
    /// waits); a refusal is noted on that event and the rest go on.
    pub async fn push(&self) -> Result<()> {
        let q = Query { filter: object(json!({"pending": true})), limit: Some(500), ..Query::all(EVENT) };
        for d in self.docs.query(q).await? {
            match self.push_one(&d).await {
                Ok(()) => {}
                Err(e) if unreachable(&e) => return Err(e),
                Err(e) => {
                    let patch = json!({"pending": null, "syncError": plain(&e)});
                    self.docs.update(&d.id, object(patch)).await?;
                }
            }
        }
        Ok(())
    }

    async fn push_one(&self, d: &Doc) -> Result<()> {
        let cal = text(d, "calendar").unwrap_or_default().to_owned();
        let eid = text(d, "eventId").filter(|e| !e.is_empty()).map(str::to_owned);
        if is_true(d, "deleted") {
            if let Some(eid) = eid {
                let c = cal.clone();
                match self.call(move |g| g.delete_event(&c, &eid)).await {
                    Ok(()) | Err(Error::Gmail(gmail::Error::NotFound)) => {}
                    Err(e) => return Err(e),
                }
            }
            return self.docs.delete(&d.id).await.map_err(Error::Docs);
        }
        if let Some(reply) = text(d, "reply") {
            return self.reply(d, &cal, eid, reply).await;
        }
        let body = |patch| gcal::event_body(&d.data, patch).map_err(Error::Docs);
        let saved = match eid {
            None => {
                let (c, b) = (cal.clone(), body(false)?);
                self.call(move |g| g.insert_event(&c, &b)).await?
            }
            Some(eid) => {
                let (c, b) = (cal.clone(), body(true)?);
                match self.call(move |g| g.patch_event(&c, &eid, &b)).await {
                    // Deleted at Google meanwhile: the user's edit makes it again.
                    Err(Error::Gmail(gmail::Error::NotFound)) => {
                        let (c, b) = (cal.clone(), body(false)?);
                        self.call(move |g| g.insert_event(&c, &b)).await?
                    }
                    other => other?,
                }
            }
        };
        let data = gcal::event_from(&saved, &cal)
            .ok_or_else(|| Error::Gmail(gmail::Error::Rejected("Google's answer had no event".into())))?;
        // The document becomes Google's copy; `pending` and any old error go.
        let patch = replacing(&d.data, &data);
        if !patch.is_empty() {
            self.docs.update(&d.id, patch).await?;
        }
        Ok(())
    }

    /// Answer the invitation `d` is a time of, as the account's attendee.
    async fn reply(&self, d: &Doc, cal: &str, eid: Option<String>, reply: &str) -> Result<()> {
        if !REPLIES.contains(&reply) {
            return Err(Error::Gmail(gmail::Error::Rejected(format!(
                "{reply:?} isn't an answer to an invitation"
            ))));
        }
        let Some(eid) = eid else { return self.reply_by_uid(d, reply).await };
        // The repeating event, to answer for every time of it.
        let target = match text(d, "recurringEventId").filter(|r| !r.is_empty()) {
            Some(series) if is_true(d, "replySeries") => series.to_owned(),
            _ => eid,
        };
        let attendees: Vec<Value> =
            d.data.get("attendees").and_then(Value::as_array).cloned().unwrap_or_default();
        let me = attendees.iter().find(|a| a.get("self").and_then(Value::as_bool) == Some(true));
        let email = match me.and_then(|a| a.get("email")).and_then(Value::as_str) {
            Some(e) => e.to_owned(),
            None => self.own_address().await?.ok_or_else(|| {
                Error::Gmail(gmail::Error::Rejected("maild doesn't know the account's address yet".into()))
            })?,
        };
        let (c, e, r) = (cal.to_owned(), email.clone(), reply.to_owned());
        self.call(move |g| g.respond(&c, &target, &e, &r)).await?;
        // The answer shows at once; a sync brings Google's copy.
        let mut found = false;
        let mut list: Vec<Value> = attendees
            .into_iter()
            .map(|mut a| {
                if a.get("email").and_then(Value::as_str) == Some(email.as_str()) {
                    a["response"] = reply.into();
                    found = true;
                }
                a
            })
            .collect();
        if !found {
            list.push(json!({"email": email, "self": true, "response": reply}));
        }
        let patch = json!({"pending": null, "reply": null, "replySeries": null, "syncError": null, "attendees": list});
        self.docs.update(&d.id, object(patch)).await?;
        Ok(())
    }

    /// Answer the invitation `d` was made for, which no sync brought: found at
    /// Google by its UID.
    async fn reply_by_uid(&self, d: &Doc, reply: &str) -> Result<()> {
        let refuse = |why: &str| Err(Error::Gmail(gmail::Error::Rejected(why.into())));
        let Some(uid) = text(d, "uid").filter(|u| !u.is_empty()) else {
            return refuse("it isn't at Google yet, so it has no invitation");
        };
        let primary = self.all(CALENDAR, json!({"primary": true})).await?;
        let Some(cal) = primary.first().and_then(|c| text(c, "calendarId")).map(str::to_owned) else {
            return refuse("your calendar hasn't synced yet");
        };
        let (c, u) = (cal.clone(), uid.to_owned());
        let mut found = self.call(move |g| g.events_by_uid(&c, &u)).await?;
        found.retain(|e| !gcal::is_cancelled(e));
        // Every time of a repeating one, or the time `d` is, or the only one.
        let repeats = |e: &Value| e.get("recurrence").is_some();
        let start = d.data.get("startMs").and_then(Value::as_i64);
        let at_start = |e: &Value| {
            !repeats(e) && gcal::event_from(e, &cal).and_then(|m| m.get("startMs")?.as_i64()) == start
        };
        let event = if is_true(d, "replySeries") {
            found.iter().find(|e| repeats(e))
        } else {
            found.iter().find(|e| at_start(e))
        };
        let Some(event) = event.or(found.first()) else {
            return refuse("Google Calendar doesn't have this invitation");
        };
        let id = gcal::id_of(event).unwrap_or_default().to_owned();
        let me = event
            .get("attendees")
            .and_then(Value::as_array)
            .and_then(|l| l.iter().find(|a| a.get("self").and_then(Value::as_bool) == Some(true)))
            .and_then(|a| a.get("email")?.as_str())
            .map(str::to_owned);
        let email = match me {
            Some(e) => e,
            None => match self.own_address().await? {
                Some(e) => e,
                None => return refuse("maild doesn't know the account's address yet"),
            },
        };
        let (c, r) = (cal.clone(), reply.to_owned());
        let answered = self.call(move |g| g.respond(&c, &id, &email, &r)).await?;
        if repeats(event) {
            // Its times are Events of their own: a sync brings them.
            self.docs.delete(&d.id).await?;
            return self.sync().await.map(|_| ());
        }
        let Some(data) = gcal::event_from(&answered, &cal) else {
            return Ok(self.docs.delete(&d.id).await?);
        };
        // Synced meanwhile (or before maild kept UIDs): that one is it.
        let same = json!({"calendar": cal, "eventId": data.get("eventId")});
        if let Some(have) = self.all(EVENT, same).await?.first() {
            self.save_event(Some(have), data).await?;
            return Ok(self.docs.delete(&d.id).await?);
        }
        let patch = replacing(&d.data, &data);
        self.docs.update(&d.id, patch).await?;
        Ok(())
    }

    /// The account's address, from its `MailAccount`.
    async fn own_address(&self) -> Result<Option<String>> {
        let q = Query { limit: Some(1), ..Query::all(crate::sync::ACCOUNT) };
        let docs = self.docs.query(q).await?;
        Ok(docs.first().and_then(|d| text(d, "address")).map(str::to_owned))
    }

    /// Make `doc` (or a new Event) hold Google's `data`, unless an app is changing it.
    async fn save_event(&self, doc: Option<&Doc>, data: Map<String, Value>) -> Result<()> {
        match doc {
            Some(d) if is_true(d, "pending") => Ok(()),
            Some(d) => {
                let mut old = d.data.clone();
                old.retain(|k, _| !EVENT_OURS.contains(&k.as_str()));
                let patch = replacing(&old, &data);
                if !patch.is_empty() {
                    self.docs.update(&d.id, patch).await?;
                }
                Ok(())
            }
            None => self.docs.create(EVENT, data).await.map(|_| ()).map_err(Error::Docs),
        }
    }
}

fn is_true(d: &Doc, key: &str) -> bool {
    d.data.get(key).and_then(Value::as_bool) == Some(true)
}

fn text_of<'a>(m: &'a Map<String, Value>, key: &str) -> &'a str {
    m.get(key).and_then(Value::as_str).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::StoreDocs;
    use crate::fake::Fake;
    use crate::gcal::{SampleWhen, sample_event};

    /// Noon UTC on 2026-12-11.
    const NOW: i64 = 1_796_990_400_000;
    const HOUR: i64 = 3_600_000;

    fn calendar(fake: &Arc<Fake>, now: &Arc<std::sync::atomic::AtomicI64>) -> Calendar<StoreDocs> {
        let now = now.clone();
        Calendar::new(StoreDocs::new(), fake.clone())
            .with_clock(move || now.load(std::sync::atomic::Ordering::Relaxed))
    }

    fn clock() -> Arc<std::sync::atomic::AtomicI64> {
        Arc::new(std::sync::atomic::AtomicI64::new(NOW))
    }

    async fn with_account(c: &Calendar<StoreDocs>) {
        c.docs.create(crate::sync::ACCOUNT, object(json!({"address": "you@example.com"}))).await.unwrap();
    }

    async fn account(c: &Calendar<StoreDocs>) -> Value {
        let q = Query { limit: Some(1), ..Query::all(crate::sync::ACCOUNT) };
        Value::Object(c.docs.query(q).await.unwrap().remove(0).data)
    }

    async fn titles(c: &Calendar<StoreDocs>) -> Vec<String> {
        let mut t: Vec<String> = c
            .all(EVENT, json!({}))
            .await
            .unwrap()
            .iter()
            .map(|d| text(d, "title").unwrap_or("").to_owned())
            .collect();
        t.sort();
        t
    }

    fn at(fake: &Fake, cal: &str, id: &str, title: &str, start_ms: i64) {
        fake.put_event(cal, sample_event(id, title, SampleWhen::At { start_ms, minutes: 60 }));
    }

    /// A sync that finds nothing new writes nothing: the `synced` times moved
    /// every minute, seven documents' worth of history and live queries (#1624).
    #[tokio::test]
    async fn a_sync_with_nothing_new_writes_nothing() {
        use std::sync::atomic::Ordering::Relaxed;
        let fake = Arc::new(Fake::sample());
        at(&fake, "you@example.com", "a", "Standup", NOW + HOUR);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;
        c.sync().await.unwrap();
        let synced = |a: &Value| a["calendar"]["synced"].as_i64();
        let cals = || async {
            let mut all = c.all(CALENDAR, json!({})).await.unwrap();
            all.sort_by(|a, b| a.id.cmp(&b.id));
            all.iter().map(|d| d.data["synced"].as_i64()).collect::<Vec<_>>()
        };
        let first = cals().await;
        assert!(first.iter().all(|s| *s == Some(NOW)));

        // A minute later, nothing new at Google: every time stays.
        now.store(NOW + 60_000, Relaxed);
        c.sync().await.unwrap();
        assert_eq!(synced(&account(&c).await), Some(NOW));
        assert_eq!(cals().await, first);

        // Something new is written with its time.
        at(&fake, "you@example.com", "b", "Lunch", NOW + 2 * HOUR);
        now.store(NOW + 120_000, Relaxed);
        c.sync().await.unwrap();
        assert_eq!(synced(&account(&c).await), Some(NOW + 120_000), "the count changed");
        assert!(cals().await.contains(&Some(NOW + 120_000)), "that calendar's token moved");

        // And with nothing new the time still moves, every quarter of an hour.
        let later = NOW + 120_000 + crate::sync::SYNCED_EVERY_MS;
        now.store(later, Relaxed);
        c.sync().await.unwrap();
        assert_eq!(synced(&account(&c).await), Some(later));
        assert!(cals().await.iter().all(|s| *s == Some(later)));
    }

    #[tokio::test]
    async fn calendars_and_their_events_arrive_then_only_changes() {
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.add_calendar(json!({"id": "you@example.com", "summary": "you@example.com", "primary": true, "backgroundColor": "#9fe1e7"}));
        fake.add_calendar(
            json!({"id": "fam@group.calendar.google.com", "summary": "Family", "selected": true}),
        );
        fake.add_calendar(json!({"id": "holidays", "summary": "Holidays"}));
        fake.set_events_page(2);
        at(&fake, "you@example.com", "a", "Standup", NOW + HOUR);
        at(&fake, "you@example.com", "b", "Review", NOW + 26 * HOUR);
        at(&fake, "you@example.com", "c", "Long ago", NOW - 60 * 24 * HOUR);
        at(&fake, "fam@group.calendar.google.com", "d", "Dinner", NOW + 30 * HOUR);
        at(&fake, "holidays", "e", "A holiday", NOW + 30 * HOUR);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;

        assert_eq!(c.sync().await.unwrap(), 3);
        assert_eq!(titles(&c).await, ["Dinner", "Review", "Standup"], "in the window, shown calendars");
        let cals = c.all(CALENDAR, json!({})).await.unwrap();
        assert_eq!(cals.len(), 2);
        let primary = cals.iter().find(|d| d.data.get("primary") == Some(&json!(true))).unwrap();
        assert_eq!(primary.data["color"], "#9fe1e7");
        assert_eq!(primary.data["window"], "2026-11-11");
        let token = primary.data["syncToken"].as_str().unwrap().to_owned();
        let a = account(&c).await;
        assert_eq!((a["calendar"]["count"].as_i64(), a["calendar"]["synced"].as_i64()), (Some(3), Some(NOW)));

        // Changed, added and cancelled elsewhere; only those are asked for.
        at(&fake, "you@example.com", "a", "Standup (moved)", NOW + 2 * HOUR);
        at(&fake, "you@example.com", "f", "Lunch", NOW + 3 * HOUR);
        fake.cancel_event("fam@group.calendar.google.com", "d");
        fake.clear_event_queries();
        assert_eq!(c.sync().await.unwrap(), 3);
        assert_eq!(titles(&c).await, ["Lunch", "Review", "Standup (moved)"]);
        assert!(fake.event_queries().iter().all(|q| q.sync.is_some()), "incremental");
        let primary = c.all(CALENDAR, json!({"primary": true})).await.unwrap().remove(0);
        assert_ne!(primary.data["syncToken"].as_str().unwrap(), token);
    }

    #[tokio::test]
    async fn a_new_day_reads_the_window_again_and_old_events_go() {
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.add_calendar(json!({"id": "p", "summary": "Mine", "primary": true}));
        at(&fake, "p", "old", "Nearly a month ago", NOW - 29 * 24 * HOUR - 6 * HOUR);
        at(&fake, "p", "far", "Far ahead", NOW + 91 * 24 * HOUR);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;
        assert_eq!(titles(&c).await.len(), 0);
        c.sync().await.unwrap();
        assert_eq!(titles(&c).await, ["Nearly a month ago"]);

        // Two days on, the old one has left the window and the far one come in.
        now.store(NOW + 2 * 24 * HOUR, std::sync::atomic::Ordering::Relaxed);
        fake.clear_event_queries();
        c.sync().await.unwrap();
        assert_eq!(titles(&c).await, ["Far ahead"]);
        assert!(fake.event_queries()[0].sync.is_none(), "read in full");
    }

    #[tokio::test]
    async fn an_expired_token_reads_in_full_and_a_calendar_dropped_takes_its_events() {
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.add_calendar(json!({"id": "p", "summary": "Mine", "primary": true}));
        fake.add_calendar(json!({"id": "w", "summary": "Work", "selected": true}));
        at(&fake, "p", "a", "Mine", NOW + HOUR);
        at(&fake, "w", "b", "Work thing", NOW + HOUR);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;
        c.sync().await.unwrap();
        // An app hides the work calendar here; a sync keeps that.
        let work = c.all(CALENDAR, json!({"calendarId": "w"})).await.unwrap().remove(0);
        c.docs.update(&work.id, object(json!({"hidden": true}))).await.unwrap();
        fake.expire_events_sync();
        fake.cancel_event("p", "a");
        assert_eq!(c.sync().await.unwrap(), 1);
        assert_eq!(titles(&c).await, ["Work thing"]);
        assert_eq!(c.all(CALENDAR, json!({"calendarId": "w"})).await.unwrap()[0].data["hidden"], true);

        fake.remove_calendar("w");
        assert_eq!(c.sync().await.unwrap(), 0);
        assert!(c.all(CALENDAR, json!({"calendarId": "w"})).await.unwrap().is_empty());
        assert!(titles(&c).await.is_empty());
    }

    #[tokio::test]
    async fn a_missing_scope_says_to_sign_in_again_and_offline_changes_nothing() {
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.add_calendar(json!({"id": "p", "summary": "Mine", "primary": true}));
        at(&fake, "p", "a", "Mine", NOW + HOUR);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;
        c.sync().await.unwrap();
        fake.set_failing(Some(gmail::Error::Unreachable("offline".into())));
        assert!(c.sync().await.is_err());
        assert_eq!(titles(&c).await, ["Mine"], "kept");
        fake.set_failing(Some(gmail::Error::Rejected(
            "403: Request had insufficient authentication scopes.".into(),
        )));
        assert!(c.sync().await.is_err());
        assert!(account(&c).await["calendar"]["error"].as_str().unwrap().contains("sign in again"));
    }
    async fn named(c: &Calendar<StoreDocs>, title: &str) -> Doc {
        c.all(EVENT, json!({"title": title})).await.unwrap().remove(0)
    }

    async fn edit(c: &Calendar<StoreDocs>, d: &Doc, patch: Value) {
        c.docs.update(&d.id, object(patch)).await.unwrap();
    }

    #[tokio::test]
    async fn app_changes_go_to_google_made_changed_and_deleted() {
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.add_calendar(json!({"id": "p", "summary": "Mine", "primary": true}));
        at(&fake, "p", "a", "Standup", NOW + HOUR);
        at(&fake, "p", "b", "Review", NOW + 2 * HOUR);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;
        c.sync().await.unwrap();

        // Changed: a new title and place, moved to an all-day event.
        let standup = named(&c, "Standup").await;
        edit(
            &c,
            &standup,
            json!({"title": "Standup (long)", "location": "Room 4", "allDay": true,
            "start": "2026-12-12", "end": "2026-12-13", "startMs": 0, "endMs": 0, "pending": true}),
        )
        .await;
        // Made, with no eventId.
        let new = json!({"calendar": "p", "title": "Lunch", "start": "2026-12-11T13:00:00+00:00",
            "end": "2026-12-11T14:00:00+00:00", "startMs": NOW + HOUR, "endMs": NOW + 2 * HOUR,
            "timeZone": "Europe/Lisbon", "notes": "Bring the map", "pending": true});
        c.docs.create(EVENT, object(new)).await.unwrap();
        // Deleted.
        let review = named(&c, "Review").await;
        edit(&c, &review, json!({"deleted": true, "pending": true})).await;

        c.push().await.unwrap();
        let g = fake.event("p", "a").unwrap();
        assert_eq!(g["summary"], "Standup (long)");
        assert_eq!(g["location"], "Room 4");
        assert_eq!(g["start"], json!({"date": "2026-12-12"}), "no dateTime left");
        let now_doc = named(&c, "Standup (long)").await;
        assert!(now_doc.data.get("pending").is_none());
        assert_eq!(now_doc.data["startMs"], gcal::date_ms("2026-12-12").unwrap(), "Google's copy");
        let lunch = named(&c, "Lunch").await;
        let id = text(&lunch, "eventId").unwrap().to_owned();
        assert_eq!(fake.event("p", &id).unwrap()["description"], "Bring the map");
        assert_eq!(lunch.data["timeZone"], "Europe/Lisbon");
        assert!(fake.event("p", "b").is_none(), "cancelled at Google");
        assert_eq!(titles(&c).await, ["Lunch", "Standup (long)"]);

        // The next sync changes nothing, and the new one stays one document.
        c.sync().await.unwrap();
        assert_eq!(titles(&c).await, ["Lunch", "Standup (long)"]);
    }

    #[tokio::test]
    async fn refusals_are_noted_offline_waits_and_a_sync_leaves_pending_events() {
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.add_calendar(json!({"id": "p", "summary": "Mine", "primary": true}));
        fake.add_calendar(
            json!({"id": "h", "summary": "Holidays", "selected": true, "accessRole": "reader"}),
        );
        at(&fake, "p", "a", "Standup", NOW + HOUR);
        at(&fake, "h", "x", "A holiday", NOW + 3 * HOUR);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;
        c.sync().await.unwrap();

        let standup = named(&c, "Standup").await;
        edit(&c, &standup, json!({"title": "Standup!", "pending": true})).await;
        fake.set_failing(Some(gmail::Error::Unreachable("offline".into())));
        assert!(c.push().await.is_err());
        fake.set_failing(None);
        // A sync meanwhile (Google changed it too) leaves the app's edit alone...
        at(&fake, "p", "a", "Standup at Google", NOW + HOUR);
        c.sync().await.unwrap();
        assert_eq!(named(&c, "Standup!").await.data["pending"], true);
        // ...and the app's edit wins.
        c.push().await.unwrap();
        assert_eq!(fake.event("p", "a").unwrap()["summary"], "Standup!");

        // A read-only calendar refuses; times that can't be read aren't sent.
        let holiday = named(&c, "A holiday").await;
        edit(&c, &holiday, json!({"title": "Mine now", "pending": true})).await;
        let s = named(&c, "Standup!").await;
        edit(&c, &s, json!({"end": "soon", "pending": true})).await;
        c.push().await.unwrap();
        let h = named(&c, "Mine now").await;
        assert!(h.data.get("pending").is_none());
        assert!(text(&h, "syncError").unwrap().contains("writer access"));
        assert!(text(&named(&c, "Standup!").await, "syncError").unwrap().contains("aren't times"));
        assert_eq!(fake.event("h", "x").unwrap()["summary"], "A holiday");

        // Deleted at Google meanwhile: an edit makes it again.
        fake.cancel_event("p", "a");
        let s = named(&c, "Standup!").await;
        edit(&c, &s, json!({"end": text(&s, "start"), "syncError": null, "pending": true})).await;
        c.push().await.unwrap();
        let s = named(&c, "Standup!").await;
        assert_ne!(text(&s, "eventId"), Some("a"));
        assert!(fake.event("p", text(&s, "eventId").unwrap()).is_some());
    }

    #[tokio::test]
    async fn invitations_are_answered_as_the_account_and_only_that_is_sent() {
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.add_calendar(json!({"id": "p", "summary": "Mine", "primary": true}));
        let mut invite =
            sample_event("i", "Design review", SampleWhen::At { start_ms: NOW + HOUR, minutes: 60 });
        invite["iCalUID"] = "abc123@google.com".into();
        invite["organizer"] = json!({"email": "ana@example.com"});
        invite["attendees"] = json!([
            {"email": "ana@example.com", "organizer": true, "responseStatus": "accepted"},
            {"email": "you@example.com", "self": true, "responseStatus": "needsAction"},
        ]);
        fake.put_event("p", invite);
        let mut weekly =
            sample_event("w_1", "Weekly", SampleWhen::At { start_ms: NOW + 2 * HOUR, minutes: 30 });
        weekly["recurringEventId"] = "w".into();
        fake.put_event("p", weekly);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;
        c.sync().await.unwrap();
        let review = named(&c, "Design review").await;
        assert_eq!(review.data["uid"], "abc123@google.com", "the invite's UID, to find it by");

        edit(&c, &review, json!({"reply": "accepted", "pending": true})).await;
        // A series answered for every time; it has no self attendee, so the
        // account's address answers.
        let w = named(&c, "Weekly").await;
        edit(&c, &w, json!({"reply": "tentative", "replySeries": true, "pending": true})).await;
        c.push().await.unwrap();
        let mut answered = fake.responses();
        answered.sort();
        assert_eq!(
            answered,
            [
                ["p", "i", "you@example.com", "accepted"].map(String::from),
                ["p", "w", "you@example.com", "tentative"].map(String::from),
            ]
        );
        assert_eq!(fake.event("p", "i").unwrap()["summary"], "Design review", "nothing else sent");
        let review = named(&c, "Design review").await;
        for gone in ["pending", "reply", "replySeries"] {
            assert!(review.data.get(gone).is_none(), "{gone}");
        }
        let mine =
            review.data["attendees"].as_array().unwrap().iter().find(|a| a["self"] == true).unwrap().clone();
        assert_eq!(mine["response"], "accepted", "shown at once");

        // Not an answer: the schema refuses it.
        assert!(c.docs.update(&review.id, object(json!({"reply": "sure", "pending": true}))).await.is_err());
    }

    #[tokio::test]
    async fn an_invitation_google_hides_is_answered_by_its_uid() {
        let fake = Arc::new(Fake::new("you@example.com"));
        fake.add_calendar(json!({"id": "p", "summary": "Mine", "primary": true}));
        let mut hidden =
            sample_event("s", "From a stranger", SampleWhen::At { start_ms: NOW + HOUR, minutes: 60 });
        hidden["iCalUID"] = "s@google.com".into();
        hidden["attendees"] =
            json!([{"email": "alias@example.com", "self": true, "responseStatus": "needsAction"}]);
        fake.put_event("p", hidden);
        fake.hide_event("s");
        let mut known = sample_event("k", "Known", SampleWhen::At { start_ms: NOW + HOUR, minutes: 60 });
        known["iCalUID"] = "k@google.com".into();
        fake.put_event("p", known);
        let now = clock();
        let c = calendar(&fake, &now);
        with_account(&c).await;
        assert_eq!(c.sync().await.unwrap(), 1, "the hidden one doesn't sync");

        let ask = async |uid: &str| {
            let doc = json!({"calendar": PRIMARY, "uid": uid, "title": "T", "start": "2026-01-01T00:00:00Z",
                "end": "2026-01-01T01:00:00Z", "startMs": NOW + HOUR, "endMs": NOW + 2 * HOUR,
                "reply": "accepted", "pending": true});
            c.docs.create(EVENT, object(doc)).await.unwrap()
        };
        let mine = ask("s@google.com").await;
        ask("k@google.com").await;
        ask("nobody@google.com").await;
        c.push().await.unwrap();
        let answered = fake.responses();
        assert_eq!(answered.len(), 2, "{answered:?}");
        assert!(answered.contains(&["p", "s", "alias@example.com", "accepted"].map(String::from)));

        // The document made to answer is Google's copy now, and stays the only one.
        c.sync().await.unwrap();
        let s = named(&c, "From a stranger").await;
        assert_eq!(
            (s.id.as_str(), text(&s, "calendar"), text(&s, "eventId")),
            (mine.id.as_str(), Some("p"), Some("s"))
        );
        assert!(s.data.get("pending").is_none() && s.data.get("reply").is_none());
        assert_eq!(s.data["attendees"][0]["response"], "accepted");
        assert_eq!(c.all(EVENT, json!({"uid": "s@google.com"})).await.unwrap().len(), 1);
        // One synced already keeps its own document.
        assert_eq!(c.all(EVENT, json!({"uid": "k@google.com"})).await.unwrap().len(), 1);
        // One Google doesn't have says so.
        let lost = c.all(EVENT, json!({"uid": "nobody@google.com"})).await.unwrap().remove(0);
        assert_eq!(text(&lost, "syncError"), Some("Google Calendar doesn't have this invitation"));
        assert!(lost.data.get("pending").is_none());
    }

    #[test]
    fn response_bodies_name_only_the_attendee() {
        assert_eq!(
            gcal::response_body("you@example.com", "declined"),
            json!({"attendeesOmitted": true, "attendees": [{"email": "you@example.com", "responseStatus": "declined"}]})
        );
    }

    #[test]
    fn event_bodies_patch_clears_what_was_left_out() {
        let d = object(json!({"title": "T", "start": "2026-12-11T09:00:00-08:00",
            "end": "2026-12-11T10:00:00-08:00", "timeZone": "America/Los_Angeles"}));
        let b = gcal::event_body(&d, false).unwrap();
        assert_eq!(
            b["start"],
            json!({"dateTime": "2026-12-11T09:00:00-08:00", "timeZone": "America/Los_Angeles"})
        );
        assert!(b.get("location").is_none());
        let p = gcal::event_body(&d, true).unwrap();
        assert_eq!(p["start"]["date"], Value::Null);
        assert_eq!(p["location"], "");
        let backwards = object(json!({"allDay": true, "start": "2026-12-11", "end": "2026-12-11"}));
        assert_eq!(gcal::event_body(&backwards, false).unwrap_err(), "it ends before it starts");
    }
}
