//! Running an app: QuickJS, timers and the bus, on one thread.
//!
//! The app is its sources, a module per file that QuickJS loads as imports reach
//! it (see [`crate::modules`]), or one ES module bundling them all; either is
//! evaluated after the prelude that sets up `console`, timers and `__idealos`. The native side, `__host`, takes and
//! gives numbers and JSON strings only: JavaScript keeps its own callback table and
//! is called back through `__dispatch(id, kind, data)`, so Rust never holds a JS
//! value between turns of the loop.
//!
//! The loop runs QuickJS's pending jobs (promise reactions), then waits for the
//! next bus answer or timer, delivers it, and repeats. It ends when the app calls
//! `__idealos.exit`, or when nothing is left to wait for: no timers, requests or
//! streams. An app with an open window has a stream, so it runs until the window
//! closes.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

use bus_client::Client;
use rquickjs::function::Opt;
use rquickjs::{CatchResultExt, Context, Function, Module, Object, Runtime, promise::PromiseState};

use crate::modules::{App, AppLoader};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const PRELUDE: &str = include_str!("prelude.js");

/// Most memory an app's QuickJS heap may use.
pub const MEMORY_LIMIT: usize = 256 * 1024 * 1024;

/// Something for JavaScript: `__dispatch(id, kind, data)`.
struct Dispatch {
    id: u64,
    kind: &'static str,
    data: String,
}

/// The native side's state, shared by the `__host` functions and the loop.
struct Host {
    bus: Client,
    events: mpsc::UnboundedSender<Dispatch>,
    /// Due time and id of each pending timer.
    timers: BTreeSet<(Instant, u64)>,
    timer_due: HashMap<u64, Instant>,
    /// Requests and streams in flight, by JavaScript's id.
    tasks: HashMap<u64, JoinHandle<()>>,
    exit: Option<i32>,
}

/// How a run ended.
#[derive(Debug, PartialEq)]
pub enum Exit {
    /// The app called `__idealos.exit(code)`.
    Code(i32),
    /// Nothing left to wait for.
    Idle,
    /// The bundle threw while loading.
    Failed(String),
}

/// What to run.
pub enum Program {
    /// One ES module, named `name`: a bundle of the app.
    Bundle { name: String, source: String },
    /// The app's sources, a module each.
    Sources(App),
}

/// How loading went: the time from a fresh runtime to the app's modules all
/// evaluated (their top level run, not anything it started), and the QuickJS heap
/// then.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadStats {
    pub load: Duration,
    /// Of `load`, the time spent stripping types.
    pub strip: Duration,
    /// Modules loaded: 1 for a bundle.
    pub modules: usize,
    /// Bytes QuickJS has allocated.
    pub heap: i64,
}

/// Run `source` (an ES module named `name`) against `bus` until it ends. Must be
/// called inside a [`tokio::task::LocalSet`] on a current-thread runtime.
pub async fn run(bus: Client, name: &str, source: &str) -> Result<Exit, String> {
    run_app(bus, name, source, None).await
}

/// [`run`], telling the app which app it is (`__idealos.app`): the SDK passes it
/// on when it opens a window, which matters only where the broker gave the
/// connection no app identity (an app run by hand on a Mac, with no session).
pub async fn run_app(bus: Client, name: &str, source: &str, app: Option<&str>) -> Result<Exit, String> {
    let program = Program::Bundle { name: name.to_owned(), source: source.to_owned() };
    run_program(bus, program, app).await
}

impl Program {
    /// The app in file `path`: packed sources (a `sources.json`), or else a bundle.
    pub fn read(path: &std::path::Path) -> Result<Program, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.display().to_string();
        if path.file_name().and_then(|n| n.to_str()) == Some(crate::install::SOURCES_FILE) {
            let sources = crate::modules::Sources::parse(&text).map_err(|e| format!("{name}: {e}"))?;
            Ok(Program::Sources(App::packed(sources)))
        } else {
            Ok(Program::Bundle { name, source: text })
        }
    }
}

/// Run `program` against `bus` until it ends, as [`run_app`] does.
pub async fn run_program(bus: Client, program: Program, app: Option<&str>) -> Result<Exit, String> {
    run_program_with(bus, program, app, None).await
}

