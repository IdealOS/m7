//! `remoted [--socket PATH] [--state DIR]`: run the `remote` service, opening
//! files on other machines over SSH as documents and writing edits back. The
//! servers and their host keys are kept in DIR/servers.json; the device's key
//! is kept in secretsd.

use std::path::PathBuf;

use bus_client::service;
use remoted::{Config, Servers};

const USAGE: &str = "usage: remoted [--socket PATH] [--state DIR]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| {
            args.next()
                .map(PathBuf::from)
                .unwrap_or_else(|| service::usage_error("remoted", &format!("{flag} needs a value"), USAGE))
        };
        match arg.as_str() {
            "--socket" => socket = Some(value("--socket")),
            "--state" => state_dir = Some(value("--state")),
            other => service::usage_error("remoted", &format!("unknown argument {other}"), USAGE),
        }
    }
    let state_dir = state_dir.unwrap_or_else(default_state_dir);
    if let Err(e) = std::fs::create_dir_all(&state_dir) {
        log::warn!("remoted: couldn't make {}: {e}", state_dir.display());
    }
    let servers = Servers::load(&state_dir.join("servers.json"));
    service::run("remoted", async move {
        let bus = service::connect_and_claim(socket, protocol::remote::SERVICE).await?;
        log::info!("remoted: serving remote");
        remoted::serve(bus, servers, Config::default()).await
    });
}

/// `/data/remote` on the device, else under the user's state directory.
fn default_state_dir() -> PathBuf {
    if cfg!(target_os = "linux") && std::path::Path::new("/data/etc").is_dir() {
        return "/data/remote".into();
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("idealos/remote")
}
