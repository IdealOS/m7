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

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec {
    program: "pdfd",
    flags: &[],
    values: &[
        ("--worker", "PROGRAM"),
        ("--cache-mb", "N"),
        ("--worker-mb", "N"),
        ("--buffers-mb", "N"),
        ("--keep-secs", "N"),
    ],
};

fn main() {
    pdfd::malloc::tune();
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("pdf-worker")));
    let worker = args.path("--worker").or(beside).unwrap_or_else(|| "pdf-worker".into());
    let mut config = pdfd::Config::new(worker);
    let megabytes = |name: &str| {
        let mb = args.parsed::<u64>(name, "a number of megabytes");
        if mb == Some(0) {
            args.fail(&format!("{name} takes a number of megabytes"));
        }
        mb.map(|mb| mb * 1024 * 1024)
    };
    if let Some(bytes) = megabytes("--cache-mb") {
        config.cache_bytes = bytes as usize;
    }
    if let Some(bytes) = megabytes("--worker-mb") {
        config.worker_memory = bytes;
    }
    if let Some(bytes) = megabytes("--buffers-mb") {
        config.buffer_bytes = bytes;
    }
    if let Some(secs) = args.parsed("--keep-secs", "a number of seconds") {
        config.keep = std::time::Duration::from_secs(secs);
    }
    service::run("pdfd", async move {
        let bus = service::connect_and_claim(socket, protocol::pdf::SERVICE).await?;
        log::info!("pdfd: serving pdf");
        pdfd::serve(bus, config).await
    });
}
