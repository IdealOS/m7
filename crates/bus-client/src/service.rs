//! What every service built on the bus shares: building errors, reading params and
//! writing results ([`error`], [`bad_request`], [`parse`], [`to_value`]), storing
//! a blob ([`put_blob`]), waiting for a service it needs ([`wait_for_service`],
//! [`is_up`]), and the start-up and shut-down a service's `main` goes through
//! ([`init_logging`], [`run`], [`run_then`], [`connect_and_claim`], [`usage_error`]).
//!
//! A service's `main`, once it has read its arguments:
//!
//! ```no_run
//! # let socket = None;
//! bus_client::service::init_logging();
//! bus_client::service::run("exampled", async move {
//!     let bus = bus_client::service::connect_and_claim(socket, "example").await?;
//!     log::info!("exampled: serving example");
//!     # drop(bus);
//!     Ok(()) // in a real service: serve(bus).await, which returns once the bus closes
//! });
//! ```

use std::future::Future;
use std::path::PathBuf;

use protocol::bus::{BusError, code};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::Client;

/// How long [`wait_for_service`] waits between looks, at first and at most.
const WAIT_FIRST: std::time::Duration = std::time::Duration::from_millis(100);
const WAIT_MOST: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether a service has claimed `name` on the bus.
pub async fn is_up(bus: &Client, name: &str) -> Result<bool, String> {
    bus.list()
        .await
        .map(|l| l.services.contains_key(name))
        .map_err(|e| format!("the bus wouldn't list services: {e}"))
}

/// Wait until a service has claimed `name`, looking less often as it goes,
/// for as long as it takes. session starts every service at once, so at boot
/// or after a deploy one may be up before a service it needs. `program` names
/// the waiter in the log, which says so once.
pub async fn wait_for_service(bus: &Client, program: &str, name: &str) -> Result<(), String> {
    let mut wait = WAIT_FIRST;
    let mut said = false;
    while !is_up(bus, name).await? {
        if !said {
            log::info!("{program}: {name} isn't up yet; waiting for it");
            said = true;
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(WAIT_MOST);
    }
    if said {
        log::info!("{program}: {name} is up");
    }
    Ok(())
}

/// A [`BusError`] with this code and message.
pub fn error(code: &str, message: impl Into<String>) -> BusError {
    BusError { code: code.into(), message: message.into() }
}

/// A `bad_request` [`BusError`]: the params or the request itself make no sense.
pub fn bad_request(message: impl Into<String>) -> BusError {
    error(code::BAD_REQUEST, message)
}

/// A request's params as `T`, or a `bad_request` saying why they aren't one.
pub fn parse<T: DeserializeOwned>(params: Value) -> Result<T, BusError> {
    serde_json::from_value(params).map_err(|e| bad_request(format!("bad params: {e}")))
}

/// A result (or params) as JSON. Our protocol types always serialize, so a failure
/// here is a bug, not something to answer with.
pub fn to_value(v: impl Serialize) -> Value {
    serde_json::to_value(v).expect("bus values serialize")
}

/// Logs to stderr at `info` unless `RUST_LOG` says otherwise.
pub fn init_logging() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
}

/// Says what was wrong with the command line, and the usage line, and exits 2.
pub fn usage_error(program: &str, problem: &str, usage: &str) -> ! {
    eprintln!("{program}: {problem}\n{usage}");
    std::process::exit(2);
}

