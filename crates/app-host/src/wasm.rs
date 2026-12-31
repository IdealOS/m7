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
//!
//! It may have more instances of itself work out things on other cores:
//! [`crate::workers`].

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use wasmtime::component::types::ComponentItem;
use wasmtime::component::{Component, HasSelf, Linker, Resource, ResourceTable, ResourceType, TypedFunc};
use wasmtime::{Config, ResourceLimiter, Store, UpdateDeadline, format_err};

use crate::host::{Event, Host};
use crate::runtime::{Engine, Exit, MEMORY_LIMIT};
use crate::workers::{Answer, Workers};

/// What a WebAssembly file starts with.
pub(crate) const MAGIC: &[u8] = b"\0asm";

/// Longest one call into an app may run, or one of its jobs. Nothing else in the app happens meanwhile:
/// its window doesn't hear clicks, or that it should close.
const CALL_LIMIT: Duration = Duration::from_secs(10);

/// Most table entries an app may have, in all: functions called through pointers.
const TABLE_LIMIT: usize = 1 << 20;

/// Most bytes printed without a newline before they're logged anyway.
const LINE_LIMIT: usize = 8 * 1024;

/// Most random bytes at once.
const RANDOM_LIMIT: u64 = 1 << 20;

mod app {
    wasmtime::component::bindgen!({
        world: "app",
        path: "../../sdk/wit",
        imports: { default: trappable },
    });
}

/// The same `host` by its name before SDK 0.2, `idealos:app/host`: a component
/// built then asks for it by that name.
mod old {
    wasmtime::component::bindgen!({
        world: "old",
        path: "wit/old",
        imports: { default: trappable },
    });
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

/// What every instance of an app has in common, on whatever thread.
pub(crate) struct Shared {
    component: Component,
    watchdog: Watchdog,
    /// The most a call may take.
    limit: Duration,
    /// What the instances have between them.
    used: Used,
}

/// An app loaded into Wasmtime.
pub(crate) struct WasmEngine {
    store: Store<Guest>,
    app: app::App,
    host: Host,
    shared: Arc<Shared>,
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
        let watchdog = Watchdog::start(engine.clone()).map_err(|e| e.to_string())?;
        let began = Instant::now();
        let component = match Component::from_binary(&engine, code) {
            Ok(c) => c,
            Err(e) => return Ok(Err(format!("{e:#}"))),
        };
        log::debug!("app-host: compiled {} bytes in {:?}", code.len(), began.elapsed());
        let shared = Arc::new(Shared { component, watchdog, limit, used: Used::default() });
        let linker = linker(&shared.component).map_err(|e| format!("{e:#}"))?;
        let outside = Outside { host: host.clone(), workers: Workers::new(shared.clone()) };
        let mut store = shared.store(Some(outside));
        let instance =
            match shared.call(&mut store, |store| app::App::instantiate(store, &shared.component, &linker)) {
                Ok(i) => i,
                Err(e) => return Ok(Err(explain(&e, limit))),
            };
        let mut this = WasmEngine { store, app: instance, host: host.clone(), shared, crashed: None };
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
        if let Err(e) = self.shared.call(&mut self.store, |store| call(&self.app, store)) {
            // Exiting is a trap too: WASI's exit doesn't return to its caller.
            if self.host.exit_code().is_none() {
                self.crashed = Some(explain(&e, self.shared.limit));
            }
        }
    }
}

impl Shared {
    /// A store for one more instance; `outside` is for the app's own.
    fn store(self: &Arc<Shared>, outside: Option<Outside>) -> Store<Guest> {
        let now = Instant::now();
        let guest = Guest {
            outside,
            table: ResourceTable::new(),
            out: Default::default(),
            began: now,
            deadline: now,
            limits: Limits { shared: self.clone(), mine: [0; 2] },
        };
        let mut store = Store::new(self.component.engine(), guest);
        store.limiter(|guest| &mut guest.limits);
        // The epoch is every instance's, so its end may be another's.
        store.epoch_deadline_callback(|store| {
            Ok(match Instant::now() >= store.data().deadline {
                true => UpdateDeadline::Interrupt,
                false => UpdateDeadline::Continue(1),
            })
        });
        store
    }

