//! The `pdf` service: a `Document`'s pages, drawn into surfaces the compositor
//! shows (see [`protocol::pdf`] for the methods).
//!
//! `open` reads the document from dbd as the app that asked (`"as"`), so dbd
//! decides whether it may, and gets the PDF's bytes as a descriptor. A thread of
//! its own then drives a sandboxed [`worker`] for it, which reads the bytes and
//! draws pages; pdfd itself never parses a PDF. A page attached at a size is drawn
//! once and kept in the [`cache`], so scrolling back to it, or showing it again at
//! a size it had, costs nothing; the pages wanted most recently are drawn first,
//! and once the reader has stayed put a moment, the next ones the reader will come to ([`ahead`]).
//!
//! Each page's surface has one shared-memory buffer ([`surface`]). The compositor
//! copies a frame out and hands the buffer back; a frame drawn meanwhile waits.

pub mod ahead;
pub mod budget;
pub mod cache;
pub mod malloc;
pub mod shm;
pub mod surface;
pub mod worker;

use std::collections::{HashMap, HashSet};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bus_client::{CallError, Client, Incoming};
use protocol::bus::code as bus_code;
use protocol::bus::valid_app_id;
use protocol::db::{self, Doc};
use protocol::pdf::{
    self, DocEvent, MAX_DOCUMENTS, MAX_SURFACES, OpenDocParams, PageSizes, TextParams, code,
};
use protocol::surface::{self as wire, AttachParams, InputParams, ReleaseParams};
use protocol::{BusError, Sender};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use bus_client::service::{error, parse};
use cache::{Cache, Key};
use surface::{Surface, checked};
use worker::{Done, Job, Jobs, OpenFailure, Worker};

/// What pdfd needs to know.
#[derive(Debug, Clone)]
pub struct Config {
    /// The `pdf-worker` program.
    pub worker: PathBuf,
    /// How many bytes of drawn pages to keep, for every document together.
    pub cache_bytes: usize,
    /// The address space each worker may use, in bytes.
    pub worker_memory: u64,
    /// How many bytes of shared memory the attached pages' buffers may take, for
    /// every document together.
    pub buffer_bytes: u64,
    /// How long a page may be on screen with nothing in it before it's said to be slow.
    pub slow_after: Duration,
    /// How long a file's drawn pages are kept once no document showing it is open.
    pub keep: Duration,
}

impl Config {
    /// The device's settings, running `worker`.
    pub fn new(worker: PathBuf) -> Config {
        Config {
            worker,
            cache_bytes: CACHE_BYTES,
            worker_memory: worker::WORKER_MEMORY,
            buffer_bytes: budget::buffer_bytes(),
            slow_after: SLOW_AFTER,
            keep: KEEP,
        }
    }
}

/// The cache's size unless told otherwise: three A4 pages 1920 pixels wide.
pub const CACHE_BYTES: usize = 64 * 1024 * 1024;
/// [`Config::keep`] unless told otherwise: long enough to open a document again
/// after closing it, not so long that the memory is missed.
pub const KEEP: Duration = Duration::from_secs(120);
/// No page is drawn ahead in a document whose last took longer than this: one that's
/// asked for meanwhile would have to wait for it.
pub const TOO_SLOW_AHEAD: Duration = Duration::from_secs(1);

/// [`Config::slow_after`] unless told otherwise: most pages are drawn sooner, and a
/// sign that flashes by is worse than none.
pub const SLOW_AFTER: Duration = Duration::from_millis(300);

/// Who a request is from: `app:ID`, `conn:N` or `service:NAME`. A system service
/// acting for an app (the compositor) says so with `"as"`, an app's id or
/// `conn:N` (an app run with `app-host --bundle` is a tool's connection).
pub fn caller(from: Option<&Sender>, params: &mut Value) -> Result<String, BusError> {
    let on_behalf = params.as_object_mut().and_then(|p| p.remove("as"));
    match (from, on_behalf) {
        (Some(Sender::App { app, .. }), None) => Ok(format!("app:{app}")),
        (Some(Sender::App { .. }), Some(_)) => {
            Err(error(bus_code::PERMISSION_DENIED, "apps can't act for other apps"))
        }
        (_, Some(Value::String(app))) if valid_app_id(&app) => Ok(format!("app:{app}")),
        (_, Some(Value::String(conn)))
            if conn.strip_prefix("conn:").is_some_and(|n| n.parse::<u64>().is_ok()) =>
        {
            Ok(conn)
        }
        (_, Some(_)) => Err(error(bus_code::BAD_REQUEST, "`as` takes an app id")),
        (Some(Sender::Service(name)), None) => Ok(format!("service:{name}")),
        (Some(Sender::Conn(n)), None) => Ok(format!("conn:{n}")),
        (None, None) => Err(error(bus_code::BAD_REQUEST, "requests need a sender")),
    }
}

