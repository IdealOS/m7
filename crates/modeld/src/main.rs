//! `modeld [--socket PATH]`: run the `model` service.
//!
//! It runs at idle priority. Until an OCR engine is chosen and installed, it reads
//! no pages: scanned PDFs wait, unrecorded, and are read once an engine is there.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;

const USAGE: &str = "usage: modeld [--socket PATH]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => {
                socket = Some(
                    args.next()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| service::usage_error("modeld", "--socket needs a path", USAGE)),
                )
            }
            other => service::usage_error("modeld", &format!("unknown argument {other}"), USAGE),
        }
    }
    modeld::idle_priority();
    let config = modeld::Config { ocr: Arc::new(modeld::NoEngine("no OCR engine is installed yet".into())) };
    service::run("modeld", async move {
        let bus = service::connect_and_claim(socket, protocol::model::SERVICE).await?;
        log::info!("modeld: serving model");
        modeld::serve(bus, config).await
    });
}
