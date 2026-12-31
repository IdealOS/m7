//! The native side of a running app, whatever engine runs its code: timers, bus
//! requests and streams, blobs and pages.
//!
//! An app names each thing it starts with an id of its own, and hears of it by that
//! id: every answer is an [`Event`], which the loop ([`crate::runtime`]) hands to the
//! engine. So an engine only has to pass calls in and events out, as numbers and
//! JSON strings.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::rc::Rc;
use std::time::{Duration, Instant};

use bus_client::Client;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::sound::{self, Samples};
use crate::surface::{self, Frame, Next};
use crate::workers::Answer;

/// Something for the app: what became of the timer, request or stream it calls `id`.
pub(crate) struct Event {
    pub id: u64,
    /// `timer`; `ok` or `err`, a request's or a job's answer; `part`, `end` or `err`, a stream's.
    pub kind: &'static str,
    /// JSON, or empty.
    pub data: String,
}

/// What an app can do, and what it's waiting for. Clones are the same host.
#[derive(Clone)]
pub(crate) struct Host(Rc<RefCell<State>>);

struct State {
    bus: Client,
    events: mpsc::UnboundedSender<Event>,
    /// Due time and id of each pending timer.
    timers: BTreeSet<(Instant, u64)>,
    timer_due: HashMap<u64, Instant>,
    /// Requests and streams in flight, by the app's id.
    tasks: HashMap<u64, JoinHandle<()>>,
    /// The surfaces among those: each one's next frame.
    surfaces: HashMap<u64, Next>,
    /// The sounds among them: what each has yet to play.
    sounds: HashMap<u64, Samples>,
    /// What the jobs that have just finished came to.
    outputs: HashMap<u64, Vec<u8>>,
    exit: Option<i32>,
}

/// What the app calls.
impl Host {
    /// A host on `bus`, and the queue its events arrive in.
    pub fn new(bus: Client) -> (Host, mpsc::UnboundedReceiver<Event>) {
        let (events, queue) = mpsc::unbounded_channel();
        let state = State {
            bus,
            events,
            timers: BTreeSet::new(),
            timer_due: HashMap::new(),
            tasks: HashMap::new(),
            surfaces: HashMap::new(),
            sounds: HashMap::new(),
            outputs: HashMap::new(),
            exit: None,
        };
        (Host(Rc::new(RefCell::new(state))), queue)
    }

    pub fn log(level: &str, message: &str) {
        match level {
            "error" => log::error!("{message}"),
            "warn" => log::warn!("{message}"),
            "debug" => log::debug!("{message}"),
            _ => log::info!("{message}"),
        }
    }

    pub fn set_timer(&self, id: u64, ms: f64) {
        let mut h = self.0.borrow_mut();
        let due = Instant::now() + Duration::from_secs_f64(ms.clamp(0.0, 1e9) / 1000.0);
        if let Some(old) = h.timer_due.insert(id, due) {
            h.timers.remove(&(old, id));
        }
        h.timers.insert((due, id));
    }

    pub fn clear_timer(&self, id: u64) {
        let mut h = self.0.borrow_mut();
        if let Some(due) = h.timer_due.remove(&id) {
            h.timers.remove(&(due, id));
        }
    }

    /// Ask service `to`. A `timeout` in milliseconds overrides the broker's default
    /// (a permission request waits for the user).
    pub fn request(&self, id: u64, to: String, method: String, params: String, timeout: Option<f64>) {
        let timeout =
            timeout.filter(|ms| ms.is_finite() && *ms > 0.0).map(|ms| Duration::from_millis(ms as u64));
        self.answer(id, |bus| async move {
            let params: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
            let answer = match timeout {
                Some(t) => bus.request_timeout(&to, &method, params, t).await,
                None => bus.request(&to, &method, params).await,
            };
            answer.map(|v| v.to_string()).map_err(|e| error_json(&e))
        });
    }

    /// Store `bytes` as a blob in db; the answer is its hash. `None` is refused: the
    /// app's bytes didn't decode, or were more than [`MAX_STORED`].
    pub fn store_blob(&self, id: u64, bytes: impl FnOnce() -> Option<Vec<u8>> + 'static) {
        self.answer(id, |bus| async move {
            let stored = match bytes() {
                Some(bytes) => bus_client::service::put_blob(&bus, bytes).await,
                None => Err("not base64, or too big to store".into()),
            };
            stored
                .map(|hash| json!(hash).to_string())
                .map_err(|message| json!({"code": "bad_request", "message": message}).to_string())
        });
    }

