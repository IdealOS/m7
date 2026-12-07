//! What every service built on the bus shares: building errors, reading params and
//! writing results ([`error`], [`bad_request`], [`parse`], [`to_value`]), and the
//! start-up and shut-down a service's `main` goes through ([`init_logging`],
//! [`run`], [`connect_and_claim`], [`usage_error`]).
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

/// Connects to the bus at `socket`, or the connection session handed this process,
/// or the default socket, and claims `name` on it.
pub async fn connect_and_claim(socket: Option<PathBuf>, name: &str) -> Result<Client, String> {
    let bus = match &socket {
        Some(path) => Client::connect(path).await,
        None => Client::connect_default().await,
    }
    .map_err(|e| format!("cannot reach the bus: {e}"))?;
    bus.claim(name).await.map_err(|e| format!("cannot claim {name}: {e}"))?;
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
