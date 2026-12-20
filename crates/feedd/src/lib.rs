//! The `feed` service: keeps the user's feeds (RSS, Atom, JSON Feed) fresh as `Feed` and
//! `FeedItem` documents (see `protocol::feed`).
//!
//! feedd fetches each feed through `net-fetch` ([`fetch::helper`]), sandboxed, and
//! has `feed-worker` read it ([`worker`], [`rss`], [`date`]), sandboxed too;
//! [`engine`] decides what's due and keeps what the feeds say. What it knows
//! about each fetch (ETags, failures, when next) is in its own file
//! ([`state`]). It looks for feeds that are due every minute, at once when a
//! Feed is made or changed, and when asked to refresh.

pub mod atom;
pub mod date;
pub mod discover;
pub mod docs;
pub mod engine;
pub mod jsonfeed;
pub mod opml;
pub mod rss;
pub mod state;
pub mod worker;

use std::rc::Rc;
use std::time::Duration;

use bus_client::service::{error, parse, to_value};
use bus_client::{Client, Incoming, activity};
use protocol::BusError;
use protocol::activity::Activity;
use protocol::bus::code as bus_code;
use protocol::db;
use protocol::feed::{
    ImportOpmlParams, LoadArticleParams, LoadPictureParams, MAX_OPML_BYTES, RefreshParams, SERVICE,
    StatusResult, method,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify};

use crate::docs::BusDocs;
use crate::engine::Engine;

/// How often feedd looks for feeds that are due, at most.
const LOOK_SECS: u64 = 60;

struct Shared {
    bus: Client,
    engine: Engine<BusDocs>,
    /// Held by a refresh, so one runs at a time.
    busy: Mutex<()>,
    /// Look now.
    wake: Notify,
    /// A feed asked for by `refresh`, or every feed (`Some(None)`).
    asked: std::cell::RefCell<Option<Option<String>>>,
    /// Numbers the pictures loaded, for their activities.
    pictures: std::sync::atomic::AtomicU64,
}

/// The host in `url`, to say where a picture comes from.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

impl Shared {
    async fn run_refresh(&self) {
        let _busy = self.busy.lock().await;
        let asked = self.asked.borrow_mut().take();
        let mut job = Activity {
            service: SERVICE.into(),
            id: "refresh".into(),
            title: "Checking feeds".into(),
            ..Activity::default()
        };
        activity::publish(&self.bus, &job).await;
        let r = match &asked {
            Some(only) => self.engine.refresh(only.as_deref(), true).await,
            None => self.engine.refresh(None, false).await,
        };
        job.ended = true;
        activity::publish(&self.bus, &job).await;
        if let Err(e) = r {
            log::info!("feedd: couldn't look at the feeds: {e}");
        }
    }

    /// `load_picture`; asked as a streamed request (`stream` is its id), each
    /// part says how the picture's coming: a [`protocol::progress::Part`].
    async fn load_picture(&self, params: Value, stream: Option<u64>) -> Result<Value, BusError> {
        let p: LoadPictureParams = parse(params)?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<protocol::progress::Progress>();
        let bus = self.bus.clone();
        let mut job = Activity {
            service: SERVICE.into(),
            id: format!("picture-{}", self.pictures.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
            title: format!("Loading a picture from {}", host_of(&p.url)),
            ..Activity::default()
        };
        let parts = tokio::task::spawn_local(async move {
            activity::publish(&bus, &job).await;
            let mut told = std::time::Instant::now();
            while let Some(part) = rx.recv().await {
                if told.elapsed() >= std::time::Duration::from_millis(protocol::activity::EVERY_MS) {
                    job.progress = Some(part.clone());
                    activity::publish(&bus, &job).await;
                    told = std::time::Instant::now();
                }
                if let Some(id) = stream {
                    let _ = bus.stream(id, to_value(protocol::progress::Part::from(part))).await;
                }
            }
            job.ended = true;
            activity::publish(&bus, &job).await;
        });
        let r = self
            .engine
            .load_picture(&p.item, &p.url, move |part| {
                let _ = tx.send(part);
            })
            .await;
        let _ = parts.await;
        match r {
            Ok(()) => Ok(json!({})),
            Err(why) => Err(error(bus_code::BAD_REQUEST, why)),
        }
    }

    async fn handle(&self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::REFRESH => {
                let p: RefreshParams = parse(params)?;
                let mut asked = self.asked.borrow_mut();
                *asked = match (asked.take(), p.feed) {
                    (Some(Some(a)), Some(b)) if a == b => Some(Some(a)),
                    (None, Some(b)) => Some(Some(b)),
                    _ => Some(None),
                };
                self.wake.notify_one();
                Ok(json!({}))
            }
            method::STATUS => Ok(to_value(StatusResult { feeds: self.engine.status() })),
            method::LOAD_PICTURE => self.load_picture(params, None).await,
            method::LOAD_ARTICLE => {
                let p: LoadArticleParams = parse(params)?;
                match self.engine.load_article(&p.item).await {
                    Ok(()) => {
                        // Its pictures, for the new tree, at the next look.
                        self.wake.notify_one();
                        Ok(json!({}))
                    }
                    Err(why) => Err(error(bus_code::BAD_REQUEST, why)),
                }
            }
            method::IMPORT_OPML => {
                let p: ImportOpmlParams = parse(params)?;
                if p.opml.len() > MAX_OPML_BYTES {
                    return Err(error(bus_code::BAD_REQUEST, "That subscription list is too big."));
                }
                match self.engine.import_opml(p.opml).await {
                    Ok(r) => {
                        self.wake.notify_one();
                        Ok(to_value(r))
                    }
                    Err(why) => Err(error(bus_code::BAD_REQUEST, why)),
                }
            }
            other => Err(error(bus_code::BAD_REQUEST, format!("feed has no method {other:?}"))),
        }
    }
}

/// Wake the refresh whenever a Feed is made or changes. Started again if db
/// goes away.
async fn follow_feeds(s: Rc<Shared>) {
    let q = json!({"type": engine::FEED, "fields": ["url"], "limit": 10000});
    loop {
        match s.bus.request_stream(db::SERVICE, db::method::WATCH, q.clone()).await {
            Ok(mut parts) => {
                while let Some(Ok(_)) = parts.next().await {
                    s.wake.notify_one();
                }
            }
            Err(e) => log::info!("feedd: can't follow feeds yet: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Serve on `bus`, which must already have claimed `feed`, until it closes.
/// Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, engine: Engine<BusDocs>) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let shared = Rc::new(Shared {
        bus: bus.clone(),
        engine,
        busy: Mutex::new(()),
        wake: Notify::new(),
        asked: std::cell::RefCell::new(None),
        pictures: Default::default(),
    });
    let s = shared.clone();
    tokio::task::spawn_local(async move {
        // session starts every service at once, so dbd may not be up yet:
        // looking now would fail, and following would wait out its retry.
        if let Err(e) = bus_client::service::wait_for_service(&s.bus, "feedd", db::SERVICE).await {
            log::warn!("feedd: {e}");
        }
        tokio::task::spawn_local(follow_feeds(s.clone()));
        loop {
            s.run_refresh().await;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(LOOK_SECS)) => {}
                _ = s.wake.notified() => {}
            }
        }
    });
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, method, params, stream, .. } = incoming {
            let s = shared.clone();
            tokio::task::spawn_local(async move {
                let answer = if stream && method == method::LOAD_PICTURE {
                    s.load_picture(params, Some(id)).await
                } else {
                    s.handle(&method, params).await
                };
                let _ = s.bus.respond(id, answer).await;
            });
        }
    }
    Ok(())
}