/// [`run_program`], running script `preamble` before the app (after the
/// prelude): the picture-taking examples stop the clock with one.
pub async fn run_program_with(
    bus: Client,
    program: Program,
    app: Option<&str>,
    preamble: Option<&str>,
) -> Result<Exit, String> {
    match start(bus, program, app, preamble)? {
        Started::Failed(e) => Ok(Exit::Failed(e)),
        Started::Running(running) => running.run().await,
    }
}

/// Load `program` and stop once its modules have been evaluated, saying how long
/// that took and how much memory it used (`examples/load-bench.rs`).
pub fn load(bus: Client, program: Program) -> Result<Result<LoadStats, String>, String> {
    let started = Instant::now();
    let running = match start(bus, program, None, None)? {
        Started::Failed(e) => return Ok(Err(e)),
        Started::Running(r) => r,
    };
    // A module's top level is evaluated by its evaluation's jobs.
    while let Ok(true) = running.runtime.execute_pending_job() {}
    if let Some(failure) = running.context.with(|ctx| load_failure(&ctx)) {
        return Ok(Err(failure));
    }
    let load = started.elapsed();
    let (strip, modules) = running.app.as_ref().map_or((Duration::ZERO, 1), |a| a.stats());
    let heap = running.runtime.memory_usage().malloc_size;
    Ok(Ok(LoadStats { load, strip, modules, heap }))
}

/// A runtime with the app loaded into it, or why it wouldn't load.
enum Started {
    Running(Running),
    Failed(String),
}

struct Running {
    runtime: Runtime,
    context: Context,
    host: Rc<RefCell<Host>>,
    queue: mpsc::UnboundedReceiver<Dispatch>,
    /// The app being run from its sources.
    app: Option<Rc<App>>,
}

fn start(
    bus: Client,
    program: Program,
    app: Option<&str>,
    preamble: Option<&str>,
) -> Result<Started, String> {
    let js = |e: rquickjs::Error| e.to_string();
    let runtime = Runtime::new().map_err(js)?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(1024 * 1024);
    runtime.set_host_promise_rejection_tracker(Some(Box::new(|ctx, _promise, reason, handled| {
        if !handled {
            log::error!("unhandled promise rejection: {}", describe(&ctx, reason));
        }
    })));
    let (bundle, sources) = match program {
        Program::Sources(a) => {
            let a = Rc::new(a);
            runtime.set_loader(AppLoader(a.clone()), AppLoader(a.clone()));
            (None, Some(a))
        }
        Program::Bundle { name, source } => (Some((name, source)), None),
    };
    let context = Context::full(&runtime).map_err(js)?;
    let (events, queue) = mpsc::unbounded_channel();
    let host = Rc::new(RefCell::new(Host {
        bus,
        events,
        timers: BTreeSet::new(),
        timer_due: HashMap::new(),
        tasks: HashMap::new(),
        exit: None,
    }));

    let loaded = context.with(|ctx| -> Result<Result<(), String>, String> {
        install_host(&ctx, &host).map_err(js)?;
        ctx.eval::<(), _>(PRELUDE).catch(&ctx).map_err(|e| format!("prelude: {e}"))?;
        if let Some(app) = app {
            let api: rquickjs::Object = ctx.globals().get("__idealos").map_err(js)?;
            api.set("app", app).map_err(js)?;
        }
        if let Some(preamble) = preamble {
            ctx.eval::<(), _>(preamble).catch(&ctx).map_err(|e| format!("preamble: {e}"))?;
        }
        let evaluated = match (&bundle, &sources) {
            (Some((name, source)), _) => Module::evaluate(ctx.clone(), name.as_str(), source.as_str()),
            (None, Some(a)) => {
                // What the SDK's `asset(name)` looks up, which a bundle has built in.
                let assets = Object::new(ctx.clone()).map_err(js)?;
                for (name, hash) in &a.assets {
                    assets.set(name.as_str(), hash.as_str()).map_err(js)?;
                }
                ctx.globals().set("__IDEALOS_ASSETS__", assets).map_err(js)?;
                match a.load(&a.entry) {
                    Ok(source) => Module::declare(ctx.clone(), a.entry.as_str(), source)
                        .and_then(|m| m.eval().map(|(_, p)| p)),
                    Err(e) => return Ok(Err(e)),
                }
            }
            (None, None) => unreachable!("a program is a bundle or sources"),
        };
        Ok(match evaluated.catch(&ctx) {
            Ok(promise) => {
                ctx.globals().set("__loaded", promise).map_err(js)?;
                Ok(())
            }
            Err(e) => Err(caught(&ctx, e)),
        })
    })?;
    if let Err(e) = loaded {
        return Ok(Started::Failed(e));
    }
    Ok(Started::Running(Running { runtime, context, host, queue, app: sources }))
}

