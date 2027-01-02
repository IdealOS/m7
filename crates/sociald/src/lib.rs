//! The `social` service (see `protocol::social`): connects Bluesky accounts and
//! posts to them for apps.
//!
//! [`bluesky`] talks to Bluesky, [`facets`] finds the links, mentions and tags
//! in a post, [`pictures`] reads the pictures of one, [`timeline`] reads others' posts and
//! [`thumbs`] fetches their pictures, and [`Sociald`] answers the bus, keeping each account's session
//! in secretsd (see [`Secrets`]), as [`schedule`] keeps the posts waiting for
//! their time. No session is held in memory between requests,
//! so a session refreshed by one post is the one the next post uses, and
//! sociald starting before secretsd only fails the requests made meanwhile.

pub mod bluesky;
pub mod db;
pub mod facets;
pub mod fake;
pub mod http;
pub mod pictures;
pub mod schedule;
pub mod thumbs;
pub mod timeline;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use bus_client::service::{error, parse, to_value};
use bus_client::{CallError, Client, Incoming};
use protocol::BusError;
use protocol::bus::{Sender, code as bus_code};
use protocol::social::{
    Account, AccountParams, AccountsResult, BLUESKY_DEFAULT_SERVER, BLUESKY_MAX_GRAPHEMES,
    ConnectBlueskyParams, DEFAULT_TIMELINE_LIMIT, FeedPicture, MAX_TIMELINE_LIMIT, Network, PictureParams,
    PostParams, Posted, TimelinePage, TimelineParams, UnscheduleParams, code, method,
};
use serde_json::{Value, json};

use bluesky::Session;
use db::Db;
use http::Http;
use schedule::Schedule;
use thumbs::{Fetcher, Missing};
use tokio::sync::Semaphore;

/// The longest handle `connect_bluesky` takes, in bytes (a DNS name's limit).
pub const MAX_HANDLE: usize = 253;
/// The longest app password `connect_bluesky` takes, in bytes.
pub const MAX_PASSWORD: usize = 128;
/// The most of a post's text `post` reads, in bytes, before counting graphemes.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

/// The code secretsd (and sociald) answer with for what isn't there.
pub const NOT_FOUND: &str = "not_found";

/// The prefix of each Bluesky account's secret (and of its [`Account::id`]).
const BLUESKY: &str = "bluesky:";

/// Where accounts' sessions are kept: secretsd, or a map in tests.
#[allow(async_fn_in_trait)]
pub trait Secrets {
    async fn get(&self, name: &str) -> Result<Option<String>, String>;
    async fn put(&self, name: &str, value: &str) -> Result<(), String>;
    async fn delete(&self, name: &str) -> Result<(), String>;
    async fn list(&self) -> Result<Vec<String>, String>;
}

/// secretsd, over the bus: each secret is sociald's own.
pub struct BusSecrets(pub Client);

impl BusSecrets {
    async fn call(&self, m: &str, params: Value) -> Result<Value, CallError> {
        self.0.request(protocol::secrets::SERVICE, m, params).await
    }
}

