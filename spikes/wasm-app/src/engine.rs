//! Runs a WebAssembly component app: `app_host::runtime`'s loop, with a guest's
//! `start` and `dispatch` where that one has QuickJS.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
#[cfg(feature = "compile")]
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bus_client::{CallError, Client};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

wasmtime::component::bindgen!({ world: "app", path: "wit" });

/// How often a running guest's deadline moves on, and how many of those it gets.
const TICK: Duration = Duration::from_millis(100);
const TICKS: u64 = 100;

struct Event {
    id: u64,
    kind: &'static str,
    data: String,
}

struct Host {
    bus: Client,
    events: mpsc::UnboundedSender<Event>,
    timers: BTreeSet<(Instant, u64)>,
    timer_due: HashMap<u64, Instant>,
    tasks: HashMap<u64, JoinHandle<()>>,
    exit: Option<i32>,
    limits: StoreLimits,
}

pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64() * 1000.0
}

/// As app-host's own (private there).
fn error_json(e: &CallError) -> String {
    let message = match e {
        CallError::Bus(b) => b.message.clone(),
        other => other.to_string(),
    };
    json!({"code": e.code(), "message": message}).to_string()
}

impl idealos::app::host::Host for Host {
    fn log(&mut self, level: String, message: String) {
        match level.as_str() {
            "error" => log::error!("{message}"),
            "warn" => log::warn!("{message}"),
            "debug" => log::debug!("{message}"),
            _ => log::info!("{message}"),
        }
    }

    fn set_timer(&mut self, id: u64, ms: f64) {
        let due = Instant::now() + Duration::from_secs_f64(ms.clamp(0.0, 1e12) / 1000.0);
        if let Some(old) = self.timer_due.insert(id, due) {
            self.timers.remove(&(old, id));
        }
        self.timers.insert((due, id));
    }

    fn clear_timer(&mut self, id: u64) {
        if let Some(due) = self.timer_due.remove(&id) {
            self.timers.remove(&(due, id));
        }
    }

    fn request(&mut self, id: u64, to: String, method: String, params: String) {
        let (bus, events) = (self.bus.clone(), self.events.clone());
        let task = tokio::task::spawn_local(async move {
            let params: Value = serde_json::from_str(&params).unwrap_or_default();
            let _ = events.send(match bus.request(&to, &method, params).await {
                Ok(v) => Event { id, kind: "ok", data: v.to_string() },
                Err(e) => Event { id, kind: "err", data: error_json(&e) },
            });
        });
        self.tasks.insert(id, task);
    }

    fn stream(&mut self, id: u64, to: String, method: String, params: String) {
        let (bus, events) = (self.bus.clone(), self.events.clone());
        let task = tokio::task::spawn_local(async move {
            let params: Value = serde_json::from_str(&params).unwrap_or_default();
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
                    None => Event { id, kind: "end", data: String::new() },
                };
                let last = event.kind != "part";
                let _ = events.send(event);
                if last {
                    break;
                }
            }
        });
        self.tasks.insert(id, task);
    }

    fn cancel(&mut self, id: u64) {
        if let Some(task) = self.tasks.remove(&id) {
            task.abort();
        }
    }

    fn exit(&mut self, code: i32) {
        self.exit = Some(code);
    }

    fn now(&mut self) -> f64 {
        now_ms()
    }
}

/// The engine every app and the compiler share: compiled code only loads into an
/// engine set up like the one that made it.
pub fn engine(#[allow(unused)] parallel: bool) -> wasmtime::Result<Engine> {
    let mut config = Config::new();
    config.epoch_interruption(true);
    config.with_custom_code_memory(Some(std::sync::Arc::new(Protect)));
    #[cfg(feature = "compile")]
    config.parallel_compilation(parallel);
    Engine::new(&config)
}

/// Makes compiled code executable. Wasmtime does it itself for memory it mapped,
/// but a component can only be mapped by path (`deserialize_file`; just modules
/// have `deserialize_open_file`), and an app gets a descriptor from db, not a path.
/// So [`map`] maps it, and this is what's left for Wasmtime to ask for.
struct Protect;