/// This program's name: its file's, such as `maild`.
fn program() -> String {
    let exe = std::env::current_exe().ok();
    exe.as_deref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Connects to the bus at `socket`, or the connection session handed this process,
/// or the default socket, and claims `name` on it. From then on the connection
/// answers `health` ([`protocol::health`]) for the service.
pub async fn connect_and_claim(socket: Option<PathBuf>, name: &str) -> Result<Client, String> {
    let bus = match &socket {
        Some(path) => Client::connect(path).await,
        None => Client::connect_default().await,
    }
    .map_err(|e| format!("cannot reach the bus: {e}"))?;
    bus.claim(name).await.map_err(|e| format!("cannot claim {name}: {e}"))?;
    bus.answer_health(&program());
    Ok(bus)
}

/// Runs a service's `serve` future on a current-thread runtime (inside a
/// `LocalSet`, so `spawn_local` works too) and exits. A service serves until the
/// bus goes away or it's asked to stop, so this never returns.
///
/// - The bus closed the connection, or `serve` failed: logged, exit 1.
/// - SIGTERM or SIGINT (session stopping it, a deploy replacing it, Ctrl-C): the
///   service stops where it is. `serve` and the tasks it spawned are dropped,
///   which runs what their values do when dropped (a database closes its file, a worker process is ended, a
///   temporary file goes), and it exits 0. Before, the signal killed it outright,
///   and none of that ran.
pub fn run(program: &str, serve: impl Future<Output = Result<(), String>>) -> ! {
    run_then(program, serve, || {})
}

/// [`run`], with something to do once `serve` has been dropped and before the
/// exit, when the service was asked to stop: for what dropping can't do, such as
/// waiting for another thread to put a device away. session kills a service two
/// seconds after asking it to stop, so it has less than that.
pub fn run_then(program: &str, serve: impl Future<Output = Result<(), String>>, stopped: impl FnOnce()) -> ! {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let local = tokio::task::LocalSet::new();
    let code = match local.block_on(&runtime, until_asked_to_stop(serve)) {
        Ended::Served(Ok(())) => {
            log::error!("{program}: the bus closed the connection");
            1
        }
        Ended::Served(Err(why)) => {
            log::error!("{program}: {why}");
            1
        }
        Ended::Asked(signal) => {
            // The tasks it spawned hold things too (a worker process, an open
            // file): drop them where they wait. Work on other threads gets a
            // moment to finish, and no longer.
            drop(local);
            runtime.shutdown_timeout(STOP_WAIT);
            stopped();
            log::info!("{program}: stopped ({signal})");
            0
        }
    };
    std::process::exit(code);
}

/// How long a stopping service waits for work on its other threads (a query, a
/// file being written) before it exits anyway. session allows two seconds in all.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// How a service's run ended.
#[derive(Debug, PartialEq)]
enum Ended {
    /// `serve` returned.
    Served(Result<(), String>),
    /// A signal asked it to stop; `serve` has been dropped.
    Asked(&'static str),
}

/// `serve`, until it returns or a signal asks the process to stop, whichever is
/// first. If the signals can't be listened for, `serve` runs as it would without.
async fn until_asked_to_stop(serve: impl Future<Output = Result<(), String>>) -> Ended {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt()))
    else {
        return Ended::Served(serve.await);
    };
    tokio::select! {
        served = serve => Ended::Served(served),
        _ = term.recv() => Ended::Asked("SIGTERM"),
        _ = int.recv() => Ended::Asked("SIGINT"),
    }
}