    /// Make `call` into a guest, for as long as one may take.
    fn call<T>(
        &self,
        store: &mut Store<Guest>,
        call: impl FnOnce(&mut Store<Guest>) -> wasmtime::Result<T>,
    ) -> wasmtime::Result<T> {
        let deadline = Instant::now() + self.limit;
        store.data_mut().deadline = deadline;
        store.set_epoch_deadline(1);
        let running = self.watchdog.watch(deadline);
        let done = call(store);
        drop(running);
        store.data_mut().flush();
        done
    }
}

/// An instance of an app that does its jobs, on a worker's thread.
pub(crate) struct WorkerInstance {
    store: Store<Guest>,
    work: TypedFunc<(Vec<u8>,), (Vec<u8>,)>,
    shared: Arc<Shared>,
}

impl WorkerInstance {
    pub fn start(shared: &Arc<Shared>) -> Result<WorkerInstance, String> {
        let mut store = shared.store(None);
        let started = linker(&shared.component)
            .and_then(|linker| shared.call(&mut store, |s| linker.instantiate(s, &shared.component)));
        let instance = started.map_err(|e| explain(&e, shared.limit))?;
        let work = instance
            .get_typed_func(&mut store, "work")
            .map_err(|_| "the app has no `work` for its workers to do".to_owned())?;
        Ok(WorkerInstance { store, work, shared: shared.clone() })
    }

