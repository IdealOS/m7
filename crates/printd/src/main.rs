//! `printd [--worker PROGRAM] [--page-worker PROGRAM] [--no-find] [--socket PATH]`: run the `print` service.
//!
//! Documents are drawn by `pdf-worker`, and apps' pages made into PDFs by `page-worker`,
//! from beside printd's own program unless `--worker` and `--page-worker` say where. `--no-find` doesn't look for printers on the network.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bus_client::service;

const USAGE: &str = "usage: printd [--worker PROGRAM] [--page-worker PROGRAM] [--no-find] [--socket PATH]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_owned)).unwrap_or_default();
    let mut config = printd::Config::new(dir.join("pdf-worker"), dir.join("page-worker"));
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--worker" => config.worker = args.next().map(PathBuf::from).unwrap_or(config.worker),
            "--page-worker" => {
                config.page_worker = args.next().map(PathBuf::from).unwrap_or(config.page_worker);
            }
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
