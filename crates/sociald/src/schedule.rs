//! Posts that wait for their time.
//!
//! Each is kept in secretsd, under sociald's own name, as what the app asked to
//! post: a document an app can change is where the user sees it and where the
//! outcome is told, but changing one posts nothing, which takes the grant to
//! use sociald. They're read once secretsd is up, so they outlive a restart.
//!
//! A post that's due goes out if it's less than an hour late
//! ([`SCHEDULED_LATE_MS`]): the device may have been off, or offline. Later
//! than that it isn't sent, and its document says it was missed. While Bluesky
//! can't be reached it's tried again every few minutes.
//!
//! No post goes out twice: its key on Bluesky is chosen, and kept, before it's
//! first sent, and one sent before without hearing back is looked for by that
//! key before anything else is decided.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use bus_client::service::error;
use protocol::BusError;
use protocol::social::{MAX_SCHEDULED, PostParams, SCHEDULED_LATE_MS, ScheduleParams, code};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::{NOT_FOUND, Secrets, Sociald, bluesky, no_secrets};

/// The prefix of each scheduled post's secret, before its document's id.
const PREFIX: &str = "scheduled:";

/// The longest sleep while a post waits, so a clock set forward (ntpd at boot,
/// on a Pi with no clock of its own) is noticed.
const TICK_MS: i64 = 15_000;
/// How long until the next try while Bluesky can't be reached: this, doubling
/// each time up to the most.
const AGAIN_MS: i64 = 30_000;
const AGAIN_MOST_MS: i64 = 5 * 60_000;

/// A post waiting, as kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Waiting {
    at: i64,
    /// Who asked: it's posted as this app would post it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app: Option<String>,
    post: PostParams,
    /// The key it has on Bluesky if it went: kept before it's first sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rkey: Option<String>,
    /// How often it's been tried, and not before when again: not kept.
    #[serde(skip)]
    tries: u32,
    #[serde(skip)]
    not_before: i64,
}

#[derive(Default)]
pub struct Schedule {
    /// By document; `None` until secretsd has been read.
    waiting: RefCell<Option<BTreeMap<String, Waiting>>>,
    /// The document of the post going out now.
    going: RefCell<Option<String>>,
    /// Something was scheduled.
    changed: Notify,
}

/// What became of a post that was due.
enum End {
    /// Done with: what its document is told, if it's still there.
    Told(Value),
    Gone,
    /// To try again, and why.
    Again(String),
}

impl<S: Secrets> Sociald<S> {
    /// Read the posts waiting, if they haven't been.
    async fn load_schedule(&self) -> Result<(), BusError> {
        if self.schedule.waiting.borrow().is_some() {
            return Ok(());
        }
        let mut all = BTreeMap::new();
        for name in self.secrets.list().await.map_err(no_secrets)? {
            let Some(doc) = name.strip_prefix(PREFIX) else { continue };
            let Some(kept) = self.secrets.get(&name).await.map_err(no_secrets)? else { continue };
            match serde_json::from_str::<Waiting>(&kept) {
                Ok(w) => drop(all.insert(doc.to_string(), w)),
                Err(e) => log::warn!("sociald: a scheduled post is kept oddly: {e}"),
            }
        }
        // Another request may have read them meanwhile, and changed them since.
        self.schedule.waiting.borrow_mut().get_or_insert(all);
        Ok(())
    }

    async fn keep_waiting(&self, doc: &str, w: &Waiting) -> Result<(), BusError> {
        let value = serde_json::to_string(w).expect("a post is JSON");
        self.secrets.put(&format!("{PREFIX}{doc}"), &value).await.map_err(no_secrets)
    }

    fn not_while_going(&self, doc: &str) -> Result<(), BusError> {
        match self.schedule.going.borrow().as_deref() == Some(doc) {
            true => Err(error(code::REFUSED, "It’s being posted now.")),
            false => Ok(()),
        }
    }