/// What the request loop hears besides requests.
enum Event {
    /// dbd answered for the `open` request `req`.
    Fetched { req: u64, result: Result<Fetched, BusError> },
    /// A document's thread said something.
    Doc { session: String, done: Done },
    /// The page attached by request `req` has had [`Config::slow_after`] to be drawn.
    Waited { session: String, page: u32, req: u64 },
    /// It's [`Config::keep`] since the last document showing `file` closed, at `closed`.
    Kept { file: String, closed: Instant },
}

/// An open document (or one opening).
struct Document {
    /// Who opened it (`app:ID` or `conn:N`): only they may show it.
    owner: String,
    /// The `open` request, whose stream its events go out on.
    open: u64,
    /// What its pages are cached as: its file's hash.
    file: String,
    /// How many pages it has: 0 until its worker has opened it.
    pages: u32,
    /// How big they are.
    sizes: Vec<PageSizes>,
    /// The page attached last.
    newest: u32,
    /// Whether the reader is turning pages, not zooming: that a page has been attached
    /// since one was resized. While they zoom, pages drawn ahead would be at a size
    /// they're leaving, and push the sizes they may go back to out of the cache.
    turning: bool,
    /// Pages that couldn't be drawn: not to try ahead.
    failed: HashSet<u32>,
    /// How long the last page took to draw.
    took: Duration,
    jobs: Arc<Jobs>,
    /// Its pages that are attached, by page (from 1).
    surfaces: HashMap<u32, Surface>,
    /// `text` requests waiting for a page's (from 1) text.
    texts: HashMap<u32, Vec<u64>>,
}

struct Pdfd {
    bus: Client,
    config: Config,
    docs: HashMap<String, Document>,
    /// `open` requests waiting on dbd: who asked.
    fetching: HashMap<u64, String>,
    cache: Cache,
    /// Files with pages in the cache and no document open: when the last closed.
    closed: HashMap<String, Instant>,
    next: u64,
    events: mpsc::UnboundedSender<Event>,
}

/// Serve `pdf` on `bus` (which has claimed it) until the bus closes.
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let (events, mut heard) = mpsc::unbounded_channel();
    let mut p = Pdfd {
        bus,
        cache: Cache::new(config.cache_bytes),
        closed: HashMap::new(),
        config,
        docs: HashMap::new(),
        fetching: HashMap::new(),
        next: 1,
        events,
    };
    loop {
        tokio::select! {
            incoming = requests.next() => match incoming {
                Some(Incoming::Request { id, from, method, mut params, .. }) => {
                    match caller(from.as_ref(), &mut params) {
                        Ok(who) => p.request(id, &who, &method, params).await,
                        Err(e) => p.respond(id, Err(e)).await,
                    }
                }
                Some(Incoming::Cancel { id }) => p.cancel(id).await,
                None => break,
            },
            Some(event) = heard.recv() => p.event(event).await,
        }
    }
    for doc in p.docs.values() {
        doc.jobs.close();
    }
    Ok(())
}

impl Pdfd {
    async fn respond(&self, id: u64, result: Result<Value, BusError>) {
        let _ = self.bus.respond(id, result).await;
    }

    async fn part(&self, id: u64, data: Value, fds: Vec<OwnedFd>) {
        let _ = self.bus.stream_with(id, data, fds).await;
    }

    /// Tell the app that made `open` request `open` about its document.
    async fn tell(&self, open: u64, event: DocEvent) {
        self.part(open, serde_json::to_value(event).expect("serializes"), Vec::new()).await;
    }

