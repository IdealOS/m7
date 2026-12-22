//! `modeld [--socket PATH] [--models DIR] [--threads N]`: run the `model` service.
//!
//! Scanned PDFs are read by ocrs, in `ocr-worker` (beside modeld) at idle
//! priority, with the models `tools/install-ocr-models` puts in DIR: `/data/models`
//! on the device, else `~/.local/share/idealos/models`. Until they're there,
//! scanned PDFs wait, unrecorded, and are read once they are (after a restart).
//!
//! `chat` runs the language model in DIR/llm (the first `.gguf` there) in
//! `llm-worker`, which opens libidealos-llm: beside modeld if it's there (a Mac
//! build), else the system's.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;

const USAGE: &str = "usage: modeld [--socket PATH] [--models DIR] [--threads N]";

/// Where the models are on the device.
const DEVICE_MODELS: &str = "/data/models";

/// The models directory when none is given: the device's, or one in the user's
/// data directory away from it.
fn default_models() -> PathBuf {
    let device = PathBuf::from(DEVICE_MODELS);
    if device.is_dir() || std::path::Path::new("/data").is_dir() {
        return device;
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    data.map(|d| d.join("idealos/models")).unwrap_or(device)
}

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut models: Option<PathBuf> = None;
    let mut threads = 2;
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
            "--models" => {
                models =
                    Some(args.next().map(PathBuf::from).unwrap_or_else(|| {
                        service::usage_error("modeld", "--models needs a directory", USAGE)
                    }))
            }
            "--threads" => {
                threads = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or_else(|| service::usage_error("modeld", "--threads needs a number", USAGE))
            }
            other => service::usage_error("modeld", &format!("unknown argument {other}"), USAGE),
        }
    }
    let here = std::env::current_exe().ok().and_then(|me| Some(me.parent()?.to_path_buf()));
    let beside = |name: &str| here.as_ref().map(|d| d.join(name)).unwrap_or_else(|| PathBuf::from(name));
    let models = models.unwrap_or_else(default_models);
    let ocr = modeld::ocr::Ocrs {
        worker: beside("ocr-worker"),
        models: models.clone(),
        threads,
        memory: modeld::ocr::WORKER_MEMORY,
        hold: Default::default(),
    };
    let library = Some(beside(modeld::llm::LIBRARY))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(modeld::llm::SYSTEM_LIBRARY));
    let llm = modeld::llm::WorkerSpec { program: beside("llm-worker"), library, models };
    let config = modeld::Config { ocr: Arc::new(ocr), llm: Some(llm), install: Some(Default::default()) };
    service::run("modeld", async move {
        let bus = service::connect_and_claim(socket, protocol::model::SERVICE).await?;
        log::info!("modeld: serving model");
        modeld::serve(bus, config).await
    });
}