    pub async fn schedule(&self, p: ScheduleParams, app: Option<&str>) -> Result<(), BusError> {
        // What can be told now is told now, rather than when it's due.
        self.check_text(&p.post)?;
        self.session(&p.post.account).await?;
        crate::pictures::read(&self.db, p.post.images.clone(), app).await?;
        let none = || error(NOT_FOUND, "no such document to schedule a post for");
        if p.doc.is_empty() || p.doc.len() > 128 {
            return Err(none());
        }
        let doc = self.db.doc(&p.doc, app).await?.ok_or_else(none)?;
        if doc.get("url").is_some_and(Value::is_string) {
            return Err(error(code::REFUSED, "It’s posted already."));
        }
        self.load_schedule().await?;
        self.not_while_going(&p.doc)?;
        // Taken out while it changes, so the old one can't go out meanwhile.
        let before = {
            let mut waiting = self.schedule.waiting.borrow_mut();
            let waiting = waiting.as_mut().expect("read above");
            if waiting.len() >= MAX_SCHEDULED && !waiting.contains_key(&p.doc) {
                let most = format!("at most {MAX_SCHEDULED} posts can wait for their time");
                return Err(error(code::TOO_MANY, most));
            }
            if waiting.get(&p.doc).is_some_and(|w| w.app.as_deref() != app) {
                return Err(none());
            }
            waiting.remove(&p.doc)
        };
        // One that may have gone already keeps its key, to be looked for.
        let rkey = before.as_ref().and_then(|w| w.rkey.clone());
        let w =
            Waiting { at: p.at, app: app.map(str::to_string), post: p.post, rkey, tries: 0, not_before: 0 };
        let told = json!({"scheduled": p.at, "date": p.at, "missed": null, "error": null, "sending": null});
        let done = match self.keep_waiting(&p.doc, &w).await {
            Ok(()) => self.db.patch(&p.doc, told, app).await,
            Err(e) => Err(e),
        };
        match (&done, before) {
            (Ok(()), _) => self.put_back(p.doc, w),
            (Err(_), Some(before)) => {
                let _ = self.keep_waiting(&p.doc, &before).await;
                self.put_back(p.doc, before);
            }
            (Err(_), None) => drop(self.forget(&p.doc).await),
        }
        self.schedule.changed.notify_one();
        done
    }

    fn put_back(&self, doc: String, w: Waiting) {
        self.schedule.waiting.borrow_mut().as_mut().expect("read before").insert(doc, w);
    }

    pub async fn unschedule(&self, doc: &str, app: Option<&str>) -> Result<(), BusError> {
        self.load_schedule().await?;
        self.not_while_going(doc)?;
        let mine = {
            let mut waiting = self.schedule.waiting.borrow_mut();
            let waiting = waiting.as_mut().expect("read above");
            if waiting.get(doc).is_none_or(|w| w.app.as_deref() != app) {
                return Ok(());
            }
            waiting.remove(doc).expect("just seen")
        };
        let gone = self.forget(doc).await;
        if gone.is_err() {
            self.put_back(doc.to_string(), mine);
        }
        gone
    }

    async fn forget(&self, doc: &str) -> Result<(), BusError> {
        if let Some(w) = self.schedule.waiting.borrow_mut().as_mut() {
            w.remove(doc);
        }
        self.secrets.delete(&format!("{PREFIX}{doc}")).await.map_err(no_secrets)
    }

    /// Send the posts due by `now()`, one at a time, for as long as there are
    /// any: how long until the next may be, `None` if none waits.
    pub async fn send_due(&self, now: &dyn Fn() -> i64) -> Result<Option<i64>, BusError> {
        self.load_schedule().await?;
        loop {
            let at = now();
            let next = {
                let waiting = self.schedule.waiting.borrow();
                let waiting = waiting.as_ref().expect("read above");
                let ready = |w: &Waiting| w.at.max(w.not_before);
                let Some((doc, w)) = waiting.iter().min_by_key(|(_, w)| ready(w)) else { return Ok(None) };
                if ready(w) > at {
                    return Ok(Some(ready(w) - at));
                }
                (doc.clone(), w.clone())
            };
            let (doc, w) = next;
            self.schedule.going.replace(Some(doc.clone()));
            let end = self.send_one(&doc, w.clone(), at).await;
            let ended = self.end(&doc, &w, end, now()).await;
            self.schedule.going.replace(None);
            ended?;
        }
    }

