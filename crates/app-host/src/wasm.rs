//! Running an app compiled to WebAssembly, in Wasmtime.
//!
//! The app is a component built against `sdk/wit/app.wit`: it calls the same
//! [`Host`] JavaScript apps do, and is called back through its `dispatch`. Its code
//! can reach nothing else. The part of WASI it gets (`wit/wasi.wit`) is clocks,
//! randomness and printing, which goes to its log; there are no files or sockets, so
//! like any app it goes through services, as its grants allow.
//!
//! A trap (a panic, a bad access, too long in one call) ends the app, with the
//! guest's stack in its log: a component can't be called again after one.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use wasmtime::component::types::ComponentItem;
use wasmtime::component::{Component, HasSelf, Linker, Resource, ResourceTable, ResourceType};
use wasmtime::{Config, ResourceLimiter, Store, format_err};

use crate::host::{Event, Host};
use crate::runtime::{Engine, Exit, MEMORY_LIMIT};

/// What a WebAssembly file starts with.
pub(crate) const MAGIC: &[u8] = b"\0asm";

/// Longest one call into an app may run. Nothing else in the app happens meanwhile:
/// its window doesn't hear clicks, or that it should close.
const CALL_LIMIT: Duration = Duration::from_secs(10);

/// Most table entries an app may have, in all: functions called through pointers.
const TABLE_LIMIT: usize = 1 << 20;

/// Most bytes printed without a newline before they're logged anyway.
const LINE_LIMIT: usize = 8 * 1024;

/// Most random bytes at once.
const RANDOM_LIMIT: u64 = 1 << 20;

mod app {
    wasmtime::component::bindgen!({ world: "app", path: "../../sdk/wit" });
}

mod wasi {
    wasmtime::component::bindgen!({
        world: "wasi",
        path: "wit",
        imports: { default: trappable },
        with: {
            "wasi:io/error.error": super::Never,
            "wasi:io/poll.pollable": super::Pollable,
            "wasi:io/streams.input-stream": super::Stdin,
            "wasi:io/streams.output-stream": super::Output,
            "wasi:cli/terminal-input.terminal-input": super::Never,
            "wasi:cli/terminal-output.terminal-output": super::Never,
            "wasi:filesystem/types.descriptor": super::Never,
        },
    });
}

/// An app loaded into Wasmtime.
pub(crate) struct WasmEngine {
    store: Store<Guest>,
    app: app::App,
    watchdog: Watchdog,
    /// Why the app can't go on, once it can't.
    crashed: Option<String>,
}

impl WasmEngine {
    /// Compile and start component `code`, as app `app`. The inner error is the
    /// app's own: why it wouldn't load.
    pub fn start(host: &Host, code: &[u8], app: Option<&str>) -> Result<Result<WasmEngine, String>, String> {
        WasmEngine::start_with(host, code, app, CALL_LIMIT)
    }

    fn start_with(
        host: &Host,
        code: &[u8],
        app: Option<&str>,
        limit: Duration,
    ) -> Result<Result<WasmEngine, String>, String> {
        let mut config = Config::new();
        config.epoch_interruption(true);
        let engine = wasmtime::Engine::new(&config).map_err(|e| format!("{e:#}"))?;
        let watchdog = Watchdog::start(engine.clone(), limit).map_err(|e| e.to_string())?;
        let began = Instant::now();
        let component = match Component::from_binary(&engine, code) {
            Ok(c) => c,
            Err(e) => return Ok(Err(format!("{e:#}"))),
        };
        log::debug!("app-host: compiled {} bytes in {:?}", code.len(), began.elapsed());
        let linker = linker(&component).map_err(|e| format!("{e:#}"))?;
        let guest = Guest {
            host: host.clone(),
            table: ResourceTable::new(),
            out: Default::default(),
            began,
            limit,
            limits: Limits::default(),
        };
        let mut store = Store::new(&engine, guest);
        store.limiter(|guest| &mut guest.limits);
        store.set_epoch_deadline(1);
        let running = watchdog.watch();
        let instance = app::App::instantiate(&mut store, &component, &linker);
        drop(running);
        let instance = match instance {
            Ok(i) => i,
            Err(e) => return Ok(Err(explain(&e, limit))),
        };
        let mut this = WasmEngine { store, app: instance, watchdog, crashed: None };
        this.call(|guest, store| guest.call_start(store, app));
        Ok(match this.crashed.take() {
            Some(e) => Err(e),
            None => Ok(this),
        })
    }