    async fn request(&mut self, id: u64, who: &str, method: &str, params: Value) {
        let result = match method {
            pdf::method::OPEN => match self.open(id, who, params) {
                // Answered with parts until the document closes.
                Ok(()) => return,
                Err(e) => Err(e),
            },
            wire::method::ATTACH => match self.attach(id, who, params).await {
                Ok(()) => return,
                Err(e) => Err(e),
            },
            pdf::method::TEXT => match self.text(id, who, params) {
                // Answered once the worker has read the page.
                Ok(()) => return,
                Err(e) => Err(e),
            },
            wire::method::RESIZE => self.resize(who, params).await,
            wire::method::RELEASE => self.release(who, params).await,
            // Nothing on a page responds to input yet (links will).
            wire::method::INPUT => {
                parse::<InputParams>(params).and_then(|p| self.page(who, &p.id).map(|_| Value::Null))
            }
            // Pages are drawn only when asked for: nothing to stop while hidden.
            wire::method::VISIBLE => Ok(Value::Null),
            other => Err(error(bus_code::BAD_REQUEST, format!("pdf has no method {other:?}"))),
        };
        self.respond(id, result).await;
    }

    fn open(&mut self, req: u64, who: &str, params: Value) -> Result<(), BusError> {
        let p: OpenDocParams = parse(params)?;
        // Apps, and tools (osctl; an app run with `app-host --bundle`): a service
        // has no window to show a page in.
        if !(who.starts_with("app:") || who.starts_with("conn:")) {
            return Err(error(bus_code::PERMISSION_DENIED, "documents are opened by apps"));
        }
        if self.docs.len() + self.fetching.len() >= MAX_DOCUMENTS {
            return Err(error(
                bus_code::LIMIT_EXCEEDED,
                format!("{MAX_DOCUMENTS} documents are open already"),
            ));
        }
        self.fetching.insert(req, who.to_owned());
        let (bus, events, who) = (self.bus.clone(), self.events.clone(), who.to_owned());
        tokio::spawn(async move {
            let result = fetch(&bus, &who, &p.doc, &["Document"]).await;
            let _ = events.send(Event::Fetched { req, result });
        });
        Ok(())
    }

    /// `text` request `req`: read the page's text, answering when it's read.
    fn text(&mut self, req: u64, who: &str, params: Value) -> Result<(), BusError> {
        let p: TextParams = parse(params)?;
        let (doc, page) = self.page(who, &pdf::surface_id(&p.id, p.page))?;
        let waiting = doc.texts.entry(page).or_default();
        waiting.push(req);
        if waiting.len() == 1 {
            doc.jobs.want_text(page);
        }
        Ok(())
    }

    async fn event(&mut self, event: Event) {
        match event {
            Event::Fetched { req, result } => {
                // Gone if the app gave up meanwhile.
                let Some(who) = self.fetching.remove(&req) else { return };
                match result {
                    Ok(fetched) => self.start(req, who, fetched),
                    Err(e) => self.respond(req, Err(e)).await,
                }
            }
            Event::Doc { session, done } => self.done(&session, done).await,
            Event::Kept { file, closed } => {
                // Not if it has been opened, or closed again, since.
                if self.closed.get(&file) == Some(&closed) {
                    self.closed.remove(&file);
                    self.cache.forget(&file);
                }
            }
            Event::Waited { session, page, req } => self.waited(&session, page, req).await,
        }
    }

    /// The page attached by request `req` has had [`Config::slow_after`]: say it's
    /// slow, unless it's been drawn, or attached again, meanwhile.
    async fn waited(&mut self, session: &str, page: u32, req: u64) {
        let Some(doc) = self.docs.get_mut(session) else { return };
        if doc.surfaces.get_mut(&page).is_some_and(|s| s.req == req && s.slow()) {
            let open = doc.open;
            self.tell(open, DocEvent::Slow { page }).await;
        }
    }

