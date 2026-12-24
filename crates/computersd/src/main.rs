//! `computersd [--socket PATH] [--state DIR]`: run the `computers` service, which lets
//! the user's other computers control this one while it's on in Settings. Whether it's
//! on and which computers are allowed are kept in DIR/computers.json; this computer's
//! key is kept in secretsd.

use std::path::PathBuf;

use bus_client::service;
use computersd::Config;

const USAGE: &str = "usage: computersd [--socket PATH] [--state DIR]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| {
            args.next().map(PathBuf::from).unwrap_or_else(|| {
                service::usage_error("computersd", &format!("{flag} needs a value"), USAGE)
            })
        };
        match arg.as_str() {
            "--socket" => socket = Some(value("--socket")),
            "--state" => state_dir = Some(value("--state")),
            other => service::usage_error("computersd", &format!("unknown argument {other}"), USAGE),
        }
    }
    let config = Config::new(state_dir.unwrap_or_else(default_state_dir));
    if let Err(e) = std::fs::create_dir_all(&config.state_dir) {
        log::warn!("computersd: couldn't make {}: {e}", config.state_dir.display());
    }
    service::run("computersd", async move {
        let bus = service::connect_and_claim(socket, protocol::computers::SERVICE).await?;
        log::info!("computersd: serving computers");
        computersd::serve(bus, config).await
    });
}

/// `/data/computers` on the device, else under the user's state directory.
fn default_state_dir() -> PathBuf {
    if cfg!(target_os = "linux") && std::path::Path::new("/data/etc").is_dir() {
        return "/data/computers".into();
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("idealos/computers")
}