    /// Call into the guest, noting why if it can't be called again.
    fn call(&mut self, call: impl FnOnce(&app::App, &mut Store<Guest>) -> wasmtime::Result<()>) {
        if self.crashed.is_some() {
            return;
        }
        self.store.set_epoch_deadline(1);
        let running = self.watchdog.watch();
        let done = call(&self.app, &mut self.store);
        drop(running);
        self.store.data_mut().flush();
        if let Err(e) = done {
            // Exiting is a trap too: WASI's exit doesn't return to its caller.
            if self.store.data().host.exit_code().is_none() {
                self.crashed = Some(explain(&e, self.watchdog.limit));
            }
        }
    }
}

impl Engine for WasmEngine {
    fn settle(&mut self) -> Result<(), Exit> {
        // Calls into the guest are synchronous, so nothing is ever left over.
        match self.crashed.take() {
            Some(why) => Err(Exit::Crashed(why)),
            None => Ok(()),
        }
    }

    fn dispatch(&mut self, events: Vec<Event>) {
        for event in events {
            if self.store.data().host.exit_code().is_some() {
                return;
            }
            self.call(|guest, store| guest.call_dispatch(store, event.id, event.kind, &event.data));
        }
    }
}

/// A guest's error as text: what happened, then its stack.
fn explain(e: &wasmtime::Error, limit: Duration) -> String {
    let what = match e.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::Interrupt) => {
            format!("stopped: one call into it ran for more than {} s", limit.as_secs_f64())
        }
        Some(trap) => trap.to_string(),
        None => e.root_cause().to_string(),
    };
    match e.downcast_ref::<wasmtime::WasmBacktrace>() {
        Some(stack) => format!("{what}\n{stack}").trim_end().to_owned(),
        None => what,
    }
}

/// What a component may import: the host, and `wit/wasi.wit`. Anything else (WASI's
/// files, which standard libraries import whether or not they're used) traps when
/// it's called.
fn linker(component: &Component) -> wasmtime::Result<Linker<Guest>> {
    let mut linker = Linker::new(component.engine());
    app::App::add_to_linker::<_, HasSelf<_>>(&mut linker, |guest: &mut Guest| guest)?;
    wasi::Wasi::add_to_linker::<_, HasSelf<_>>(&mut linker, |guest: &mut Guest| guest)?;
    refuse_the_rest(&mut linker, component)?;
    Ok(linker)
}

/// Define what else `component` imports from WASI 0.2 to trap, saying what it was.
/// (`Linker::define_unknown_imports_as_traps` won't do: it goes by exact version, so
/// a guest's `wasi:cli/stdout@0.2.9` would shadow ours, which is 0.2.0.)
fn refuse_the_rest(linker: &mut Linker<Guest>, component: &Component) -> wasmtime::Result<()> {
    let engine = component.engine();
    // An interface that uses another's resource lists it too; only the first is its own.
    let mut seen = Vec::new();
    for (name, item) in component.component_type().imports(engine) {
        let (ComponentItem::ComponentInstance(interface), Some((base, version))) =
            (item.ty, name.split_once('@'))
        else {
            continue;
        };
        if !base.starts_with("wasi:") || !version.starts_with("0.2.") {
            continue;
        }
        let mut ours = linker.instance(&format!("{base}@0.2.0"))?;
        for (export, item) in interface.exports(engine) {
            // An error is that it's defined already.
            let _ = match item.ty {
                ComponentItem::ComponentFunc(_) => {
                    let what = format!("apps don't have {base}#{export}");
                    ours.func_new(export, move |_, _, _, _| Err(format_err!("{what}")))
                }
                ComponentItem::Resource(r) if !seen.contains(&r) => {
                    seen.push(r);
                    ours.resource(export, ResourceType::host::<Never>(), |_, _| Ok(()))
                }
                _ => Ok(()),
            };
        }
    }
    Ok(())
}