    /// Start the thread for the document `fetched`, for `open` request `req`.
    fn start(&mut self, req: u64, owner: String, fetched: Fetched) {
        let Fetched { blob, hash, .. } = fetched;
        let session = self.next.to_string();
        // With no hash, its pages are its own.
        let file = hash.unwrap_or_else(|| format!("session {session}"));
        self.next += 1;
        let jobs = Arc::new(Jobs::default());
        let worker = Worker::new(self.config.worker.clone(), blob, self.config.worker_memory);
        let (thread_jobs, events, id) = (jobs.clone(), self.events.clone(), session.clone());
        let spawned = std::thread::Builder::new().name(format!("pdf-{session}")).spawn(move || {
            worker::run(worker, &thread_jobs, |done| {
                let _ = events.send(Event::Doc { session: id.clone(), done });
            });
        });
        if let Err(e) = spawned {
            log::error!("pdfd: no thread for a document: {e}");
            let bus = self.bus.clone();
            tokio::spawn(async move {
                let _ = bus.respond(req, Err(error(code::UNREADABLE, "pdfd is out of threads"))).await;
            });
            return;
        }
        log::info!("pdfd: document {session} opening for {owner}");
        self.closed.remove(&file);
        self.docs.insert(
            session,
            Document {
                owner,
                open: req,
                file,
                pages: 0,
                sizes: Vec::new(),
                newest: 1,
                turning: false,
                failed: HashSet::new(),
                took: Duration::ZERO,
                jobs,
                surfaces: HashMap::new(),
                texts: HashMap::new(),
            },
        );
    }

    async fn done(&mut self, session: &str, done: Done) {
        let Some(doc) = self.docs.get_mut(session) else { return };
        match done {
            Done::Opened(Ok(opened)) => {
                doc.pages = opened.pages;
                doc.sizes = opened.sizes.clone();
                let part =
                    DocEvent::Opened { id: session.to_owned(), pages: opened.pages, sizes: opened.sizes };
                let open = doc.open;
                self.part(open, serde_json::to_value(part).expect("serializes"), Vec::new()).await;
            }
            Done::Opened(Err(why)) => {
                let open = doc.open;
                self.close(session);
                let e = match why {
                    OpenFailure::Locked => error(code::LOCKED, "the PDF needs a password"),
                    OpenFailure::Unreadable(why) => error(code::UNREADABLE, why),
                };
                self.respond(open, Err(e)).await;
            }
            Done::Rendered { job, result: Ok(frame), took } => {
                let frame = Arc::new(frame);
                doc.took = took;
                let key =
                    Key { file: doc.file.clone(), page: job.page, width: job.width, height: job.height };
                self.cache.put(key, frame.clone());
                let open = doc.open;
                if let Some(s) = doc.surfaces.get_mut(&job.page) {
                    match s.show(frame) {
                        Ok(Some(part)) => {
                            let (req, was_slow) = (s.req, s.settle());
                            self.part(req, part, Vec::new()).await;
                            if was_slow {
                                self.tell(open, DocEvent::Drawn { page: job.page }).await;
                            }
                        }
                        Ok(None) => {}
                        Err(e) => log::warn!("pdfd: page {} of {session}: {e}", job.page),
                    }
                }
                self.draw_ahead(session);
            }
            Done::Rendered { job, result: Err(reason), .. } => {
                log::warn!("pdfd: page {} of document {session} failed: {reason}", job.page);
                let open = doc.open;
                doc.failed.insert(job.page);
                // Drawn ahead, and not on screen: the app hears if it's scrolled to.
                let Some(s) = doc.surfaces.get_mut(&job.page) else { return };
                s.settle();
                self.tell(open, DocEvent::Failed { page: job.page, reason }).await;
            }
            Done::Text { page, result } => {
                let result = match result {
                    Ok(text) => Ok(serde_json::to_value(text).expect("serializes")),
                    Err(why) => Err(error(code::UNREADABLE, why)),
                };
                for req in doc.texts.remove(&page).unwrap_or_default() {
                    self.respond(req, result.clone()).await;
                }
            }
            Done::Crashed(reason) => {
                log::warn!("pdfd: document {session} closed: {reason}");
                let open = doc.open;
                self.part(
                    open,
                    serde_json::to_value(DocEvent::Crashed { reason }).expect("serializes"),
                    Vec::new(),
                )
                .await;
                for req in self.close(session) {
                    self.respond(req, Ok(Value::Null)).await;
                }
                self.respond(open, Ok(Value::Null)).await;
            }
        }
    }