impl Running {
    async fn run(self) -> Result<Exit, String> {
        let Running { runtime, context, host, mut queue, app: _app } = self;
        loop {
            // Promise reactions first, so everything a turn started has happened.
            loop {
                match runtime.execute_pending_job() {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        let message = e.0.with(|ctx| {
                            let caught = ctx.catch();
                            describe(&ctx, caught)
                        });
                        log::error!("uncaught exception: {message}");
                    }
                }
            }
            // A module whose top level threw (or rejected) failed to load.
            if let Some(failure) = context.with(|ctx| load_failure(&ctx)) {
                return Ok(Exit::Failed(failure));
            }
            if let Some(code) = host.borrow().exit {
                return Ok(Exit::Code(code));
            }
            let next_timer = {
                let h = host.borrow();
                if h.timers.is_empty() && h.tasks.is_empty() && queue.is_empty() {
                    return Ok(Exit::Idle);
                }
                h.timers.first().map(|(t, _)| *t)
            };
            let due = async {
                match next_timer {
                    Some(t) => tokio::time::sleep_until(t.into()).await,
                    None => std::future::pending().await,
                }
            };
            let mut ready = Vec::new();
            tokio::select! {
                event = queue.recv() => ready.extend(event),
                () = due => {}
            }
            // Everything else already waiting, then every timer that's due.
            while let Ok(event) = queue.try_recv() {
                ready.push(event);
            }
            {
                let mut h = host.borrow_mut();
                let now = Instant::now();
                while let Some(&(t, id)) = h.timers.first()
                    && t <= now
                {
                    h.timers.remove(&(t, id));
                    h.timer_due.remove(&id);
                    ready.push(Dispatch { id, kind: "timer", data: String::new() });
                }
                for event in &ready {
                    if matches!(event.kind, "ok" | "err" | "end") {
                        h.tasks.remove(&event.id);
                    }
                }
            }
            context.with(|ctx| {
                let Ok(dispatch) = ctx.globals().get::<_, Function>("__dispatch") else { return };
                for event in ready {
                    if let Err(e) = dispatch.call::<_, ()>((event.id, event.kind, event.data)).catch(&ctx) {
                        log::error!("uncaught exception: {e}");
                    }
                }
            });
        }
    }
}

/// The error a module failed to load with, once its evaluation promise rejected.
fn load_failure(ctx: &rquickjs::Ctx) -> Option<String> {
    let promise: rquickjs::Promise = ctx.globals().get("__loaded").ok()?;
    match promise.state() {
        PromiseState::Rejected => {
            // Reading the result raises the rejection as the pending exception.
            let _ = promise.result::<Value2>();
            let reason = ctx.catch();
            let _ = ctx.globals().remove("__loaded");
            Some(describe(ctx, reason))
        }
        PromiseState::Resolved => {
            let _ = ctx.globals().remove("__loaded");
            None
        }
        PromiseState::Pending => None,
    }
}

type Value2<'js> = rquickjs::Value<'js>;

/// A caught error as text, with the thrown value described.
fn caught<'js>(ctx: &rquickjs::Ctx<'js>, e: rquickjs::CaughtError<'js>) -> String {
    match e {
        rquickjs::CaughtError::Exception(ex) => describe(ctx, ex.into_value()),
        rquickjs::CaughtError::Value(v) => describe(ctx, v),
        rquickjs::CaughtError::Error(e) => e.to_string(),
    }
}