/// What the store holds: the app's host, and what it has open.
struct Guest {
    host: Host,
    table: ResourceTable,
    /// Printed, but not yet a whole line: stdout's and stderr's.
    out: [Vec<u8>; 2],
    began: Instant,
    limit: Duration,
    limits: Limits,
}

/// How much the guest has, held to [`MEMORY_LIMIT`] and [`TABLE_LIMIT`].
#[derive(Default)]
struct Limits {
    /// Bytes of linear memory.
    memory: usize,
    /// Table entries.
    tables: usize,
}

impl ResourceLimiter for Limits {
    fn memory_growing(&mut self, now: usize, wanted: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        let total = self.memory + (wanted - now);
        if total > MEMORY_LIMIT {
            log::warn!("out of memory: an app may use {} MB", MEMORY_LIMIT >> 20);
            return Ok(false);
        }
        self.memory = total;
        Ok(true)
    }

    fn table_growing(&mut self, now: usize, wanted: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        let total = self.tables + (wanted - now);
        if total > TABLE_LIMIT {
            return Ok(false);
        }
        self.tables = total;
        Ok(true)
    }
}

impl app::idealos::app::host::Host for Guest {
    fn log(&mut self, level: app::idealos::app::host::Level, message: String) {
        use app::idealos::app::host::Level;
        let level = match level {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        };
        Host::log(level, &message);
    }

    fn set_timer(&mut self, id: u64, ms: f64) {
        self.host.set_timer(id, ms);
    }

    fn clear_timer(&mut self, id: u64) {
        self.host.clear_timer(id);
    }

    fn request(&mut self, id: u64, to: String, method: String, params: String, timeout: Option<f64>) {
        self.host.request(id, to, method, params, timeout);
    }

    fn stream(&mut self, id: u64, to: String, method: String, params: String) {
        self.host.stream(id, to, method, params);
    }

    fn surface(&mut self, id: u64, name: String) {
        self.host.surface(id, name);
    }

    fn draw(&mut self, id: u64, width: u32, height: u32, pixels: Vec<u8>) {
        self.host.draw(id, width, height, pixels);
    }

    fn cancel(&mut self, id: u64) {
        self.host.cancel(id);
    }

    fn exit(&mut self, code: i32) {
        self.host.exit(code);
    }
}

/// A resource no app ever gets one of.
pub enum Never {}

/// Ready at a time, or at once.
pub struct Pollable(Option<Instant>);

/// Standard input: at its end.
pub struct Stdin;

/// A standard output, by its place in [`Guest::out`]. What's printed is logged a
/// line at a time.
#[derive(Clone, Copy)]
pub enum Output {
    Out,
    Err,
}

impl Output {
    fn log(self, line: &[u8]) {
        if line.is_empty() {
            return;
        }
        let level = match self {
            Output::Out => "info",
            Output::Err => "error",
        };
        Host::log(level, String::from_utf8_lossy(line).trim_end_matches('\r'));
    }
}

impl Guest {
    fn print(&mut self, to: Output, bytes: &[u8]) {
        let line = &mut self.out[to as usize];
        for &b in bytes {
            if b != b'\n' {
                line.push(b);
            }
            if b == b'\n' || line.len() >= LINE_LIMIT {
                to.log(line);
                line.clear();
            }
        }
    }

    /// Log what's printed so far, a line or not.
    fn flush(&mut self) {
        for to in [Output::Out, Output::Err] {
            let line = std::mem::take(&mut self.out[to as usize]);
            if !line.is_empty() {
                to.log(&line);
            }
        }
    }

    /// Wait for `until`: this is how a guest's `sleep` ends up here. The app does
    /// nothing else meanwhile, so it's held to the time a call may take.
    fn sleep(&self, until: Option<Instant>) -> wasmtime::Result<()> {
        let wait = until.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now()));
        if wait > self.limit {
            return Err(format_err!("it slept for {wait:?}, which stops the whole app; set a timer instead"));
        }
        std::thread::sleep(wait);
        Ok(())
    }

    fn pollable(&mut self, at: Option<Instant>) -> wasmtime::Result<Resource<Pollable>> {
        Ok(self.table.push(Pollable(at))?)
    }
}