    /// The document and page (from 1) surface `id` names, if they're `who`'s.
    fn page(&mut self, who: &str, id: &str) -> Result<(&mut Document, u32), BusError> {
        let (session, page) = pdf::parse_surface_id(id)
            .ok_or_else(|| error(bus_code::BAD_REQUEST, format!("no page {id:?}")))?;
        match self.docs.get_mut(session) {
            Some(d) if d.owner != who => Err(error(bus_code::PERMISSION_DENIED, "that document isn't yours")),
            Some(d) if page <= d.pages => Ok((d, page)),
            Some(d) if d.pages == 0 => Err(error(bus_code::BAD_REQUEST, "that document is still opening")),
            _ => Err(error(bus_code::BAD_REQUEST, format!("no page {id:?}"))),
        }
    }

    async fn attach(&mut self, req: u64, who: &str, params: Value) -> Result<(), BusError> {
        let p: AttachParams = parse(params)?;
        let (w, h) = checked(p.width, p.height).map_err(|e| error(bus_code::BAD_REQUEST, e))?;
        self.room_for(who, &p.id, w, h)?;
        let (doc, page) = self.page(who, &p.id)?;
        if !doc.surfaces.contains_key(&page) && doc.surfaces.len() >= MAX_SURFACES {
            return Err(error(
                bus_code::LIMIT_EXCEEDED,
                format!("{MAX_SURFACES} pages of this document are attached already"),
            ));
        }
        let (s, part, fd) =
            Surface::new(req, w, h).map_err(|e| error("unavailable", format!("no shared memory: {e}")))?;
        // A page is shown in one place: a new attachment ends the old.
        let old = doc.surfaces.insert(page, s).map(|mut s| (s.req, s.settle()));
        let open = doc.open;
        doc.newest = page;
        doc.turning = true;
        let session = pdf::parse_surface_id(&p.id).expect("checked").0.to_owned();
        if let Some((old, was_slow)) = old {
            self.respond(old, Ok(Value::Null)).await;
            if was_slow {
                self.tell(open, DocEvent::Drawn { page }).await;
            }
        }
        self.part(req, part, vec![fd]).await;
        self.want(&session, page).await;
        let (events, slow_after) = (self.events.clone(), self.config.slow_after);
        if slow_after.is_zero() {
            // Now, not from a task of its own: on a busy machine the page could be
            // drawn before that ran, and never be said to be slow.
            self.waited(&session, page, req).await;
            return Ok(());
        }
        tokio::spawn(async move {
            tokio::time::sleep(slow_after).await;
            let _ = events.send(Event::Waited { session, page, req });
        });
        Ok(())
    }

    async fn resize(&mut self, who: &str, params: Value) -> Result<Value, BusError> {
        let p: AttachParams = parse(params)?;
        let (w, h) = checked(p.width, p.height).map_err(|e| error(bus_code::BAD_REQUEST, e))?;
        self.room_for(who, &p.id, w, h)?;
        let (doc, page) = self.page(who, &p.id)?;
        let s = doc
            .surfaces
            .get_mut(&page)
            .ok_or_else(|| error(bus_code::BAD_REQUEST, "that page isn't attached"))?;
        if (s.width, s.height) == (w, h) {
            return Ok(Value::Null);
        }
        let (part, fd) =
            s.resize(w, h).map_err(|e| error("unavailable", format!("no shared memory: {e}")))?;
        let req = s.req;
        doc.turning = false;
        let session = pdf::parse_surface_id(&p.id).expect("checked").0.to_owned();
        self.part(req, part, vec![fd]).await;
        self.want(&session, page).await;
        Ok(Value::Null)
    }

    /// Whether surface `id` may have a `width` × `height` buffer, instead of the
    /// one it has (if any), within [`Config::buffer_bytes`].
    fn room_for(&mut self, who: &str, id: &str, width: u32, height: u32) -> Result<(), BusError> {
        let bytes = |s: &Surface| u64::from(s.width) * u64::from(s.height) * 4;
        let in_use: u64 = self.docs.values().flat_map(|d| d.surfaces.values()).map(bytes).sum();
        let limit = self.config.buffer_bytes;
        let (doc, page) = self.page(who, id)?;
        let freed = doc.surfaces.get(&page).map_or(0, bytes);
        if in_use - freed + u64::from(width) * u64::from(height) * 4 > limit {
            return Err(error(
                bus_code::LIMIT_EXCEEDED,
                format!(
                    "the pages shown already take most of the {} MB pdfd has for them",
                    limit / (1024 * 1024)
                ),
            ));
        }
        Ok(())
    }