    /// Do a job. After an error, this can't do another.
    pub fn work(&mut self, job: &[u8]) -> Answer {
        let work = &self.work;
        let done = self.shared.call(&mut self.store, |store| work.call(store, (job.to_vec(),)));
        done.map(|(answer,)| answer).map_err(|e| explain(&e, self.shared.limit))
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
            if self.host.exit_code().is_some() {
                return;
            }
            self.call(|guest, store| guest.call_dispatch(store, event.id, event.kind, &event.data));
            // The app had its chance to take what a job came to.
            self.host.output(event.id);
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
    old::Old::add_to_linker::<_, HasSelf<_>>(&mut linker, |guest: &mut Guest| guest)?;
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

/// What the store holds: what the guest can reach, and what it has open.
struct Guest {
    /// None for a worker.
    outside: Option<Outside>,
    table: ResourceTable,
    /// Printed, but not yet a whole line: stdout's and stderr's.
    out: [Vec<u8>; 2],
    began: Instant,
    /// When the call that's running, or was last, has to end.
    deadline: Instant,
    limits: Limits,
}

/// What an app can reach and its workers can't.
struct Outside {
    host: Host,
    workers: Workers,
}

/// What an app's instances have between them: bytes of linear memory, and table
/// entries.
#[derive(Default)]
struct Used([AtomicUsize; 2]);

/// The most of each.
const LIMITS: [usize; 2] = [MEMORY_LIMIT, TABLE_LIMIT];

/// One instance's part of that, which it gives back when it's dropped.
struct Limits {
    shared: Arc<Shared>,
    mine: [usize; 2],
}

impl Limits {
    /// Take `more` of `what`, if that's within the app's limit.
    fn take(&mut self, what: usize, more: usize) -> bool {
        let used = &self.shared.used.0[what];
        let taken = used.try_update(Ordering::Relaxed, Ordering::Relaxed, |now| {
            now.checked_add(more).filter(|total| *total <= LIMITS[what])
        });
        if taken.is_ok() {
            self.mine[what] += more;
        }
        taken.is_ok()
    }
}

impl Drop for Limits {
    fn drop(&mut self) {
        for (used, mine) in self.shared.used.0.iter().zip(self.mine) {
            used.fetch_sub(mine, Ordering::Relaxed);
        }
    }
}

impl ResourceLimiter for Limits {
    fn memory_growing(&mut self, now: usize, wanted: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        let fits = self.take(0, wanted - now);
        if !fits {
            log::warn!("out of memory: an app may use {} MB", MEMORY_LIMIT >> 20);
        }
        Ok(fits)
    }

    fn table_growing(&mut self, now: usize, wanted: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        Ok(self.take(1, wanted - now))
    }
}

type Done = wasmtime::Result<()>;

impl Guest {
    fn outside(&self) -> wasmtime::Result<&Outside> {
        self.outside.as_ref().ok_or_else(|| format_err!("a worker can only compute, and log"))
    }

    fn host(&self) -> wasmtime::Result<&Host> {
        Ok(&self.outside()?.host)
    }
}

/// `host` for an app, in the bindings at `$host`.
macro_rules! host_for_guest {
    ($($host:ident)::+, { $($newer:tt)* }) => {
        impl $($host)::+::Host for Guest {
            $($newer)*

            fn log(&mut self, level: $($host)::+::Level, message: String) -> Done {
                use $($host)::+::Level;
                let level = match level {
                    Level::Debug => "debug",
                    Level::Info => "info",
                    Level::Warn => "warn",
                    Level::Error => "error",
                };
                Host::log(level, &message);
                Ok(())
            }

            fn set_timer(&mut self, id: u64, ms: f64) -> Done {
                self.host()?.set_timer(id, ms);
                Ok(())
            }

            fn clear_timer(&mut self, id: u64) -> Done {
                self.host()?.clear_timer(id);
                Ok(())
            }

            fn request(&mut self, id: u64, to: String, method: String, params: String, timeout: Option<f64>) -> Done {
                self.host()?.request(id, to, method, params, timeout);
                Ok(())
            }

            fn stream(&mut self, id: u64, to: String, method: String, params: String) -> Done {
                self.host()?.stream(id, to, method, params);
                Ok(())
            }

            fn surface(&mut self, id: u64, name: String) -> Done {
                self.host()?.surface(id, name);
                Ok(())
            }

            fn draw(&mut self, id: u64, width: u32, height: u32, pixels: Vec<u8>) -> Done {
                self.host()?.draw(id, width, height, pixels);
                Ok(())
            }

            fn cores(&mut self) -> wasmtime::Result<u32> {
                Ok(self.outside()?.workers.most() as u32)
            }

            fn job(&mut self, id: u64, input: Vec<u8>) -> Done {
                let Outside { host, workers } = self.outside()?;
                host.job(id, workers.run(input));
                Ok(())
            }

            fn output(&mut self, id: u64) -> wasmtime::Result<Vec<u8>> {
                Ok(self.host()?.output(id).unwrap_or_default())
            }

            fn cancel(&mut self, id: u64) -> Done {
                self.host()?.cancel(id);
                Ok(())
            }

            fn exit(&mut self, code: i32) -> Done {
                self.host()?.exit(code);
                Ok(())
            }
        }
    };
}

host_for_guest!(app::moxon::app::host, {
    fn sound(&mut self, id: u64) -> Done {
        self.host()?.sound(id);
        Ok(())
    }

    fn play(&mut self, id: u64, samples: Vec<f32>) -> Done {
        self.host()?.play(id, &samples);
        Ok(())
    }
});
host_for_guest!(old::idealos::app::host, {});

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
        if wait > self.limits.shared.limit {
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
            self.host()?.exit(i32::from(status.is_err()));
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

/// Interrupts calls into the guests that run too long, from a thread that sleeps
/// while the app does: it's woken by an app's first call after a quiet spell, not
/// by a tick.
struct Watchdog(Arc<(Mutex<Watch>, Condvar)>);

#[derive(Default)]
struct Watch {
    /// When each call that's running has to end, and its number.
    calls: BTreeSet<(Instant, u64)>,
    /// Calls so far.
    count: u64,
    /// The thread is waiting for a call, not for a time.
    parked: bool,
    done: bool,
}

/// A call being watched, until it's dropped.
struct Watching<'a>(&'a Mutex<Watch>, (Instant, u64));

impl Drop for Watching<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).calls.remove(&self.1);
    }
}

