//! `feedd [--socket PATH] [--state DIR]`: run the `feed` service, keeping the
//! user's feeds fresh. Its helpers, `net-fetch` and `feed-worker`, are found
//! beside it.

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;
use feedd::engine::{Engine, Read};
use feedd::fetcher::NetFetch;
use feedd::state::State;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--state" => state_dir = args.next().map(PathBuf::from),
            other => service::usage_error(
                "feedd",
                &format!("unknown argument {other}"),
                "usage: feedd [--socket PATH] [--state DIR]",
            ),
        }
    }
    let state_dir = state_dir.unwrap_or_else(default_state_dir);
    if let Err(e) = std::fs::create_dir_all(&state_dir) {
        log::warn!("feedd: couldn't make {}: {e}", state_dir.display());
    }
    let beside = |name: &str| std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(name)));
    let (Some(net_fetch), Some(worker)) = (beside("net-fetch"), beside("feed-worker")) else {
        service::usage_error(
            "feedd",
            "can't find its own program",
            "usage: feedd [--socket PATH] [--state DIR]",
        );
    };
    for helper in [&net_fetch, &worker] {
        if !helper.is_file() {
            log::warn!("feedd: no {} beside feedd, so feeds can't be fetched", helper.display());
        }
    }
    let sandboxed = std::env::var_os("IDEALOS_NO_SANDBOX").is_none();
    let fetch = Arc::new(NetFetch { program: net_fetch, sandboxed });
    let read: Read = Arc::new(move |url, xml| feedd::worker::run_with(&worker, url, xml, sandboxed));
    let state = State::load(&state_dir.join("state.json"));
    service::run("feedd", async move {
        let bus = service::connect_and_claim(socket, protocol::feed::SERVICE).await?;
        let engine = Engine::new(feedd::docs::BusDocs { bus: bus.clone() }, fetch, read, state);
        log::info!("feedd: serving feeds");
        feedd::serve(bus, engine).await
    });
}

/// `/data/feeds` on the device, else under the user's state directory.
fn default_state_dir() -> PathBuf {
    if cfg!(target_os = "linux") && std::path::Path::new("/data/etc").is_dir() {
        return "/data/feeds".into();
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("idealos/feeds")
}
