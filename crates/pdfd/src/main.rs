//! `pdfd [--worker PROGRAM] [--cache-mb N] [--worker-mb N] [--buffers-mb N]
//! [--keep-secs N] [--socket PATH]`:
//! run the `pdf` service.
//!
//! Documents are read by `pdf-worker`, from beside pdfd's own program unless
//! `--worker` says where. `--cache-mb` is how much memory drawn pages may take
//! (64 MB unless told), `--worker-mb` how much address space each worker may use
//! (384 MB), and `--buffers-mb` how much shared memory the pages on screen may
//! take (a sixteenth of the device's, from 128 to 256 MB). `--keep-secs` is how long
//! a file's drawn pages are kept after it's closed (120).
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;

use bus_client::service;

const USAGE: &str = "usage: pdfd [--worker PROGRAM] [--cache-mb N] [--worker-mb N] [--buffers-mb N] [--keep-secs N] [--socket PATH]";

fn main() {
    pdfd::malloc::tune();
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("pdf-worker")));
    let mut config = pdfd::Config::new(beside.unwrap_or_else(|| "pdf-worker".into()));
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--worker" => config.worker = args.next().map(PathBuf::from).unwrap_or(config.worker),
            "--cache-mb" | "--worker-mb" | "--buffers-mb" => {
                let Some(mb) = args.next().and_then(|n| n.parse::<u64>().ok()).filter(|&mb| mb > 0) else {
                    service::usage_error("pdfd", &format!("{arg} takes a number of megabytes"), USAGE);
                };
                match arg.as_str() {
                    "--cache-mb" => config.cache_bytes = (mb * 1024 * 1024) as usize,
                    "--worker-mb" => config.worker_memory = mb * 1024 * 1024,
                    _ => config.buffer_bytes = mb * 1024 * 1024,
                }
            }
            "--keep-secs" => {
                let Some(secs) = args.next().and_then(|n| n.parse().ok()) else {
                    service::usage_error("pdfd", "--keep-secs takes a number of seconds", USAGE);
                };
                config.keep = std::time::Duration::from_secs(secs);
            }
            other => {
                service::usage_error("pdfd", &format!("unknown argument {other}"), USAGE);
            }
        }
    }
    service::run("pdfd", async move {
        let bus = service::connect_and_claim(socket, protocol::pdf::SERVICE).await?;
        log::info!("pdfd: serving pdf");
        pdfd::serve(bus, config).await
    });
}