    /// Tell `doc` how its post `w` ended and forget it, or set when to try again.
    async fn end(&self, doc: &str, w: &Waiting, end: End, now: i64) -> Result<(), BusError> {
        let why = match end {
            End::Gone => return self.forget(doc).await,
            End::Told(patch) => match self.db.patch(doc, patch, w.app.as_deref()).await {
                Ok(()) => return self.forget(doc).await,
                Err(e) if e.code == NOT_FOUND => return self.forget(doc).await,
                // Kept: the next try finds it on Bluesky, and tells again.
                Err(e) => format!("couldn't say how it went: {}", e.message),
            },
            End::Again(why) => why,
        };
        log::info!("sociald: a scheduled post will be tried again: {why}");
        if let Some(w) = self.schedule.waiting.borrow_mut().as_mut().and_then(|w| w.get_mut(doc)) {
            w.not_before = now + (AGAIN_MS << w.tries.min(8)).min(AGAIN_MOST_MS);
            w.tries += 1;
        }
        Ok(())
    }

    async fn send_one(&self, doc: &str, mut w: Waiting, now: i64) -> End {
        let app = w.app.clone();
        match self.db.doc(doc, app.as_deref()).await {
            Ok(Some(_)) => {}
            Ok(None) => return End::Gone,
            // The app was removed, or its grant to the document was.
            Err(e) if e.code == protocol::bus::code::PERMISSION_DENIED => return End::Gone,
            Err(e) => return End::Again(e.message),
        }
        if let Some(rkey) = w.rkey.clone() {
            // Sent before, and perhaps it arrived.
            match self.as_account(&w.post.account, move |http, s| bluesky::posted(http, s, &rkey)).await {
                Ok((Some(uri), s)) => return went(&uri, &s.handle, now),
                Ok((None, _)) => {}
                Err(e) => return failed(e),
            }
        }
        if now - w.at > SCHEDULED_LATE_MS {
            return End::Told(json!({"scheduled": null, "missed": w.at}));
        }
        let rkey = match &w.rkey {
            Some(k) => k.clone(),
            None => {
                let k = bluesky::new_rkey(now.max(0) as u64 * 1000, std::process::id() as u16);
                w.rkey = Some(k.clone());
                if let Err(e) = self.keep_waiting(doc, &w).await {
                    return End::Again(e.message);
                }
                if let Some(kept) = self.schedule.waiting.borrow_mut().as_mut().and_then(|m| m.get_mut(doc)) {
                    kept.rkey = w.rkey.clone();
                }
                k
            }
        };
        match self.send(w.post, app.as_deref(), Some(rkey)).await {
            Ok((uri, s)) => went(&uri, &s.handle, now),
            Err(e) => failed(e),
        }
    }

    /// Send posts as they come due, until the bus goes.
    pub async fn keep_schedule(&self, now: &dyn Fn() -> i64) {
        loop {
            let next = match self.send_due(now).await {
                Ok(next) => next,
                Err(e) => {
                    log::info!("sociald: can't look at the scheduled posts now: {}", e.message);
                    Some(TICK_MS)
                }
            };
            let changed = self.schedule.changed.notified();
            match next {
                None => changed.await,
                Some(ms) => {
                    let sleep = Duration::from_millis(ms.clamp(50, TICK_MS) as u64);
                    let _ = tokio::time::timeout(sleep, changed).await;
                }
            }
        }
    }
}

fn went(uri: &str, handle: &str, now: i64) -> End {
    log::info!("sociald: a scheduled post went out");
    End::Told(json!({"scheduled": null, "url": bluesky::post_url(handle, uri), "date": now}))
}

