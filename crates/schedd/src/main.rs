//! `schedd [--socket PATH] [--state DIR]`: run the `sched` service, waking apps
//! at the times they ask for. Wakeups are kept in DIR/wakeups.json.

use std::path::PathBuf;

use bus_client::service;
use schedd::{Config, Store};

const USAGE: &str = "usage: schedd [--socket PATH] [--state DIR]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| {
            args.next()
                .map(PathBuf::from)
                .unwrap_or_else(|| service::usage_error("schedd", &format!("{flag} needs a value"), USAGE))
        };
        match arg.as_str() {
            "--socket" => socket = Some(value("--socket")),
            "--state" => state_dir = Some(value("--state")),
            other => service::usage_error("schedd", &format!("unknown argument {other}"), USAGE),
        }
    }
    let state_dir = state_dir.unwrap_or_else(default_state_dir);
    if let Err(e) = std::fs::create_dir_all(&state_dir) {
        log::warn!("schedd: couldn't make {}: {e}", state_dir.display());
    }
    let store = Store::load(&state_dir.join("wakeups.json"));
    service::run("schedd", async move {
        let bus = service::connect_and_claim(socket, protocol::sched::SERVICE).await?;
        log::info!("schedd: serving sched");
        schedd::serve(bus, store, Config::default()).await
    });
}

/// `/data/sched` on the device, else under the user's state directory.
fn default_state_dir() -> PathBuf {
    if cfg!(target_os = "linux") && std::path::Path::new("/data/etc").is_dir() {
        return "/data/sched".into();
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("idealos/sched")
}