fn random<const N: usize>() -> wasmtime::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| format_err!("no randomness: {e}"))?;
    Ok(bytes)
}

/// The subset of WASI: `wit/wasi.wit`.
mod subset {
    use super::wasi::wasi::{cli, clocks, filesystem, io, random as rand};
    use super::*;
    use io::streams::StreamError;

    type Result<T> = wasmtime::Result<T>;

    impl io::error::Host for Guest {}
    impl io::error::HostError for Guest {
        fn to_debug_string(&mut self, _: Resource<Never>) -> Result<String> {
            Ok(String::new())
        }
        fn drop(&mut self, _: Resource<Never>) -> Result<()> {
            Ok(())
        }
    }

    impl io::poll::Host for Guest {
        fn poll(&mut self, all: Vec<Resource<Pollable>>) -> Result<Vec<u32>> {
            if all.is_empty() {
                return Err(format_err!("polled nothing"));
            }
            let mut times = Vec::new();
            for p in &all {
                times.push(self.table.get(p)?.0);
            }
            // An `Option` sorts `None`, ready at once, first.
            self.sleep(times.iter().copied().min().flatten())?;
            let now = Instant::now();
            Ok((0..).zip(times).filter(|(_, t)| t.is_none_or(|t| t <= now)).map(|(i, _)| i).collect())
        }
    }
    impl io::poll::HostPollable for Guest {
        fn ready(&mut self, p: Resource<Pollable>) -> Result<bool> {
            Ok(self.table.get(&p)?.0.is_none_or(|t| t <= Instant::now()))
        }
        fn block(&mut self, p: Resource<Pollable>) -> Result<()> {
            let until = self.table.get(&p)?.0;
            self.sleep(until)
        }
        fn drop(&mut self, p: Resource<Pollable>) -> Result<()> {
            self.table.delete(p)?;
            Ok(())
        }
    }

    impl io::streams::Host for Guest {}
    impl io::streams::HostInputStream for Guest {
        fn read(&mut self, _: Resource<Stdin>, _: u64) -> Result<std::result::Result<Vec<u8>, StreamError>> {
            Ok(Err(StreamError::Closed))
        }
        fn blocking_read(
            &mut self,
            _: Resource<Stdin>,
            _: u64,
        ) -> Result<std::result::Result<Vec<u8>, StreamError>> {
            Ok(Err(StreamError::Closed))
        }
        fn subscribe(&mut self, _: Resource<Stdin>) -> Result<Resource<Pollable>> {
            self.pollable(None)
        }
        fn drop(&mut self, s: Resource<Stdin>) -> Result<()> {
            self.table.delete(s)?;
            Ok(())
        }
    }
    impl io::streams::HostOutputStream for Guest {
        fn check_write(&mut self, _: Resource<Output>) -> Result<std::result::Result<u64, StreamError>> {
            Ok(Ok(64 * 1024))
        }
        fn write(
            &mut self,
            to: Resource<Output>,
            bytes: Vec<u8>,
        ) -> Result<std::result::Result<(), StreamError>> {
            let to = *self.table.get(&to)?;
            self.print(to, &bytes);
            Ok(Ok(()))
        }
        fn blocking_write_and_flush(
            &mut self,
            to: Resource<Output>,
            bytes: Vec<u8>,
        ) -> Result<std::result::Result<(), StreamError>> {
            io::streams::HostOutputStream::write(self, to, bytes)
        }
        // A line is logged when it ends, however it's flushed: standard error is
        // flushed at every piece of one.
        fn flush(&mut self, _: Resource<Output>) -> Result<std::result::Result<(), StreamError>> {
            Ok(Ok(()))
        }
        fn blocking_flush(&mut self, _: Resource<Output>) -> Result<std::result::Result<(), StreamError>> {
            Ok(Ok(()))
        }
        fn subscribe(&mut self, _: Resource<Output>) -> Result<Resource<Pollable>> {
            self.pollable(None)
        }
        fn drop(&mut self, s: Resource<Output>) -> Result<()> {
            self.table.delete(s)?;
            Ok(())
        }
    }

