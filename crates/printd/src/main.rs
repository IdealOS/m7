//! `printd [--worker PROGRAM] [--page-worker PROGRAM] [--no-find] [--socket PATH]`: run the `print` service.
//!
//! Documents are drawn by `pdf-worker`, and apps' pages made into PDFs by `page-worker`,
//! from beside printd's own program unless `--worker` and `--page-worker` say where. `--no-find` doesn't look for printers on the network.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::Path;
use std::sync::Arc;

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec {
    program: "printd",
    flags: &["--no-find"],
    values: &[("--worker", "PROGRAM"), ("--page-worker", "PROGRAM")],
};

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_owned)).unwrap_or_default();
    let mut config = printd::Config::new(
        args.path("--worker").unwrap_or_else(|| dir.join("pdf-worker")),
        args.path("--page-worker").unwrap_or_else(|| dir.join("page-worker")),
    );
    if args.flag("--no-find") {
        config.find = Arc::new(|| Ok(Vec::new()));
    }
    service::run("printd", async move {
        let bus = service::connect_and_claim(socket, protocol::print::SERVICE).await?;
        log::info!("printd: serving print");
        printd::serve(bus, config).await
    });
}