impl Protect {
    fn set(ptr: *const u8, len: usize, prot: i32) -> wasmtime::Result<()> {
        // SAFETY: Wasmtime passes the page-aligned range of its own code.
        if unsafe { libc::mprotect(ptr.cast_mut().cast(), len, prot) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
}

impl wasmtime::CustomCodeMemory for Protect {
    fn required_alignment(&self) -> usize {
        // SAFETY: sysconf has no preconditions.
        unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
    }
    fn publish_executable(&self, ptr: *const u8, len: usize) -> wasmtime::Result<()> {
        // Compiled files' code is mapped from page cache, coherent since it was
        // written as data long before; code compiled just now is flushed here.
        #[cfg(target_arch = "aarch64")]
        // SAFETY: reads nothing; cleans the caches over Wasmtime's own code.
        unsafe {
            clear_cache(ptr, ptr.add(len));
        }
        Protect::set(ptr, len, libc::PROT_READ | libc::PROT_EXEC)
    }
    fn unpublish_executable(&self, ptr: *const u8, len: usize) -> wasmtime::Result<()> {
        Protect::set(ptr, len, libc::PROT_READ | libc::PROT_WRITE)
    }
}

#[cfg(target_arch = "aarch64")]
unsafe extern "C" {
    #[link_name = "__clear_cache"]
    fn clear_cache(start: *const u8, end: *const u8);
}

/// Maps `file` read-only, for good (an app runs one component until it ends).
fn map(file: &File) -> wasmtime::Result<std::ptr::NonNull<[u8]>> {
    use std::os::fd::AsRawFd;
    let len = file.metadata()?.len() as usize;
    // SAFETY: a new private mapping of a file we hold open.
    let at = unsafe {
        libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, file.as_raw_fd(), 0)
    };
    if at == libc::MAP_FAILED {
        return Err(std::io::Error::last_os_error().into());
    }
    let at = std::ptr::NonNull::new(at.cast::<u8>()).ok_or_else(|| wasmtime::format_err!("mapped at 0"))?;
    Ok(std::ptr::NonNull::slice_from_raw_parts(at, len))
}

/// The component in `file`: mapped if it's compiled already (Wasmtime's compiled
/// files are ELF), and compiled now if not.
pub fn load(engine: &Engine, file: File) -> wasmtime::Result<Component> {
    let mut magic = [0u8; 4];
    std::os::unix::fs::FileExt::read_exact_at(&file, &mut magic, 0)?;
    if &magic == b"\x7fELF" {
        // SAFETY: the spike only loads files it compiled itself, and blobs don't change.
        return unsafe { Component::deserialize_raw(engine, map(&file)?) };
    }
    #[cfg(feature = "compile")]
    {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut { file }, &mut bytes)?;
        Component::new(engine, bytes)
    }
    #[cfg(not(feature = "compile"))]
    Err(wasmtime::format_err!("not compiled, and built without the compiler"))
}

/// Runs the app in `file` until nothing is pending; its exit code.
pub async fn run(bus: Client, file: File, app: Option<&str>) -> wasmtime::Result<i32> {
    let t = Instant::now();
    let engine = engine(true)?;
    let made = t.elapsed();
    let component = load(&engine, file)?;
    let loaded = t.elapsed();
    let mut linker = Linker::new(&engine);
    App::add_to_linker::<_, HasSelf<_>>(&mut linker, |h: &mut Host| h)?;
    let (events, mut queue) = mpsc::unbounded_channel();
    let host = Host {
        bus,
        events,
        timers: BTreeSet::new(),
        timer_due: HashMap::new(),
        tasks: HashMap::new(),
        exit: None,
        limits: StoreLimitsBuilder::new().memory_size(app_host::runtime::MEMORY_LIMIT).build(),
    };
    let mut store = Store::new(&engine, host);
    store.limiter(|h| &mut h.limits);
    store.set_epoch_deadline(TICKS);
    let guest = App::instantiate(&mut store, &component, &linker)?;
    log::info!(
        "wasm: engine {:.1} ms, load {:.1} ms, instantiate {:.1} ms",
        made.as_secs_f64() * 1e3,
        (loaded - made).as_secs_f64() * 1e3,
        (t.elapsed() - loaded).as_secs_f64() * 1e3
    );
    let ticker = engine.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(TICK);
            ticker.increment_epoch();
        }
    });
    guest.call_start(&mut store, app)?;
    loop {
        let host = store.data_mut();
        if let Some(code) = host.exit {
            return Ok(code);
        }
        if host.timers.is_empty() && host.tasks.is_empty() && queue.is_empty() {
            return Ok(0);
        }
        let next = host.timers.first().map(|(t, _)| *t);
        let due = async {
            match next {
                Some(t) => tokio::time::sleep_until(t.into()).await,
                None => std::future::pending().await,
            }
        };
        let mut ready = Vec::new();
        tokio::select! {
            event = queue.recv() => ready.extend(event),
            () = due => {}
        }
        while let Ok(event) = queue.try_recv() {
            ready.push(event);
        }
        let now = Instant::now();
        let host = store.data_mut();
        while let Some(&(t, id)) = host.timers.first()
            && t <= now
        {
            host.timers.remove(&(t, id));
            host.timer_due.remove(&id);
            ready.push(Event { id, kind: "timer", data: String::new() });
        }
        for event in ready {
            if matches!(event.kind, "ok" | "err" | "end") {
                store.data_mut().tasks.remove(&event.id);
            }
            store.set_epoch_deadline(TICKS);
            guest.call_dispatch(&mut store, event.id, event.kind, &event.data)?;
        }
    }
}

/// Compiles `from` (a component or a core module), writing the compiled code to
/// `to`; how long compiling took, and the sizes.
#[cfg(feature = "compile")]
pub fn compile(from: &Path, to: Option<&Path>, parallel: bool) -> wasmtime::Result<String> {
    let bytes = std::fs::read(from)?;
    let engine = engine(parallel)?;
    let t = Instant::now();
    // The byte after the version tells a component from a module.
    let out = if bytes.get(6) == Some(&1) {
        Component::new(&engine, &bytes)?.serialize()?
    } else {
        wasmtime::Module::new(&engine, &bytes)?.serialize()?
    };
    let took = t.elapsed();
    if let Some(to) = to {
        std::fs::write(to, &out)?;
    }
    Ok(format!(
        "COMPILE {} {} bytes -> {} bytes in {:.0} ms ({})",
        from.file_name().unwrap_or_default().display(),
        bytes.len(),
        out.len(),
        took.as_secs_f64() * 1e3,
        if parallel { "all cores" } else { "one core" }
    ))
}
