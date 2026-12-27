//! What every service built on the bus shares: building errors, reading params and
//! writing results ([`error`], [`bad_request`], [`parse`], [`to_value`]), storing
//! a blob ([`put_blob`]), waiting for a service it needs ([`wait_for_service`],
//! [`is_up`]), and the start-up and shut-down a service's `main` goes through
//! ([`init_logging`], [`run`], [`connect_and_claim`], [`usage_error`]).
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
/// bus goes away, so this never returns: it logs why it stopped (the error, or
/// that the bus closed the connection) and exits 1.
pub fn run(program: &str, serve: impl Future<Output = Result<(), String>>) -> ! {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let local = tokio::task::LocalSet::new();
    let why = match local.block_on(&runtime, serve) {
        Ok(()) => "the bus closed the connection".to_owned(),
        Err(e) => e,
    };
    log::error!("{program}: {why}");
    std::process::exit(1);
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

    #[test]
    fn errors_carry_their_code() {
        assert_eq!(
            error("not_found", "no such thing"),
            BusError { code: "not_found".into(), message: "no such thing".into() }
        );
        assert_eq!(bad_request("no").code, code::BAD_REQUEST);
    }
}