    async fn release(&mut self, who: &str, params: Value) -> Result<Value, BusError> {
        let p: ReleaseParams = parse(params)?;
        let (doc, page) = self.page(who, &p.id)?;
        if let Some(s) = doc.surfaces.get_mut(&page)
            && let Ok(Some(part)) = s.release(p.buffer, p.seq)
        {
            let req = s.req;
            self.part(req, part, Vec::new()).await;
        }
        Ok(Value::Null)
    }

    /// Show page `page` of `session` at its surface's size: from the cache if it's
    /// been drawn at that size, else drawn as soon as the worker can.
    async fn want(&mut self, session: &str, page: u32) {
        let Some(doc) = self.docs.get_mut(session) else { return };
        let Some(s) = doc.surfaces.get_mut(&page) else { return };
        let key = Key { file: doc.file.clone(), page, width: s.width, height: s.height };
        let open = doc.open;
        match self.cache.get(&key) {
            Some(frame) => {
                doc.jobs.moved();
                if let Ok(Some(part)) = s.show(frame) {
                    let (req, was_slow) = (s.req, s.settle());
                    self.part(req, part, Vec::new()).await;
                    // Resized, before it was drawn, to a size it had been drawn at.
                    if was_slow {
                        self.tell(open, DocEvent::Drawn { page }).await;
                    }
                }
                self.draw_ahead(session);
            }
            None => doc.jobs.want(Job { page, width: s.width, height: s.height }),
        }
    }

    /// Have the pages of `session` that the reader will come to next drawn once
    /// there's nothing else to do.
    fn draw_ahead(&self, session: &str) {
        let Some(doc) = self.docs.get(session) else { return };
        if !doc.turning || doc.took > TOO_SLOW_AHEAD {
            return;
        }
        let attached: Vec<Job> =
            doc.surfaces.iter().map(|(&page, s)| Job { page, width: s.width, height: s.height }).collect();
        let same_size = |a, b| worker::page_size(&doc.sizes, a) == worker::page_size(&doc.sizes, b);
        // Half the cache, so they don't push out each other or the pages just drawn.
        let mut jobs = ahead::next(&attached, doc.newest, doc.pages, self.config.cache_bytes / 2, same_size);
        jobs.retain(|j| {
            let key = Key { file: doc.file.clone(), page: j.page, width: j.width, height: j.height };
            !doc.failed.contains(&j.page) && !self.cache.has(&key)
        });
        doc.jobs.draw_ahead(jobs);
    }

    /// Request `id` ended: an `open` closes its document, an `attach` its page.
    async fn cancel(&mut self, id: u64) {
        if self.fetching.remove(&id).is_some() {
            return;
        }
        if let Some(session) = self.docs.iter().find(|(_, d)| d.open == id).map(|(k, _)| k.clone()) {
            for req in self.close(&session) {
                self.respond(req, Ok(Value::Null)).await;
            }
            return;
        }
        for doc in self.docs.values_mut() {
            for waiting in doc.texts.values_mut() {
                waiting.retain(|&r| r != id);
            }
            if let Some(page) = doc.surfaces.iter().find(|(_, s)| s.req == id).map(|(p, _)| *p) {
                let was_slow = doc.surfaces.remove(&page).is_some_and(|mut s| s.settle());
                doc.jobs.drop_page(page);
                if was_slow {
                    let open = doc.open;
                    self.tell(open, DocEvent::Drawn { page }).await;
                }
                return;
            }
        }
    }

    /// Close `session`: its thread stops, and its pages are forgotten in a while
    /// ([`Config::keep`]) unless another document shows the same file. The
    /// attachments that were open, to end.
    fn close(&mut self, session: &str) -> Vec<u64> {
        let Some(doc) = self.docs.remove(session) else { return Vec::new() };
        doc.jobs.close();
        if !self.docs.values().any(|d| d.file == doc.file) {
            let (events, keep) = (self.events.clone(), self.config.keep);
            let (file, closed) = (doc.file.clone(), Instant::now());
            self.closed.insert(file.clone(), closed);
            tokio::spawn(async move {
                tokio::time::sleep(keep).await;
                let _ = events.send(Event::Kept { file, closed });
            });
        }
        log::info!("pdfd: document {session} closed");
        doc.surfaces.values().map(|s| s.req).chain(doc.texts.values().flatten().copied()).collect()
    }
}