impl Secrets for BusSecrets {
    async fn get(&self, name: &str) -> Result<Option<String>, String> {
        match self.call(protocol::secrets::method::GET, json!({"name": name})).await {
            Ok(v) => Ok(v.get("value").and_then(Value::as_str).map(str::to_string)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    async fn put(&self, name: &str, value: &str) -> Result<(), String> {
        let params = json!({"name": name, "value": value});
        self.call(protocol::secrets::method::PUT, params).await.map(|_| ()).map_err(|e| e.to_string())
    }
    async fn delete(&self, name: &str) -> Result<(), String> {
        match self.call(protocol::secrets::method::DELETE, json!({"name": name})).await {
            Ok(_) => Ok(()),
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
    async fn list(&self) -> Result<Vec<String>, String> {
        let v = self.call(protocol::secrets::method::LIST, Value::Null).await.map_err(|e| e.to_string())?;
        let names = v.get("names").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(names.into_iter().filter_map(|n| n.as_str().map(str::to_string)).collect())
    }
}

/// Secrets kept in memory only, for `sociald --fake` (the hosted session on a
/// Mac runs no secretsd) and tests: forgotten when sociald stops.
#[derive(Default)]
pub struct MemorySecrets(pub RefCell<BTreeMap<String, String>>);

impl Secrets for MemorySecrets {
    async fn get(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.0.borrow().get(name).cloned())
    }
    async fn put(&self, name: &str, value: &str) -> Result<(), String> {
        self.0.borrow_mut().insert(name.into(), value.into());
        Ok(())
    }
    async fn delete(&self, name: &str) -> Result<(), String> {
        self.0.borrow_mut().remove(name);
        Ok(())
    }
    async fn list(&self) -> Result<Vec<String>, String> {
        Ok(self.0.borrow().keys().cloned().collect())
    }
}

pub struct Sociald<S: Secrets> {
    http: Arc<dyn Http>,
    fetch: Fetcher,
    fetches: Semaphore,
    secrets: S,
    db: Db,
    schedule: Schedule,
}

/// A failure to reach secretsd.
fn no_secrets(e: String) -> BusError {
    error(code::UNAVAILABLE, format!("couldn't reach the secrets service: {e}"))
}

/// A Bluesky failure, as the bus's error.
fn bluesky_error(e: bluesky::Error) -> BusError {
    match e {
        bluesky::Error::Refused(why) => error(code::REFUSED, why),
        bluesky::Error::SignedOut => {
            error(code::SIGNED_OUT, "Bluesky signed this account out: connect it again")
        }
        bluesky::Error::Unavailable(why) => error(code::UNAVAILABLE, why),
        bluesky::Error::CodeNeeded => {
            error(code::CODE_NEEDED, "Bluesky emailed you a sign-in code: type it in")
        }
    }
}

fn account_of(s: &Session) -> Account {
    Account {
        id: format!("{BLUESKY}{}", s.did),
        network: Network::Bluesky,
        handle: s.handle.clone(),
        signed_out: s.signed_out,
    }
}

/// Run blocking `f` (requests to the network) off the bus's thread.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, BusError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| error(code::UNAVAILABLE, format!("stopped: {e}")))
}

impl<S: Secrets> Sociald<S> {
    pub fn new(http: Arc<dyn Http>, fetch: Fetcher, secrets: S, db: Db) -> Sociald<S> {
        Sociald {
            http,
            fetch,
            fetches: Semaphore::new(thumbs::AT_ONCE),
            secrets,
            db,
            schedule: Schedule::default(),
        }
    }

    /// The session kept for account `id`, or `not_found`.
    async fn session(&self, id: &str) -> Result<Session, BusError> {
        let not_found = || error(NOT_FOUND, format!("no account {id} is connected"));
        if !id.starts_with(BLUESKY) {
            return Err(not_found());
        }
        let kept = self.secrets.get(id).await.map_err(no_secrets)?.ok_or_else(not_found)?;
        serde_json::from_str(&kept)
            .map_err(|_| error(code::UNAVAILABLE, format!("account {id} is kept oddly")))
    }

    async fn keep(&self, s: &Session) -> Result<(), BusError> {
        let value = serde_json::to_string(s).expect("a session is JSON");
        self.secrets.put(&account_of(s).id, &value).await.map_err(no_secrets)
    }

    pub async fn accounts(&self) -> Result<AccountsResult, BusError> {
        let mut accounts = Vec::new();
        for name in self.secrets.list().await.map_err(no_secrets)? {
            if name.starts_with(BLUESKY)
                && let Ok(s) = self.session(&name).await
            {
                accounts.push(account_of(&s));
            }
        }
        accounts.sort_by(|a, b| a.handle.cmp(&b.handle));
        Ok(AccountsResult { accounts })
    }

    pub async fn connect_bluesky(&self, p: ConnectBlueskyParams) -> Result<Account, BusError> {
        let handle = p.handle.trim().trim_start_matches('@').to_string();
        if handle.is_empty() || handle.len() > MAX_HANDLE {
            return Err(error(bus_code::BAD_REQUEST, "a handle, such as alice.bsky.social"));
        }
        let password = p.password.trim().to_string();
        if password.is_empty() || password.len() > MAX_PASSWORD {
            return Err(error(bus_code::BAD_REQUEST, "the account's password, or an app password"));
        }
        let auth_code = p.code.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
        if auth_code.as_ref().is_some_and(|c| c.len() > MAX_PASSWORD) {
            return Err(error(bus_code::BAD_REQUEST, "a sign-in code, from Bluesky's email"));
        }
        let server = bluesky::server_url(p.server.as_deref().unwrap_or(BLUESKY_DEFAULT_SERVER))
            .map_err(|e| error(bus_code::BAD_REQUEST, e))?;
        let http = self.http.clone();
        let session = blocking(move || {
            bluesky::connect(&*http, &server, &handle, &password, auth_code.as_deref(), &bluesky::now())
        })
        .await?
        .map_err(bluesky_error)?;
        self.keep(&session).await?;
        log::info!("sociald: connected {}", session.handle);
        Ok(account_of(&session))
    }

    pub async fn disconnect(&self, p: AccountParams) -> Result<(), BusError> {
        let session = self.session(&p.account).await?;
        self.secrets.delete(&p.account).await.map_err(no_secrets)?;
        log::info!("sociald: disconnected {}", session.handle);
        let http = self.http.clone();
        blocking(move || bluesky::sign_out(&*http, &session)).await
    }

    /// Post for `app` (`None` for a tool or a service).
    pub async fn post(&self, p: PostParams, app: Option<&str>) -> Result<Posted, BusError> {
        let (uri, session) = self.send(p, app, None).await?;
        Ok(Posted { url: bluesky::post_url(&session.handle, &uri), uri })
    }

    /// Whether `p`'s text can be posted.
    fn check_text(&self, p: &PostParams) -> Result<(), BusError> {
        if p.text.len() > MAX_TEXT_BYTES || bluesky_too_long(&p.text) {
            return Err(error(
                code::TOO_LONG,
                format!("Bluesky takes at most {BLUESKY_MAX_GRAPHEMES} characters"),
            ));
        }
        if p.text.trim().is_empty() && p.images.is_empty() {
            return Err(error(bus_code::BAD_REQUEST, "there's nothing to post"));
        }
        Ok(())
    }

    /// Post `p` for `app`, under key `rkey` if one was chosen: its URI, and the
    /// session it went with.
    async fn send(
        &self,
        p: PostParams,
        app: Option<&str>,
        rkey: Option<String>,
    ) -> Result<(String, Session), BusError> {
        self.check_text(&p)?;
        let pictures = pictures::read(&self.db, p.images, app).await?;
        let text = p.text;
        self.as_account(&p.account, move |http, s| {
            bluesky::post(http, s, &text, &pictures, &bluesky::now(), rkey.as_deref())
        })
        .await
    }

    pub async fn timeline(&self, p: TimelineParams) -> Result<TimelinePage, BusError> {
        let limit = p.limit.unwrap_or(DEFAULT_TIMELINE_LIMIT);
        if !(1..=MAX_TIMELINE_LIMIT).contains(&limit) {
            return Err(error(bus_code::BAD_REQUEST, format!("a limit is 1 to {MAX_TIMELINE_LIMIT}")));
        }
        let cursor = p.cursor;
        let (v, _) = self
            .as_account(&p.account, move |http, s| bluesky::timeline(http, s, cursor.as_deref(), limit))
            .await?;
        Ok(timeline::page(&v))
    }

    /// Fetch a timeline's picture, for `app` to read.
    pub async fn picture(&self, p: PictureParams, app: Option<&str>) -> Result<FeedPicture, BusError> {
        let address = thumbs::address(&p.url)
            .ok_or_else(|| error(bus_code::BAD_REQUEST, "a picture's address, as the timeline gives it"))?;
        let _turn = self.fetches.acquire().await.expect("never closed");
        let fetch = self.fetch.clone();
        let bytes = blocking(move || thumbs::fetch(&*fetch, &address)).await?.map_err(|e| match e {
            Missing::Gone(why) => error(NOT_FOUND, why),
            Missing::Now(why) => error(code::UNAVAILABLE, why),
        })?;
        let hash = self.db.keep_blob(bytes, app).await.map_err(|e| error(code::UNAVAILABLE, e))?;
        Ok(FeedPicture { hash })
    }

    /// Do `call` (requests to Bluesky, off the bus's thread) as account `id`,
    /// keeping its session if it was refreshed or signed out on the way, even
    /// if `call` failed. The answer, and the session it was got with.
    async fn as_account<T: Send + 'static>(
        &self,
        id: &str,
        call: impl FnOnce(&dyn Http, &Session) -> bluesky::Outcome<T> + Send + 'static,
    ) -> Result<(T, Session), BusError> {
        let session = self.session(id).await?;
        if session.signed_out {
            return Err(bluesky_error(bluesky::Error::SignedOut));
        }
        let (http, s) = (self.http.clone(), session.clone());
        let out = blocking(move || call(&*http, &s)).await?;
        if let Some(changed) = &out.session {
            self.keep(changed).await?;
        }
        let used = out.session.unwrap_or(session);
        Ok((out.result.map_err(bluesky_error)?, used))
    }

    /// Answer method `m`, asked by `app` (`None` for a tool or a service).
    pub async fn handle_for(&self, app: Option<&str>, m: &str, params: Value) -> Result<Value, BusError> {
        match m {
            method::ACCOUNTS => self.accounts().await.map(to_value),
            method::CONNECT_BLUESKY => self.connect_bluesky(parse(params)?).await.map(to_value),
            method::DISCONNECT => self.disconnect(parse(params)?).await.map(|()| Value::Null),
            method::POST => self.post(parse(params)?, app).await.map(to_value),
            method::SCHEDULE => self.schedule(parse(params)?, app).await.map(|()| Value::Null),
            method::UNSCHEDULE => {
                self.unschedule(&parse::<UnscheduleParams>(params)?.doc, app).await.map(|()| Value::Null)
            }
            method::TIMELINE => self.timeline(parse(params)?).await.map(to_value),
            method::PICTURE => self.picture(parse(params)?, app).await.map(to_value),
            other => Err(error(bus_code::BAD_REQUEST, format!("social has no method {other:?}"))),
        }
    }
}

/// Whether `text` is more than a Bluesky post may be.
pub fn bluesky_too_long(text: &str) -> bool {
    facets::graphemes(text) > BLUESKY_MAX_GRAPHEMES
}

/// Serve on `bus`, which must already have claimed `social`, until it closes,
/// keeping sessions in secretsd (or, `fake`, in memory, starting with
/// [`fake::HANDLE`] connected). Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, http: Arc<dyn Http>, fetch: Fetcher, fake: bool) -> Result<(), String> {
    if fake {
        serve_with(bus.clone(), Sociald::new(http, fetch, fake::secrets(), Db::Bus(bus))).await
    } else {
        serve_with(bus.clone(), Sociald::new(http, fetch, BusSecrets(bus.clone()), Db::Bus(bus))).await
    }
}

async fn serve_with<S: Secrets + 'static>(bus: Client, sociald: Sociald<S>) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let sociald = Rc::new(sociald);
    let s = sociald.clone();
    let clock = || jiff::Timestamp::now().as_millisecond();
    let schedule = tokio::task::spawn_local(async move { s.keep_schedule(&clock).await });
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, from, method, params, .. } = incoming {
            let (s, bus) = (sociald.clone(), bus.clone());
            tokio::task::spawn_local(async move {
                let app = match &from {
                    Some(Sender::App { app, .. }) => Some(app.as_str()),
                    _ => None,
                };
                let answer = s.handle_for(app, &method, params).await;
                let _ = bus.respond(id, answer).await;
            });
        }
    }
    schedule.abort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluesky::tests::{Pretend, json_of, session_json};
    use crate::http::Body;
    use protocol::social::{BLUESKY_MAX_ALT, BLUESKY_MAX_IMAGE_BYTES};

    fn run<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    fn sociald(answers: &[(&'static str, u16, Value)]) -> (Arc<Pretend>, Sociald<MemorySecrets>) {
        let p = Arc::new(Pretend::new(answers));
        let pictures = [
            ("png", b"\x89PNG\r\n\x1a\n and so on".to_vec()),
            ("jpeg", b"\xff\xd8\xff and so on".to_vec()),
            ("gif", b"GIF89a".to_vec()),
            ("huge", [&b"\xff\xd8\xff"[..], &vec![0; BLUESKY_MAX_IMAGE_BYTES]].concat()),
        ];
        let blobs = pictures.into_iter().map(|(h, b)| (h.to_string(), b)).collect();
        let db = Db::Memory(db::Memory { blobs, ..Default::default() });
        (p.clone(), Sociald::new(p, Arc::new(crate::fake::Fake::default()), MemorySecrets::default(), db))
    }

    impl Sociald<MemorySecrets> {
        async fn handle(&self, m: &str, params: Value) -> Result<Value, BusError> {
            self.handle_for(None, m, params).await
        }
    }

    const ALICE: &str = "bluesky:did:plc:alice";

    #[test]
    fn connecting_keeps_the_session_but_not_the_password() {
        let (p, s) = sociald(&[("com.atproto.server.createSession", 200, session_json("a1"))]);
        run(async {
            let connect = json!({"handle": " @alice.bsky.social ", "app_password": "abcd-efgh-ijkl-mnop"});
            let a = s.handle("connect_bluesky", connect).await.unwrap();
            assert_eq!(a, json!({"id": ALICE, "network": "bluesky", "handle": "alice.bsky.social"}));
            let kept = s.secrets.0.borrow().get(ALICE).cloned().unwrap();
            assert!(kept.contains("\"access\":\"a1\"") && !kept.contains("abcd-efgh"), "{kept}");
            assert_eq!(
                crate::bluesky::tests::json_of(&p.asked.lock().unwrap()[0])["identifier"],
                "alice.bsky.social"
            );
            let all = s.handle("accounts", Value::Null).await.unwrap();
            assert_eq!(all["accounts"][0]["id"], ALICE);
        });
    }

    #[test]
    fn connecting_checks_what_it_is_given() {
        let (_, s) = sociald(&[]);
        run(async {
            for bad in [
                json!({"handle": "", "password": "x"}),
                json!({"handle": "a.b", "password": "  "}),
                json!({"handle": "a.b", "password": "x", "server": "http://pds.example"}),
            ] {
                let e = s.handle("connect_bluesky", bad).await.unwrap_err();
                assert_eq!(e.code, bus_code::BAD_REQUEST);
            }
        });
    }

    #[test]
    fn posting_keeps_a_refreshed_session() {
        let (_, s) = sociald(&[
            ("com.atproto.server.createSession", 200, session_json("a1")),
            ("com.atproto.repo.createRecord", 400, json!({"error": "ExpiredToken"})),
            (
                "com.atproto.repo.createRecord",
                200,
                json!({"uri": "at://did:plc:alice/app.bsky.feed.post/3kq"}),
            ),
            ("com.atproto.server.refreshSession", 200, session_json("a2")),
        ]);
        run(async {
            s.handle(
                "connect_bluesky",
                json!({"handle": "alice.bsky.social", "password": "abcd-efgh-ijkl-mnop"}),
            )
            .await
            .unwrap();
            let posted =
                s.handle("post", json!({"account": ALICE, "text": "Hello from Moxon"})).await.unwrap();
            assert_eq!(posted["url"], "https://bsky.app/profile/alice.bsky.social/post/3kq");
            assert!(s.secrets.0.borrow()[ALICE].contains("\"access\":\"a2\""));
        });
    }

    #[test]
    fn a_signed_out_account_says_so_and_stays_listed() {
        let expired = json!({"error": "ExpiredToken"});
        let (p, s) = sociald(&[
            ("com.atproto.server.createSession", 200, session_json("a1")),
            ("com.atproto.repo.createRecord", 400, expired.clone()),
            ("com.atproto.server.refreshSession", 400, expired),
        ]);
        run(async {
            s.handle(
                "connect_bluesky",
                json!({"handle": "alice.bsky.social", "password": "abcd-efgh-ijkl-mnop"}),
            )
            .await
            .unwrap();
            let post = json!({"account": ALICE, "text": "hi"});
            assert_eq!(s.handle("post", post.clone()).await.unwrap_err().code, code::SIGNED_OUT);
            let all = s.handle("accounts", Value::Null).await.unwrap();
            assert_eq!(all["accounts"][0]["signed_out"], true);
            let asked = p.asked.lock().unwrap().len();
            assert_eq!(s.handle("post", post).await.unwrap_err().code, code::SIGNED_OUT);
            assert_eq!(p.asked.lock().unwrap().len(), asked, "not tried again once signed out");
        });
    }

    #[test]
    fn posts_must_fit_and_name_an_account() {
        let (_, s) = sociald(&[]);
        run(async {
            let long = "é".repeat(BLUESKY_MAX_GRAPHEMES + 1);
            let e = s.handle("post", json!({"account": ALICE, "text": long})).await.unwrap_err();
            assert_eq!(e.code, code::TOO_LONG);
            // 300 family emoji are many bytes but 300 graphemes: that fits.
            assert!(!bluesky_too_long(&"👨‍👩‍👧".repeat(BLUESKY_MAX_GRAPHEMES)));
            let e = s.handle("post", json!({"account": ALICE, "text": " \n"})).await.unwrap_err();
            assert_eq!(e.code, bus_code::BAD_REQUEST);
            let e = s.handle("post", json!({"account": ALICE, "text": "hi"})).await.unwrap_err();
            assert_eq!(e.code, NOT_FOUND);
            let e = s.handle("post", json!({"account": "mail:x", "text": "hi"})).await.unwrap_err();
            assert_eq!(e.code, NOT_FOUND);
            assert!(s.handle("delete_everything", Value::Null).await.is_err());
        });
    }

    #[test]
    fn pictures_are_uploaded_then_named_by_the_post_with_their_descriptions() {
        let blob =
            |n: u32| json!({"$type": "blob", "ref": {"$link": format!("b{n}")}, "mimeType": "x", "size": n});
        let (p, s) = sociald(&[
            ("com.atproto.server.createSession", 200, session_json("a1")),
            ("com.atproto.server.refreshSession", 200, session_json("a2")),
            ("com.atproto.repo.uploadBlob", 400, json!({"error": "ExpiredToken"})),
            ("com.atproto.repo.uploadBlob", 200, json!({"blob": blob(1)})),
            ("com.atproto.repo.uploadBlob", 200, json!({"blob": blob(2)})),
            (
                "com.atproto.repo.createRecord",
                200,
                json!({"uri": "at://did:plc:alice/app.bsky.feed.post/3k"}),
            ),
        ]);
        run(async {
            let app = json!({"handle": "alice.bsky.social", "password": "abcd-efgh-ijkl-mnop"});
            s.handle("connect_bluesky", app).await.unwrap();
            // No words: a picture is enough.
            let post = json!({"account": ALICE, "text": "", "images": [
                {"blob": "png", "alt": " A window ", "width": 1200, "height": 800},
                {"blob": "jpeg", "width": 3, "height": 4}]});
            s.handle("post", post).await.unwrap();
            let sent = p.asked_for("uploadBlob");
            assert_eq!(sent.len(), 3, "the first again once the session was refreshed");
            assert!(matches!(&sent[1].body, Body::File("image/png", b) if b.ends_with(b"and so on")));
            assert!(matches!(&sent[2].body, Body::File("image/jpeg", _)));
            assert_eq!(sent[2].bearer.as_deref(), Some("a2"));
            let create = p.asked_for("createRecord");
            assert_eq!(create.len(), 1);
            let embed = &json_of(&create[0])["record"]["embed"];
            let want = json!({"$type": "app.bsky.embed.images", "images": [
                {"image": blob(1), "alt": "A window", "aspectRatio": {"width": 1200, "height": 800}},
                {"image": blob(2), "alt": "", "aspectRatio": {"width": 3, "height": 4}}]});
            assert_eq!(*embed, want);
        });
    }

    #[test]
    fn pictures_bluesky_wouldnt_take_are_refused_before_anything_is_sent() {
        let (p, s) = sociald(&[]);
        run(async {
            let why = async |images: Value| {
                let post = json!({"account": ALICE, "text": "hi", "images": images});
                s.handle("post", post).await.unwrap_err().code
            };
            let png = json!({"blob": "png", "width": 1, "height": 1});
            assert_eq!(why(json!([png, png, png, png, png])).await, bus_code::BAD_REQUEST);
            assert_eq!(why(json!([{"blob": "huge", "width": 1, "height": 1}])).await, code::TOO_BIG);
            assert_eq!(why(json!([{"blob": "gif", "width": 1, "height": 1}])).await, bus_code::BAD_REQUEST);
            assert_eq!(why(json!([{"blob": "png", "width": 0, "height": 1}])).await, bus_code::BAD_REQUEST);
            assert_eq!(why(json!([{"blob": "gone", "width": 1, "height": 1}])).await, NOT_FOUND);
            let long = "é".repeat(BLUESKY_MAX_ALT + 1);
            let wordy = json!([{"blob": "png", "alt": long, "width": 1, "height": 1}]);
            assert_eq!(why(wordy).await, bus_code::BAD_REQUEST);
            assert!(p.asked.lock().unwrap().is_empty());
        });
    }

    #[test]
    fn disconnecting_forgets_and_ends_the_session() {
        let (p, s) = sociald(&[
            ("com.atproto.server.createSession", 200, session_json("a1")),
            ("com.atproto.server.deleteSession", 200, Value::Null),
        ]);
        run(async {
            s.handle(
                "connect_bluesky",
                json!({"handle": "alice.bsky.social", "password": "abcd-efgh-ijkl-mnop"}),
            )
            .await
            .unwrap();
            s.handle("disconnect", json!({"account": ALICE})).await.unwrap();
            assert!(s.secrets.0.borrow().is_empty());
            assert_eq!(p.asked_for("deleteSession")[0].bearer.as_deref(), Some("r-a1"));
            let e = s.handle("disconnect", json!({"account": ALICE})).await.unwrap_err();
            assert_eq!(e.code, NOT_FOUND);
        });
    }

    #[test]
    fn a_timelines_pictures_are_fetched_and_kept() {
        let (_, s) = sociald(&[]);
        let page = timeline::page(&crate::fake::timeline());
        let thumb = page.posts[1].images[0].thumb.clone().unwrap();
        run(async {
            let p = s.handle("picture", json!({"url": thumb})).await.unwrap();
            assert!(p["hash"].as_str().unwrap().ends_with("bytes"), "{p}");
            let gone = "https://cdn.bsky.app/img/feed_thumbnail/plain/did:plc:sam/none@jpeg";
            assert_eq!(s.handle("picture", json!({"url": gone})).await.unwrap_err().code, NOT_FOUND);
            let e = s.handle("picture", json!({"url": "https://example.com/a.jpg"})).await.unwrap_err();
            assert_eq!(e.code, bus_code::BAD_REQUEST, "only Bluesky's servers");
        });
    }

    #[test]
    fn the_timeline_is_read_as_the_account_with_a_refresh_kept() {
        let (p, s) = sociald(&[
            ("com.atproto.server.createSession", 200, session_json("a1")),
            ("app.bsky.feed.getTimeline", 400, json!({"error": "ExpiredToken"})),
            ("app.bsky.feed.getTimeline", 200, crate::timeline::tests::sample()),
            ("com.atproto.server.refreshSession", 200, session_json("a2")),
        ]);
        run(async {
            s.handle(
                "connect_bluesky",
                json!({"handle": "alice.bsky.social", "password": "abcd-efgh-ijkl-mnop"}),
            )
            .await
            .unwrap();
            let page =
                s.handle("timeline", json!({"account": ALICE, "cursor": "c1", "limit": 20})).await.unwrap();
            assert_eq!(page["posts"].as_array().unwrap().len(), 3);
            assert_eq!(page["cursor"], "c2");
            let asked = p.asked_for("getTimeline");
            assert_eq!(asked[1].url, "https://pds.example/xrpc/app.bsky.feed.getTimeline?limit=20&cursor=c1");
            assert_eq!(asked[1].bearer.as_deref(), Some("a2"));
            assert!(s.secrets.0.borrow()[ALICE].contains("\"access\":\"a2\""));
            let e = s.handle("timeline", json!({"account": ALICE, "limit": 0})).await.unwrap_err();
            assert_eq!(e.code, bus_code::BAD_REQUEST);
        });
    }
}