/// A thrown value as text: an Error's message and stack, or its JSON.
fn describe<'js>(ctx: &rquickjs::Ctx<'js>, v: rquickjs::Value<'js>) -> String {
    if let Some(e) = v.as_exception() {
        let name: String = e.get("name").unwrap_or_else(|_| "Error".into());
        let stack = e.stack().unwrap_or_default();
        return format!("{name}: {}\n{}", e.message().unwrap_or_default(), stack.trim_end());
    }
    ctx.json_stringify(v)
        .ok()
        .flatten()
        .and_then(|s| s.to_string().ok())
        .unwrap_or_else(|| "a value that isn't an Error".into())
}

/// Most bytes an app stores as a blob at once.
const MAX_STORED: usize = 32 * 1024 * 1024;

/// The bytes `text` is the base64 of; `None` if it isn't, or they're too many.
fn unbase64(text: &str) -> Option<Vec<u8>> {
    if text.len() / 4 * 3 > MAX_STORED {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for c in text.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        n = n << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

/// Define `__host`, the functions the prelude builds on.
fn install_host<'js>(ctx: &rquickjs::Ctx<'js>, host: &Rc<RefCell<Host>>) -> rquickjs::Result<()> {
    let obj = Object::new(ctx.clone())?;

    obj.set(
        "log",
        Function::new(ctx.clone(), |level: String, message: String| match level.as_str() {
            "error" => log::error!("{message}"),
            "warn" => log::warn!("{message}"),
            "debug" => log::debug!("{message}"),
            _ => log::info!("{message}"),
        })?,
    )?;

    let h = host.clone();
    obj.set(
        "setTimer",
        Function::new(ctx.clone(), move |id: u64, ms: f64| {
            let mut h = h.borrow_mut();
            let due = Instant::now() + Duration::from_secs_f64(ms.clamp(0.0, 1e9) / 1000.0);
            if let Some(old) = h.timer_due.insert(id, due) {
                h.timers.remove(&(old, id));
            }
            h.timers.insert((due, id));
        })?,
    )?;

    let h = host.clone();
    obj.set(
        "clearTimer",
        Function::new(ctx.clone(), move |id: u64| {
            let mut h = h.borrow_mut();
            if let Some(due) = h.timer_due.remove(&id) {
                h.timers.remove(&(due, id));
            }
        })?,
    )?;

    let h = host.clone();
    obj.set(
        "request",
        // An optional timeout in milliseconds overrides the broker's default (a
        // permission request waits for the user).
        Function::new(
            ctx.clone(),
            move |id: u64, to: String, method: String, params: String, timeout: Opt<f64>| {
                let (bus, events) = {
                    let h = h.borrow();
                    (h.bus.clone(), h.events.clone())
                };
                let timeout = timeout
                    .0
                    .filter(|ms| ms.is_finite() && *ms > 0.0)
                    .map(|ms| Duration::from_millis(ms as u64));
                let task = tokio::task::spawn_local(async move {
                    let params: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
                    let answer = match timeout {
                        Some(t) => bus.request_timeout(&to, &method, params, t).await,
                        None => bus.request(&to, &method, params).await,
                    };
                    let event = match answer {
                        Ok(v) => Dispatch { id, kind: "ok", data: v.to_string() },
                        Err(e) => Dispatch { id, kind: "err", data: error_json(&e) },
                    };
                    let _ = events.send(event);
                });
                h.borrow_mut().tasks.insert(id, task);
            },
        )?,
    )?;

    let h = host.clone();
    obj.set(
        "storeBlob",
        Function::new(ctx.clone(), move |id: u64, base64: String| {
            let (bus, events) = {
                let h = h.borrow();
                (h.bus.clone(), h.events.clone())
            };
            let task = tokio::task::spawn_local(async move {
                let stored = match unbase64(&base64) {
                    Some(bytes) => bus_client::service::put_blob(&bus, bytes).await,
                    None => Err("not base64, or too big to store".into()),
                };
                let event = match stored {
                    Ok(hash) => Dispatch { id, kind: "ok", data: json!(hash).to_string() },
                    Err(message) => {
                        let data = json!({"code": "bad_request", "message": message}).to_string();
                        Dispatch { id, kind: "err", data }
                    }
                };
                let _ = events.send(event);
            });
            h.borrow_mut().tasks.insert(id, task);
        })?,
    )?;

    let h = host.clone();
    obj.set(
        "stream",
        Function::new(ctx.clone(), move |id: u64, to: String, method: String, params: String| {
            let (bus, events) = {
                let h = h.borrow();
                (h.bus.clone(), h.events.clone())
            };
            let task = tokio::task::spawn_local(async move {
                let params: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
                let mut stream = match bus.request_stream(&to, &method, params).await {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = events.send(Dispatch { id, kind: "err", data: error_json(&e) });
                        return;
                    }
                };
                loop {
                    let event = match stream.next().await {
                        Some(Ok(part)) => Dispatch { id, kind: "part", data: part.to_string() },
                        Some(Err(e)) => Dispatch { id, kind: "err", data: error_json(&e) },
                        // The service's answer goes with the end.
                        None => Dispatch {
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
            h.borrow_mut().tasks.insert(id, task);
        })?,
    )?;

    let h = host.clone();
    obj.set(
        "htmlPage",
        // Blob `hash` (an HTML file of the app's, such as a help page), read as
        // the app and normalized into a simple HTML tree for an `html` node.
        Function::new(ctx.clone(), move |id: u64, hash: String| {
            let (bus, events) = {
                let h = h.borrow();
                (h.bus.clone(), h.events.clone())
            };
            let task = tokio::task::spawn_local(async move {
                let event = match html_page(&bus, &hash).await {
                    Ok(tree) => Dispatch { id, kind: "ok", data: tree },
                    Err(e) => Dispatch { id, kind: "err", data: e },
                };
                let _ = events.send(event);
            });
            h.borrow_mut().tasks.insert(id, task);
        })?,
    )?;

    let h = host.clone();
    obj.set(
        "htmlString",
        // HTML the app made (the Editor's Markdown preview), normalized into a
        // first-party simple HTML tree, as `htmlPage` does an HTML file.
        Function::new(ctx.clone(), move |id: u64, html: String| {
            let events = h.borrow().events.clone();
            let task = tokio::task::spawn_local(async move {
                let event = match html_string(html).await {
                    Ok(tree) => Dispatch { id, kind: "ok", data: tree },
                    Err(e) => Dispatch { id, kind: "err", data: e },
                };
                let _ = events.send(event);
            });
            h.borrow_mut().tasks.insert(id, task);
        })?,
    )?;

    let h = host.clone();
    obj.set(
        "cancel",
        Function::new(ctx.clone(), move |id: u64| {
            // Aborting drops the request or stream, which tells the broker.
            if let Some(task) = h.borrow_mut().tasks.remove(&id) {
                task.abort();
            }
        })?,
    )?;

    // Intl's native side and classes, built when the prelude's `Intl` getter is
    // first touched (see crate::intl).
    obj.set("intl", Function::new(ctx.clone(), |ctx: rquickjs::Ctx<'js>| crate::intl::create(&ctx))?)?;
    obj.set(
        "temporal",
        Function::new(ctx.clone(), |ctx: rquickjs::Ctx<'js>| crate::temporal::create(&ctx))?,
    )?;

    let h = host.clone();
    obj.set(
        "exit",
        Function::new(ctx.clone(), move |code: i32| {
            h.borrow_mut().exit = Some(code);
        })?,
    )?;

    ctx.globals().set("__host", obj)
}

/// The most of an HTML file `htmlPage` reads.
const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;

/// Blob `hash` as a simple HTML tree's JSON, or an error's.
async fn html_page(bus: &Client, hash: &str) -> Result<String, String> {
    let reply = bus
        .request_with("db", "get_blob", serde_json::json!({"hash": hash}), Vec::new(), None)
        .await
        .map_err(|e| error_json(&e))?;
    let failed = |message: String| serde_json::json!({"code": "internal", "message": message}).to_string();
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
/// as the app made it, and no more of it than `htmlPage` reads of a file.
async fn html_string(html: String) -> Result<String, String> {
    let failed = |message: String| serde_json::json!({"code": "internal", "message": message}).to_string();
    if html.len() as u64 > MAX_PAGE_BYTES {
        let message = format!("the page is {} bytes; at most {MAX_PAGE_BYTES}", html.len());
        return Err(serde_json::json!({"code": "too_large", "message": message}).to_string());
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
    serde_json::json!({"code": e.code(), "message": message}).to_string()
}