/// A document read from dbd.
pub struct Fetched {
    /// Its file's bytes.
    pub blob: OwnedFd,
    /// The hash db knows those bytes by, if they're from there.
    pub hash: Option<String>,
    /// What it's called, if it says.
    pub title: Option<String>,
    /// How many pages it has, if that's known: one, for a picture.
    pub pages: Option<u32>,
    /// It's a picture, not a PDF.
    pub picture: bool,
}

/// Read document `doc`, which is one of `types` (`Document`, `Image`), from dbd as `who`
/// (`app:ID`, or anything else for the connection's own rights), and its file's bytes: a
/// descriptor.
pub async fn fetch(bus: &Client, who: &str, doc: &str, types: &[&str]) -> Result<Fetched, BusError> {
    let with_as = |mut params: Value| {
        if let Some(app) = who.strip_prefix("app:") {
            params["as"] = json!(app);
        }
        params
    };
    let from_db = |e: CallError| match e {
        CallError::Bus(e) => e,
        CallError::Disconnected => error(bus_code::SERVICE_GONE, "pdfd lost the bus"),
    };
    let found =
        bus.request(db::SERVICE, db::method::GET, with_as(json!({"id": doc}))).await.map_err(from_db)?;
    let found: Doc = serde_json::from_value(found).map_err(|e| error(code::UNREADABLE, e.to_string()))?;
    if !types.contains(&found.doc_type.as_str()) {
        let wanted = types.join(" or ");
        return Err(error(bus_code::BAD_REQUEST, format!("{doc} is a {}, not a {wanted}", found.doc_type)));
    }
    // A picture printed is the one shown: a WebP's or GIF's display copy.
    let shown = (found.doc_type == "Image" && found.data.get("display").is_some()).then_some("display");
    let hash = found
        .data
        .get(shown.unwrap_or("blob"))
        .and_then(|b| b.get("$blob"))
        .and_then(Value::as_str)
        .ok_or_else(|| error(code::UNREADABLE, "it has no blob"))?
        .to_owned();
    let mut reply = bus
        .request_with(db::SERVICE, db::method::GET_BLOB, with_as(json!({"hash": hash})), Vec::new(), None)
        .await
        .map_err(from_db)?;
    let blob = reply.fds.pop().ok_or_else(|| error(code::UNREADABLE, "dbd sent no blob"))?;
    let text =
        |of: Option<&Value>| of.and_then(Value::as_str).filter(|t| !t.trim().is_empty()).map(str::to_owned);
    let picture = found.doc_type == "Image";
    let (title, pages) = if picture {
        let path = text(found.data.get("source").and_then(|s| s.get("path")));
        let name = path.map(|p| p.rsplit('/').next().unwrap_or(&p).to_owned());
        (text(found.data.get("caption")).or(name), Some(1))
    } else {
        let pages = found.data.get("pages").and_then(Value::as_u64);
        (text(found.data.get("title")), pages.and_then(|n| u32::try_from(n).ok()))
    };
    Ok(Fetched { blob, hash: Some(hash), title, pages, picture })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_service_may_act_for_an_app() {
        let app = Sender::App { app: "org.moxon-os.reader".into(), conn: 4 };
        assert_eq!(caller(Some(&app), &mut json!({"id": "1"})).unwrap(), "app:org.moxon-os.reader");
        assert!(caller(Some(&app), &mut json!({"as": "org.other"})).is_err());
        let compositor = Sender::Service("compositor".into());
        let mut params = json!({"id": "1/2", "as": "org.moxon-os.reader"});
        assert_eq!(caller(Some(&compositor), &mut params).unwrap(), "app:org.moxon-os.reader");
        assert_eq!(params, json!({"id": "1/2"}), "`as` is taken out");
        assert_eq!(caller(Some(&compositor), &mut json!({"as": "conn:12"})).unwrap(), "conn:12");
        assert!(caller(Some(&compositor), &mut json!({"as": "not an id!"})).is_err());
        assert_eq!(caller(Some(&Sender::Conn(3)), &mut json!({})).unwrap(), "conn:3");
    }
}