    impl clocks::monotonic_clock::Host for Guest {
        fn now(&mut self) -> Result<u64> {
            Ok(self.began.elapsed().as_nanos() as u64)
        }
        fn resolution(&mut self) -> Result<u64> {
            Ok(1)
        }
        fn subscribe_instant(&mut self, when: u64) -> Result<Resource<Pollable>> {
            let at = self.began.checked_add(Duration::from_nanos(when));
            self.pollable(at)
        }
        fn subscribe_duration(&mut self, wait: u64) -> Result<Resource<Pollable>> {
            let at = Instant::now().checked_add(Duration::from_nanos(wait));
            self.pollable(at)
        }
    }
    impl clocks::wall_clock::Host for Guest {
        fn now(&mut self) -> Result<clocks::wall_clock::Datetime> {
            let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            Ok(clocks::wall_clock::Datetime { seconds: t.as_secs(), nanoseconds: t.subsec_nanos() })
        }
        fn resolution(&mut self) -> Result<clocks::wall_clock::Datetime> {
            Ok(clocks::wall_clock::Datetime { seconds: 0, nanoseconds: 1 })
        }
    }

    impl rand::random::Host for Guest {
        fn get_random_bytes(&mut self, len: u64) -> Result<Vec<u8>> {
            if len > RANDOM_LIMIT {
                return Err(format_err!("asked for {len} random bytes; at most {RANDOM_LIMIT} at once"));
            }
            let mut bytes = vec![0; len as usize];
            getrandom::fill(&mut bytes).map_err(|e| format_err!("no randomness: {e}"))?;
            Ok(bytes)
        }
        fn get_random_u64(&mut self) -> Result<u64> {
            Ok(u64::from_ne_bytes(random()?))
        }
    }
    impl rand::insecure::Host for Guest {
        fn get_insecure_random_bytes(&mut self, len: u64) -> Result<Vec<u8>> {
            rand::random::Host::get_random_bytes(self, len)
        }
        fn get_insecure_random_u64(&mut self) -> Result<u64> {
            rand::random::Host::get_random_u64(self)
        }
    }
    impl rand::insecure_seed::Host for Guest {
        fn insecure_seed(&mut self) -> Result<(u64, u64)> {
            Ok((u64::from_ne_bytes(random()?), u64::from_ne_bytes(random()?)))
        }
    }

    impl cli::environment::Host for Guest {
        fn get_environment(&mut self) -> Result<Vec<(String, String)>> {
            Ok(Vec::new())
        }
        fn get_arguments(&mut self) -> Result<Vec<String>> {
            Ok(Vec::new())
        }
        fn initial_cwd(&mut self) -> Result<Option<String>> {
            Ok(None)
        }
    }
    impl cli::exit::Host for Guest {
        fn exit(&mut self, status: std::result::Result<(), ()>) -> Result<()> {
            self.host.exit(i32::from(status.is_err()));
            Err(format_err!("the app exited"))
        }
    }
    impl cli::stdin::Host for Guest {
        fn get_stdin(&mut self) -> Result<Resource<Stdin>> {
            Ok(self.table.push(Stdin)?)
        }
    }
    impl cli::stdout::Host for Guest {
        fn get_stdout(&mut self) -> Result<Resource<Output>> {
            Ok(self.table.push(Output::Out)?)
        }
    }
    impl cli::stderr::Host for Guest {
        fn get_stderr(&mut self) -> Result<Resource<Output>> {
            Ok(self.table.push(Output::Err)?)
        }
    }

    impl cli::terminal_input::Host for Guest {}
    impl cli::terminal_input::HostTerminalInput for Guest {
        fn drop(&mut self, _: Resource<Never>) -> Result<()> {
            Ok(())
        }
    }
    impl cli::terminal_output::Host for Guest {}
    impl cli::terminal_output::HostTerminalOutput for Guest {
        fn drop(&mut self, _: Resource<Never>) -> Result<()> {
            Ok(())
        }
    }
    impl cli::terminal_stdin::Host for Guest {
        fn get_terminal_stdin(&mut self) -> Result<Option<Resource<Never>>> {
            Ok(None)
        }
    }
    impl cli::terminal_stdout::Host for Guest {
        fn get_terminal_stdout(&mut self) -> Result<Option<Resource<Never>>> {
            Ok(None)
        }
    }
    impl cli::terminal_stderr::Host for Guest {
        fn get_terminal_stderr(&mut self) -> Result<Option<Resource<Never>>> {
            Ok(None)
        }
    }