/// A post that couldn't be sent: for good, or for now.
fn failed(e: BusError) -> End {
    match e.code == code::UNAVAILABLE || e.code == protocol::bus::code::SERVICE_GONE {
        true => End::Again(e.message),
        false => End::Told(json!({"scheduled": null, "error": e.message})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluesky::tests::{Pretend, json_of, session_json};
    use crate::db::{Db, Memory};
    use crate::{MemorySecrets, fake};
    use std::cell::Cell;
    use std::sync::Arc;

    const ALICE: &str = "bluesky:did:plc:alice";
    const NINE: i64 = 1_798_880_400_000;
    const MINUTE: i64 = 60_000;
    const CREATE: &str = "com.atproto.repo.createRecord";
    const GET: &str = "com.atproto.repo.getRecord";

    fn run<T>(f: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    /// sociald with Alice signed in and a document `d` for her post.
    fn with(
        answers: &[(&'static str, u16, Value)],
        kept: MemorySecrets,
    ) -> (Arc<Pretend>, Sociald<MemorySecrets>) {
        let p = Arc::new(Pretend::new(answers));
        let session = crate::bluesky::tests::alice();
        kept.0.borrow_mut().insert(ALICE.into(), serde_json::to_string(&session).unwrap());
        let db = Memory::default();
        db.docs.borrow_mut().insert("d".into(), json!({"text": "Hi", "scheduled": NINE}));
        (p.clone(), Sociald::new(p, Arc::new(fake::Fake::default()), kept, Db::Memory(db)))
    }

    fn doc(s: &Sociald<MemorySecrets>) -> Value {
        let Db::Memory(m) = &s.db else { unreachable!() };
        m.docs.borrow().get("d").cloned().unwrap_or_default()
    }

    async fn plan(s: &Sociald<MemorySecrets>, at: i64) {
        let params = json!({"doc": "d", "at": at, "post": {"account": ALICE, "text": "Hi"}});
        s.handle_for(Some("org.moxon-os.social"), "schedule", params).await.unwrap();
    }

    fn created() -> (&'static str, u16, Value) {
        (CREATE, 200, json!({"uri": "at://did:plc:alice/app.bsky.feed.post/3kq"}))
    }

    #[test]
    fn a_post_goes_out_at_its_time_once() {
        let (p, s) = with(&[created()], MemorySecrets::default());
        run(async {
            plan(&s, NINE).await;
            assert_eq!(s.send_due(&|| NINE - MINUTE).await.unwrap(), Some(MINUTE));
            assert!(p.asked_for(CREATE).is_empty());
            assert_eq!(s.send_due(&|| NINE + 5).await.unwrap(), None);
            let d = doc(&s);
            assert_eq!(d["url"], "https://bsky.app/profile/alice.bsky.social/post/3kq");
            assert_eq!((d.get("scheduled"), &d["date"]), (None, &json!(NINE + 5)));
            s.send_due(&|| NINE + MINUTE).await.unwrap();
            let again = json!({"doc": "d", "at": NINE, "post": {"account": ALICE, "text": "Hi"}});
            assert_eq!(s.handle_for(None, "schedule", again).await.unwrap_err().code, code::REFUSED);
            let sent = p.asked_for(CREATE);
            assert_eq!(sent.len(), 1);
            assert_eq!(json_of(&sent[0])["rkey"].as_str().unwrap().len(), 13);
            assert!(!s.secrets.0.borrow().keys().any(|k| k.starts_with(PREFIX)), "forgotten");
        });
    }

    #[test]
    fn after_a_restart_a_late_post_goes_out_within_the_hour_and_not_after() {
        for (late, goes) in [(50 * MINUTE, true), (70 * MINUTE, false)] {
            let (_, s) = with(&[created()], MemorySecrets::default());
            run(async {
                plan(&s, NINE).await;
                let kept = MemorySecrets(s.secrets.0.clone());
                let (p, s) = with(&[created()], kept);
                s.send_due(&|| NINE + late).await.unwrap();
                assert_eq!(p.asked_for(CREATE).len(), usize::from(goes));
                let d = doc(&s);
                assert_eq!(d.get("url").is_some(), goes);
                assert_eq!(d.get("missed"), (!goes).then_some(&json!(NINE)));
                assert!(d.get("scheduled").is_none());
            });
        }
    }

    #[test]
    fn one_whose_answer_was_lost_is_looked_for_and_not_sent_again() {
        let found = json!({"uri": "at://x", "value": {}});
        let (p, s) = with(&[(CREATE, 502, Value::Null), (GET, 200, found)], MemorySecrets::default());
        run(async {
            plan(&s, NINE).await;
            let clock = Cell::new(NINE);
            assert_eq!(s.send_due(&|| clock.get()).await.unwrap(), Some(AGAIN_MS));
            assert_eq!(doc(&s)["scheduled"], NINE, "still waiting");
            // Even long after: it did go out.
            clock.set(NINE + 3 * 60 * MINUTE);
            assert_eq!(s.send_due(&|| clock.get()).await.unwrap(), None);
            assert_eq!(p.asked_for(CREATE).len(), 1);
            let rkey = json_of(&p.asked_for(CREATE)[0])["rkey"].as_str().unwrap().to_string();
            assert!(doc(&s)["url"].as_str().unwrap().ends_with(&rkey));
        });
    }

    #[test]
    fn one_that_never_arrived_is_sent_again_under_the_same_key() {
        let none = json!({"error": "RecordNotFound"});
        let (p, s) =
            with(&[(CREATE, 502, Value::Null), created(), (GET, 400, none)], MemorySecrets::default());
        run(async {
            plan(&s, NINE).await;
            s.send_due(&|| NINE).await.unwrap();
            s.send_due(&|| NINE + MINUTE).await.unwrap();
            let keys: Vec<_> = p.asked_for(CREATE).iter().map(|r| json_of(r)["rkey"].clone()).collect();
            assert_eq!(keys.len(), 2);
            assert_eq!(keys[0], keys[1]);
            assert!(doc(&s).get("url").is_some());
        });
    }

    #[test]
    fn a_missed_post_can_be_sent_after_all_and_a_waiting_one_moved() {
        let (p, s) = with(&[created()], MemorySecrets::default());
        run(async {
            plan(&s, NINE).await;
            plan(&s, NINE + 5 * MINUTE).await;
            assert_eq!(doc(&s)["scheduled"], NINE + 5 * MINUTE);
            assert_eq!(s.send_due(&|| NINE).await.unwrap(), Some(5 * MINUTE));
            let late = NINE + 90 * MINUTE;
            s.send_due(&|| late).await.unwrap();
            assert_eq!(doc(&s)["missed"], NINE + 5 * MINUTE);
            plan(&s, late).await;
            assert!(doc(&s).get("missed").is_none());
            s.send_due(&|| late).await.unwrap();
            assert!(doc(&s).get("url").is_some());
            assert_eq!(p.asked_for(CREATE).len(), 1);
        });
    }

    #[test]
    fn a_post_bluesky_refuses_says_why_and_waits_no_more() {
        let no = json!({"error": "InvalidRequest", "message": "Not that"});
        let (_, s) = with(&[(CREATE, 400, no)], MemorySecrets::default());
        run(async {
            plan(&s, NINE).await;
            assert_eq!(s.send_due(&|| NINE).await.unwrap(), None);
            assert_eq!(doc(&s)["error"], "Not that");
        });
    }

    #[test]
    fn one_taken_back_or_whose_document_is_gone_is_not_sent() {
        let (p, s) = with(&[created()], MemorySecrets::default());
        run(async {
            plan(&s, NINE).await;
            let app = Some("org.moxon-os.social");
            s.handle_for(Some("org.other"), "unschedule", json!({"doc": "d"})).await.unwrap();
            assert_eq!(s.send_due(&|| 0).await.unwrap(), Some(NINE), "not another app's to take back");
            s.handle_for(app, "unschedule", json!({"doc": "d"})).await.unwrap();
            assert_eq!(s.send_due(&|| NINE).await.unwrap(), None);
            plan(&s, NINE).await;
            let Db::Memory(m) = &s.db else { unreachable!() };
            m.docs.borrow_mut().clear();
            assert_eq!(s.send_due(&|| NINE).await.unwrap(), None);
            assert!(p.asked_for(CREATE).is_empty());
        });
    }

    #[test]
    fn what_cannot_be_posted_is_refused_when_scheduled() {
        let (_, s) =
            with(&[("com.atproto.server.createSession", 200, session_json("a1"))], MemorySecrets::default());
        run(async {
            for (post, doc, want) in [
                (json!({"account": ALICE, "text": " "}), "d", protocol::bus::code::BAD_REQUEST),
                (json!({"account": ALICE, "text": "x".repeat(301)}), "d", code::TOO_LONG),
                (json!({"account": "bluesky:did:plc:bob", "text": "Hi"}), "d", NOT_FOUND),
                (json!({"account": ALICE, "text": "Hi"}), "none", NOT_FOUND),
            ] {
                let params = json!({"doc": doc, "at": NINE, "post": post});
                assert_eq!(s.handle_for(None, "schedule", params).await.unwrap_err().code, want);
            }
        });
    }
}