    pub fn stream(&self, id: u64, to: String, method: String, params: String) {
        self.spawn(id, |bus, events| async move {
            let params: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
            let mut stream = match bus.request_stream(&to, &method, params).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = events.send(Event { id, kind: "err", data: error_json(&e) });
                    return;
                }
            };
            loop {
                let event = match stream.next().await {
                    Some(Ok(part)) => Event { id, kind: "part", data: part.to_string() },
                    Some(Err(e)) => Event { id, kind: "err", data: error_json(&e) },
                    // The service's answer goes with the end.
                    None => Event {
                        id,
                        kind: "end",
                        data: stream.result().map(|r| r.to_string()).unwrap_or_default(),
                    },
                };
                let last = event.kind != "part";
                let _ = events.send(event);
                if last {
                    break;
                }
            }
        });
    }

    /// Blob `hash` (an HTML file of the app's, such as a help page), read as the app
    /// and normalized into a simple HTML tree for an `html` node.
    pub fn html_page(&self, id: u64, hash: String) {
        self.answer(id, |bus| async move { html_page(&bus, &hash).await });
    }

    /// HTML the app made (the Editor's Markdown preview), normalized into a
    /// first-party simple HTML tree, as `html_page` does an HTML file.
    pub fn html_string(&self, id: u64, html: String) {
        self.answer(id, |_| html_string(html));
    }

    /// Offer the compositor surface `name`, drawn with [`Host::draw`]: a stream
    /// whose parts are [`protocol::surface::SurfaceEvent`]s, and `{"kind": "drawn"}`
    /// when it's ready for another frame.
    pub fn surface(&self, id: u64, name: String) {
        let next = Next::default();
        self.0.borrow_mut().surfaces.insert(id, next.clone());
        self.spawn(id, |bus, events| async move {
            let tell = |data| {
                let _ = events.send(Event { id, kind: "part", data });
            };
            let event = match surface::offer(bus, name, next, tell).await {
                Some(e) => Event { id, kind: "err", data: error_json(&e) },
                None => Event { id, kind: "end", data: String::new() },
            };
            let _ = events.send(event);
        });
    }

    /// Show `rgba`, a `width` × `height` picture, on surface `id`. A mistake is logged.
    pub fn draw(&self, id: u64, width: u32, height: u32, rgba: Vec<u8>) {
        match (Frame::new(width, height, rgba), self.0.borrow().surfaces.get(&id)) {
            (Ok(frame), Some(next)) => next.put(frame),
            (Err(e), _) => log::error!("draw: {e}"),
            (_, None) => log::warn!("draw: {id} isn't a surface"),
        }
    }

    /// Play sound the app makes, handed over with [`Host::play`]: a stream whose parts
    /// are `{"kind": "more", "rate", "frames"}`, when it's time for some.
    pub fn sound(&self, id: u64) {
        let samples = Samples::default();
        self.0.borrow_mut().sounds.insert(id, samples.clone());
        self.spawn(id, |bus, events| async move {
            let tell = |data| {
                let _ = events.send(Event { id, kind: "part", data });
            };
            let event = match sound::play(bus, samples, tell).await {
                Some(e) => Event { id, kind: "err", data: error_json(&e) },
                None => Event { id, kind: "end", data: String::new() },
            };
            let _ = events.send(event);
        });
    }

    /// Play `samples`, stereo, on sound `id`. A mistake is logged.
    pub fn play(&self, id: u64, samples: &[f32]) {
        match self.0.borrow().sounds.get(&id).map(|s| s.put(samples)) {
            Some(Ok(())) => {}
            Some(Err(e)) => log::error!("play: {e}"),
            None => log::warn!("play: {id} isn't a sound"),
        }
    }

    /// Tell the app when job `id`, which a worker has, is `done`.
    pub fn job(&self, id: u64, done: oneshot::Receiver<Answer>) {
        let host = self.clone();
        self.answer(id, |_| async move {
            match done.await.unwrap_or_else(|_| Err("the worker stopped".into())) {
                Ok(output) => {
                    host.0.borrow_mut().outputs.insert(id, output);
                    Ok(String::new())
                }
                Err(message) => Err(json!({"code": "crashed", "message": message}).to_string()),
            }
        });
    }

    /// Take what job `id`, which has just finished, came to.
    pub fn output(&self, id: u64) -> Option<Vec<u8>> {
        self.0.borrow_mut().outputs.remove(&id)
    }

    /// Stop request, stream or job `id`.
    pub fn cancel(&self, id: u64) {
        // Aborting drops the request or stream, which tells the broker.
        let mut h = self.0.borrow_mut();
        h.surfaces.remove(&id);
        h.sounds.remove(&id);
        h.outputs.remove(&id);
        if let Some(task) = h.tasks.remove(&id) {
            task.abort();
        }
    }

    pub fn exit(&self, code: i32) {
        self.0.borrow_mut().exit = Some(code);
    }

    /// Run `work` as task `id`; its result, JSON either way, is the task's one event.
    fn answer<F>(&self, id: u64, work: impl FnOnce(Client) -> F)
    where
        F: Future<Output = Result<String, String>> + 'static,
    {
        self.spawn(id, |bus, events| {
            let work = work(bus);
            async move {
                let event = match work.await {
                    Ok(data) => Event { id, kind: "ok", data },
                    Err(data) => Event { id, kind: "err", data },
                };
                let _ = events.send(event);
            }
        });
    }

    fn spawn<F>(&self, id: u64, work: impl FnOnce(Client, mpsc::UnboundedSender<Event>) -> F)
    where
        F: Future<Output = ()> + 'static,
    {
        let mut h = self.0.borrow_mut();
        let task = tokio::task::spawn_local(work(h.bus.clone(), h.events.clone()));
        h.tasks.insert(id, task);
    }
}