    impl filesystem::types::Host for Guest {}
    impl filesystem::types::HostDescriptor for Guest {
        fn drop(&mut self, _: Resource<Never>) -> Result<()> {
            Ok(())
        }
    }
    impl filesystem::preopens::Host for Guest {
        fn get_directories(&mut self) -> Result<Vec<(Resource<Never>, String)>> {
            Ok(Vec::new())
        }
    }
}

/// Interrupts a call into the guest that runs too long, from a thread that sleeps
/// while the app does: it's woken by an app's first call after a quiet spell, not
/// by a tick.
struct Watchdog {
    shared: Arc<(Mutex<Watch>, Condvar)>,
    limit: Duration,
}

#[derive(Default)]
struct Watch {
    /// When the call that's running has to end.
    deadline: Option<Instant>,
    /// The thread is waiting for a call, not for a time.
    parked: bool,
    done: bool,
}

/// A call being watched, until it's dropped.
struct Watching<'a>(&'a Mutex<Watch>);

impl Drop for Watching<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).deadline = None;
    }
}

impl Watchdog {
    fn start(engine: wasmtime::Engine, limit: Duration) -> std::io::Result<Watchdog> {
        let shared = Arc::new((Mutex::new(Watch::default()), Condvar::new()));
        let theirs = shared.clone();
        std::thread::Builder::new().name("watchdog".into()).stack_size(64 * 1024).spawn(move || {
            let (watch, changed) = &*theirs;
            let mut w = watch.lock().unwrap_or_else(|e| e.into_inner());
            while !w.done {
                let now = Instant::now();
                w = match w.deadline {
                    None => {
                        w.parked = true;
                        changed.wait(w).unwrap_or_else(|e| e.into_inner())
                    }
                    Some(t) if t <= now => {
                        engine.increment_epoch();
                        w.deadline = None;
                        w
                    }
                    Some(t) => changed.wait_timeout(w, t - now).unwrap_or_else(|e| e.into_inner()).0,
                };
            }
        })?;
        Ok(Watchdog { shared, limit })
    }

    fn watch(&self) -> Watching<'_> {
        let (watch, changed) = &*self.shared;
        let mut w = watch.lock().unwrap_or_else(|e| e.into_inner());
        w.deadline = Some(Instant::now() + self.limit);
        if std::mem::take(&mut w.parked) {
            changed.notify_one();
        }
        Watching(watch)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).done = true;
        self.shared.1.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUEST: &[u8] = include_bytes!("../tests/guest.wasm");

    /// Runs `test` on a bus with nobody else on it.
    async fn with_host<T>(name: &str, test: impl AsyncFnOnce(Host) -> T) -> T {
        let socket = std::env::temp_dir().join(format!("ah-{name}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(busd::serve(listener, Box::new(busd::AllowAll), None));
        let (host, _queue) = Host::new(bus_client::Client::connect(&socket).await.unwrap());
        let done = tokio::task::LocalSet::new().run_until(test(host)).await;
        let _ = std::fs::remove_file(&socket);
        done
    }

    #[tokio::test]
    async fn a_call_that_never_returns_is_stopped() {
        with_host("wasm-loop", async |host| {
            let limit = Duration::from_millis(200);
            let mut app = WasmEngine::start_with(&host, GUEST, Some("loop"), limit).unwrap().unwrap();
            // The limit is on one call, not on the app: a quiet spell doesn't count.
            std::thread::sleep(limit * 2);
            assert_eq!(app.settle(), Ok(()));
            let began = Instant::now();
            app.dispatch(vec![Event { id: 1, kind: "timer", data: String::new() }]);
            assert!(began.elapsed() >= limit, "{:?}", began.elapsed());
            let Err(Exit::Crashed(why)) = app.settle() else { panic!("still going") };
            assert!(why.starts_with("stopped: one call into it ran for more than 0.2 s"), "{why}");
        })
        .await;
    }
}
