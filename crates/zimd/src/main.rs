//! `zimd [--socket PATH] [--dir DIR]`: run the `zim` service, for the ZIM
//! archives in DIR (by default `~/.local/share/idealos/zim`; the device's
//! session.conf says `/data/zim`). Its helper, `zim-worker`, is found beside it.

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;
use zimd::Zimd;

const USAGE: &str = "usage: zimd [--socket PATH] [--dir DIR]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--dir" => dir = args.next().map(PathBuf::from),
            other => service::usage_error("zimd", &format!("unknown argument {other}"), USAGE),
        }
    }
    let Some(dir) =
        dir.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/idealos/zim")))
    else {
        service::usage_error("zimd", "no --dir, and no HOME to find one in", USAGE);
    };
    let Some(worker) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("zim-worker")))
    else {
        service::usage_error("zimd", "can't find its own program", USAGE);
    };
    if !worker.is_file() {
        log::warn!("zimd: no {} beside zimd, so no article can be shown", worker.display());
    }
    let sandboxed = std::env::var_os("IDEALOS_NO_SANDBOX").is_none();
    let tree: zimd::Tree = Arc::new(move |html| zimd::worker::run(&worker, html, sandboxed));
    service::run("zimd", async move {
        let bus = service::connect_and_claim(socket, protocol::zim::SERVICE).await?;
        log::info!("zimd: serving the archives in {}", dir.display());
        zimd::serve(bus, Zimd::new(dir, tree)).await
    });
}
