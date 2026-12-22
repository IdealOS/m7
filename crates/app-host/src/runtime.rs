//! Running an app: its engine, timers and the bus, on one thread.
//!
//! An [`Engine`] runs the app's code: QuickJS for JavaScript ([`crate::js`]),
//! Wasmtime for WebAssembly ([`crate::wasm`]). What the app starts, it starts on its
//! [`Host`], and hears back about as events.
//!
//! The loop lets the engine finish what it's doing (promise reactions, in
//! JavaScript), then waits for the next bus answer or timer, delivers it, and
//! repeats. It ends when the app calls `__idealos.exit`, or when nothing is left to
//! wait for: no timers, requests or streams. An app with an open window has a
//! stream, so it runs until the window closes.

use std::time::{Duration, Instant};

use bus_client::Client;
use tokio::sync::mpsc;

use crate::host::{Event, Host};
use crate::js::{Code, JsEngine};
use crate::modules::App;
use crate::wasm::{self, WasmEngine};

/// Most memory an app may use: its QuickJS heap, or its WebAssembly memory.
pub const MEMORY_LIMIT: usize = 256 * 1024 * 1024;

/// What runs an app's code, once it has started.
pub(crate) trait Engine {
    /// Finish everything the last events started, before the loop waits. An error
    /// is why the app can't go on, such as a module that threw while loading.
    fn settle(&mut self) -> Result<(), Exit>;

    /// Hand the app `events`, in order. Its mistakes in handling one are logged.
    fn dispatch(&mut self, events: Vec<Event>);
}

/// How a run ended.
#[derive(Debug, PartialEq)]
pub enum Exit {
    /// The app called `__idealos.exit(code)`.
    Code(i32),
    /// Nothing left to wait for.
    Idle,
    /// It didn't load: why. A bundle threw while loading, say.
    Failed(String),
    /// It stopped at a mistake it can't go on after: a WebAssembly trap, and the stack.
    Crashed(String),
}

/// What to run.
pub enum Program {
    /// One ES module, named `name`: a bundle of the app.
    Bundle { name: String, source: String },
    /// The app's sources, a module each.
    Sources(App),
    /// A WebAssembly component (see `sdk/wit/app.wit`).
    Wasm(Vec<u8>),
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
    /// The app in file `path`: a WebAssembly component, packed sources (a
    /// `sources.json`), or else a bundle.
    pub fn read(path: &std::path::Path) -> Result<Program, String> {
        let code = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let sources = path.file_name().and_then(|n| n.to_str()) == Some(crate::install::SOURCES_FILE);
        Program::of(path.display().to_string(), code, sources)
    }

    /// The app called `name` whose code is `code`: WebAssembly if it starts as that
    /// does, else packed `sources`, or a bundle.
    pub(crate) fn of(name: String, code: Vec<u8>, sources: bool) -> Result<Program, String> {
        if code.starts_with(wasm::MAGIC) {
            return Ok(Program::Wasm(code));
        }
        let text = String::from_utf8(code).map_err(|e| format!("{name}: {e}"))?;
        if !sources {
            return Ok(Program::Bundle { name, source: text });
        }
        let sources = crate::modules::Sources::parse(&text).map_err(|e| format!("{name}: {e}"))?;
        Ok(Program::Sources(App::packed(sources)))
    }
}

/// Run `program` against `bus` until it ends, as [`run_app`] does.
pub async fn run_program(bus: Client, program: Program, app: Option<&str>) -> Result<Exit, String> {
    run_program_with(bus, program, app, None).await
}

/// [`run_program`], running script `preamble` before the app (after the
/// prelude): the picture-taking examples stop the clock with one. A WebAssembly
/// app has no use for it.
pub async fn run_program_with(
    bus: Client,
    program: Program,
    app: Option<&str>,
    preamble: Option<&str>,
) -> Result<Exit, String> {
    let (host, queue) = Host::new(bus);
    Ok(match program.code() {
        Ok(js) => match JsEngine::start(&host, js, app, preamble)? {
            Err(e) => Exit::Failed(e),
            Ok(mut engine) => run_engine(&mut engine, host, queue).await,
        },
        Err(wasm) => match WasmEngine::start(&host, &wasm, app)? {
            Err(e) => Exit::Failed(e),
            Ok(mut engine) => run_engine(&mut engine, host, queue).await,
        },
    })
}

/// Load `program` and stop once its modules have been evaluated, saying how long
/// that took and how much memory it used (`examples/load-bench.rs`).
pub fn load(bus: Client, program: Program) -> Result<Result<LoadStats, String>, String> {
    let started = Instant::now();
    let (host, _queue) = Host::new(bus);
    let Ok(js) = program.code() else { return Err("only JavaScript apps can be timed loading".into()) };
    Ok(JsEngine::start(&host, js, None, None)?.and_then(|engine| engine.load_only(started)))
}

impl Program {
    /// Its JavaScript, or else its WebAssembly.
    fn code(self) -> Result<Code, Vec<u8>> {
        match self {
            Program::Bundle { name, source } => Ok(Code::Bundle { name, source }),
            Program::Sources(app) => Ok(Code::Sources(app)),
            Program::Wasm(code) => Err(code),
        }
    }
}

/// The loop: run `engine`'s app until it ends.
async fn run_engine(engine: &mut impl Engine, host: Host, mut queue: mpsc::UnboundedReceiver<Event>) -> Exit {
    loop {
        // First, so everything a turn started has happened.
        if let Err(ended) = engine.settle() {
            return ended;
        }
        if let Some(code) = host.exit_code() {
            return Exit::Code(code);
        }
        if host.is_idle() && queue.is_empty() {
            return Exit::Idle;
        }
        let next_timer = host.next_timer();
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
        host.settle(&mut ready);
        engine.dispatch(ready);
    }
}
