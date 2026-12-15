//! `printd [--worker PROGRAM] [--no-find] [--socket PATH]`: run the `print` service.
//!
//! Documents are drawn by `pdf-worker`, from beside printd's own program unless
//! `--worker` says where. `--no-find` doesn't look for printers on the network.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;

const USAGE: &str = "usage: printd [--worker PROGRAM] [--no-find] [--socket PATH]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("pdf-worker")));
    let mut config = printd::Config::new(beside.unwrap_or_else(|| "pdf-worker".into()));
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--worker" => config.worker = args.next().map(PathBuf::from).unwrap_or(config.worker),
            "--no-find" => config.find = Arc::new(|| Ok(Vec::new())),
            other => service::usage_error("printd", &format!("unknown argument {other}"), USAGE),
        }
    }
    service::run("printd", async move {
        let bus = service::connect_and_claim(socket, protocol::print::SERVICE).await?;
        log::info!("printd: serving print");
        printd::serve(bus, config).await
    });
}
