//! `pdfd [--worker PROGRAM] [--cache-mb N] [--worker-mb N] [--buffers-mb N] [--socket PATH]`:
//! run the `pdf` service.
//!
//! Documents are read by `pdf-worker`, from beside pdfd's own program unless
//! `--worker` says where. `--cache-mb` is how much memory drawn pages may take
//! (64 MB unless told), `--worker-mb` how much address space each worker may use
//! (384 MB), and `--buffers-mb` how much shared memory the pages on screen may
//! take (256 MB).
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;

const USAGE: &str =
    "usage: pdfd [--worker PROGRAM] [--cache-mb N] [--worker-mb N] [--buffers-mb N] [--socket PATH]";

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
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
                    eprintln!("pdfd: {arg} takes a number of megabytes\n{USAGE}");
                    std::process::exit(2);
                };
                match arg.as_str() {
                    "--cache-mb" => config.cache_bytes = (mb * 1024 * 1024) as usize,
                    "--worker-mb" => config.worker_memory = mb * 1024 * 1024,
                    _ => config.buffer_bytes = mb * 1024 * 1024,
                }
            }
            other => {
                eprintln!("pdfd: unknown argument {other}\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let result = runtime.block_on(async move {
        let bus = match &socket {
            Some(path) => bus_client::Client::connect(path).await,
            None => bus_client::Client::connect_default().await,
        }
        .map_err(|e| format!("cannot reach the bus: {e}"))?;
        bus.claim(protocol::pdf::SERVICE).await.map_err(|e| format!("cannot claim pdf: {e}"))?;
        log::info!("pdfd: serving pdf");
        pdfd::serve(bus, config).await?;
        Err::<(), String>("the bus closed the connection".into())
    });
    if let Err(e) = result {
        log::error!("pdfd: {e}");
        std::process::exit(1);
    }
}