impl Watchdog {
    fn start(engine: wasmtime::Engine) -> std::io::Result<Watchdog> {
        let shared = Arc::new((Mutex::new(Watch::default()), Condvar::new()));
        let theirs = shared.clone();
        std::thread::Builder::new().name("watchdog".into()).stack_size(64 * 1024).spawn(move || {
            let (watch, changed) = &*theirs;
            let mut w = watch.lock().unwrap_or_else(|e| e.into_inner());
            while !w.done {
                let now = Instant::now();
                w = match w.calls.first().copied() {
                    None => {
                        w.parked = true;
                        changed.wait(w).unwrap_or_else(|e| e.into_inner())
                    }
                    Some((t, _)) if t <= now => {
                        // Every guest looks at its own deadline now.
                        engine.increment_epoch();
                        w.calls.pop_first();
                        w
                    }
                    Some((t, _)) => changed.wait_timeout(w, t - now).unwrap_or_else(|e| e.into_inner()).0,
                };
            }
        })?;
        Ok(Watchdog(shared))
    }

    /// Watch a call that has to end by `deadline`. (All have as long, so a new one's
    /// is the last: the thread needn't hear of it unless it's waiting for one.)
    fn watch(&self, deadline: Instant) -> Watching<'_> {
        let (watch, changed) = &*self.0;
        let mut w = watch.lock().unwrap_or_else(|e| e.into_inner());
        w.count += 1;
        let call = (deadline, w.count);
        w.calls.insert(call);
        if std::mem::take(&mut w.parked) {
            changed.notify_one();
        }
        Watching(watch, call)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner()).done = true;
        self.0.1.notify_one();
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

    /// One job's time running out stops that job and no other, and its worker goes on.
    #[tokio::test]
    async fn a_job_that_never_returns_is_stopped_alone() {
        with_host("wasm-job-loop", async |host| {
            let limit = Duration::from_millis(400);
            let app = WasmEngine::start_with(&host, GUEST, Some("jobs-idle"), limit).unwrap().unwrap();
            let workers = &app.store.data().outside.as_ref().unwrap().workers;
            let began = Instant::now();
            let stuck = workers.run(b"loop".to_vec());
            // Running when the other's time is up, but not for as long.
            std::thread::sleep(limit / 2);
            let slow = workers.run(b"wait 300".to_vec());
            let why = stuck.await.unwrap().unwrap_err();
            assert!(why.starts_with("stopped: one call into it ran for more than 0.4 s"), "{why}");
            assert!(began.elapsed() >= limit);
            assert_eq!(slow.await.unwrap(), Ok(b"waited".to_vec()));
            assert_eq!(workers.run(b"double ab".to_vec()).await.unwrap(), Ok(b"abab".to_vec()));
        })
        .await;
    }

    /// Instances share the app's memory limit, and give theirs back.
    #[tokio::test]
    async fn workers_memory_is_the_apps() {
        with_host("wasm-job-memory", async |host| {
            let app = WasmEngine::start_with(&host, GUEST, Some("jobs-idle"), CALL_LIMIT).unwrap().unwrap();
            let used = || app.shared.used.0[0].load(Ordering::Relaxed);
            let before = used();
            let workers = &app.store.data().outside.as_ref().unwrap().workers;
            // As much as there is, then a panic: the worker's memory goes with it.
            let why = workers.run(b"memory".to_vec()).await.unwrap().unwrap_err();
            assert!(why.contains("unreachable"), "{why}");
            assert_eq!(used(), before);
            assert_eq!(workers.run(b"double a".to_vec()).await.unwrap(), Ok(b"aa".to_vec()));
            assert!(used() > before);
        })
        .await;
    }
}