/// What the loop asks.
impl Host {
    /// The code the app asked to exit with.
    pub fn exit_code(&self) -> Option<i32> {
        self.0.borrow().exit
    }

    /// Nothing is pending: no timers, requests, streams or jobs.
    pub fn is_idle(&self) -> bool {
        let h = self.0.borrow();
        h.timers.is_empty() && h.tasks.is_empty()
    }

    /// When the next timer is due.
    pub fn next_timer(&self) -> Option<Instant> {
        self.0.borrow().timers.first().map(|(t, _)| *t)
    }

    /// Add every timer that's due to `ready`, and forget those timers and the
    /// requests and streams that `ready` finishes.
    pub fn settle(&self, ready: &mut Vec<Event>) {
        let mut h = self.0.borrow_mut();
        let now = Instant::now();
        while let Some(&(t, id)) = h.timers.first()
            && t <= now
        {
            h.timers.remove(&(t, id));
            h.timer_due.remove(&id);
            ready.push(Event { id, kind: "timer", data: String::new() });
        }
        for event in ready {
            if matches!(event.kind, "ok" | "err" | "end") {
                h.tasks.remove(&event.id);
                h.surfaces.remove(&event.id);
                h.sounds.remove(&event.id);
            }
        }
    }
}

/// Most bytes an app stores as a blob at once.
pub(crate) const MAX_STORED: usize = 32 * 1024 * 1024;

/// The most of an HTML file `html_page` reads.
const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;

/// Blob `hash` as a simple HTML tree's JSON, or an error's.
async fn html_page(bus: &Client, hash: &str) -> Result<String, String> {
    let reply = bus
        .request_with("db", "get_blob", json!({"hash": hash}), Vec::new(), None)
        .await
        .map_err(|e| error_json(&e))?;
    let failed = |message: String| json!({"code": "internal", "message": message}).to_string();
    let fd = reply.fds.into_iter().next().ok_or_else(|| failed("get_blob sent no descriptor".into()))?;
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut html = Vec::new();
        std::fs::File::from(fd).take(MAX_PAGE_BYTES).read_to_end(&mut html).map_err(|e| e.to_string())?;
        // The app's own page (its help): first-party, as the page comes with
        // the code that shows it and gets nothing that code couldn't do.
        let doc = first_party(&String::from_utf8_lossy(&html));
        serde_json::to_string(&doc).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| failed(e.to_string()))?
    .map_err(failed)
}

/// A first-party page as a simple HTML tree, its links and pictures in the
/// system's own schemes too.
fn first_party(html: &str) -> simplehtml::Doc {
    use simplehtml::{Limits, Profile};
    let limits = Limits {
        link_schemes: &protocol::HTML_LINK_SCHEMES,
        image_schemes: &protocol::HTML_IMAGE_SCHEMES,
        ..Limits::of(Profile::FirstParty)
    };
    simplehtml::normalize_profile_with(html, Profile::FirstParty, &limits)
}

/// HTML the app made as a simple HTML tree's JSON, or an error's: first-party,
/// as the app made it, and no more of it than `html_page` reads of a file.
async fn html_string(html: String) -> Result<String, String> {
    let failed = |message: String| json!({"code": "internal", "message": message}).to_string();
    if html.len() as u64 > MAX_PAGE_BYTES {
        let message = format!("the page is {} bytes; at most {MAX_PAGE_BYTES}", html.len());
        return Err(json!({"code": "too_large", "message": message}).to_string());
    }
    tokio::task::spawn_blocking(move || {
        let doc = first_party(&html);
        serde_json::to_string(&doc).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| failed(e.to_string()))?
    .map_err(failed)
}

fn error_json(e: &bus_client::CallError) -> String {
    let message = match e {
        bus_client::CallError::Bus(b) => b.message.clone(),
        other => other.to_string(),
    };
    json!({"code": e.code(), "message": message}).to_string()
}