/// Gives memory freed in every one of glibc's arenas back to the system. glibc keeps
/// what a thread frees for that thread's next needs, however long that is, so a
/// service that has read something big holds it from then on. Walks all of the
/// heap, so it's for when a service has nothing to do. Nothing elsewhere than glibc.
pub fn trim_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim only releases memory already freed.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Stores `bytes` as a blob in db, through `bus`; its hash. The bytes go as a
/// passed descriptor, so a big picture never travels as JSON.
pub async fn put_blob(bus: &Client, bytes: Vec<u8>) -> Result<String, String> {
    let fd = tokio::task::spawn_blocking(move || memory_file(&bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("a file for the blob: {e}"))?;
    let reply = bus
        .request_with(protocol::db::SERVICE, protocol::db::method::PUT_BLOB, Value::Null, vec![fd], None)
        .await
        .map_err(|e| format!("db: {e}"))?;
    reply.result["hash"].as_str().map(str::to_owned).ok_or_else(|| "db's put_blob gave no hash".into())
}

/// Let `app` read the stored blob `hash` for the next `keep_ms`: an app reads a
/// blob only through a document it may read, so it's kept as a cached copy for
/// the app's own `App` document, which every app may read. An app that isn't
/// installed (in app-shot) has none, and is left as it is.
pub async fn share_blob(bus: &Client, hash: &str, app: &str, keep_ms: i64) -> Result<(), String> {
    use protocol::db::{CacheBlobParams, DocsResult, method};
    let ask = async |m: &str, params: Value| {
        bus.request(protocol::db::SERVICE, m, params).await.map_err(|e| format!("db: {e}"))
    };
    let query = serde_json::json!({"type": "App", "where": {"id": app}, "fields": ["id"], "limit": 1});
    let found = ask(method::QUERY, query).await?;
    let Some(doc) = parse::<DocsResult>(found).map_err(|e| e.message)?.docs.into_iter().next() else {
        return Ok(());
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let keep = CacheBlobParams { hash: hash.into(), doc: doc.id, expires: now + keep_ms };
    ask(method::CACHE_BLOB, to_value(keep)).await.map(|_| ())
}

/// A file holding `bytes`, read from the start, with no path: a memfd on
/// Linux; on macOS, which has no memfd, a temporary file removed at once.
pub fn memory_file(bytes: &[u8]) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::io::{Seek, Write};
    #[cfg(target_os = "linux")]
    let mut file = {
        use std::os::fd::FromRawFd;
        // SAFETY: memfd_create takes a NUL-terminated name and returns a new
        // descriptor (or -1), which the File then owns.
        let fd = unsafe { libc::memfd_create(c"blob".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        unsafe { std::fs::File::from_raw_fd(fd) }
    };
    #[cfg(not(target_os = "linux"))]
    let mut file = {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blob-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
        std::fs::remove_file(&path)?;
        f
    };
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct Params {
        n: u32,
    }

    #[test]
    fn parse_reads_params_or_says_why_not() {
        assert_eq!(parse::<Params>(serde_json::json!({"n": 3})), Ok(Params { n: 3 }));
        let e = parse::<Params>(serde_json::json!({"n": "three"})).unwrap_err();
        assert_eq!(e.code, code::BAD_REQUEST);
        assert!(e.message.starts_with("bad params: "), "{}", e.message);
    }

    /// Set when dropped: stands for what a service's values do when they go.
    struct PutAway(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for PutAway {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn a_stop_signal_ends_the_service_and_drops_what_it_held() {
        let put_away = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let held = PutAway(put_away.clone());
        let serve = async move {
            let _held = held;
            std::future::pending::<Result<(), String>>().await
        };
        let running = tokio::spawn(until_asked_to_stop(serve));
        // Let it start listening before the signal is sent: one sent earlier would
        // end the test's process.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!running.is_finished());
        // SAFETY: raise(3) sends this process a signal tokio is now listening for.
        unsafe { libc::raise(libc::SIGTERM) };
        assert_eq!(running.await.unwrap(), Ended::Asked("SIGTERM"));
        assert!(put_away.load(std::sync::atomic::Ordering::SeqCst), "dropped, so its values were put away");
    }

    #[tokio::test]
    async fn a_service_that_returns_ends_as_it_did_before() {
        assert_eq!(until_asked_to_stop(async { Ok(()) }).await, Ended::Served(Ok(())));
        let failed = until_asked_to_stop(async { Err("cannot claim x".to_owned()) }).await;
        assert_eq!(failed, Ended::Served(Err("cannot claim x".into())));
    }

    #[test]
    fn errors_carry_their_code() {
        assert_eq!(
            error("not_found", "no such thing"),
            BusError { code: "not_found".into(), message: "no such thing".into() }
        );
        assert_eq!(bad_request("no").code, code::BAD_REQUEST);
    }
}
