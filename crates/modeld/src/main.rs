//! `modeld [--socket PATH] [--models DIR] [--threads N]`: run the `model` service.
//!
//! Scanned PDFs are read by ocrs, in `ocr-worker` (beside modeld) at idle
//! priority, with the models `tools/install-ocr-models` puts in DIR: `/data/models`
//! on the device, else `~/.local/share/moxon/models`. Until they're there,
//! scanned PDFs wait, unrecorded, and are read once they are (after a restart).
//!
//! `chat` runs the language model in DIR/llm (the first `.gguf` there) in
//! `llm-worker`, which opens libmoxon-llm: beside modeld if it's there (a Mac
//! build), else the system's.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};

const SPEC: Spec = Spec { program: "modeld", flags: &[], values: &[("--models", "DIR"), ("--threads", "N")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let threads: usize = args.parsed("--threads", "a number").unwrap_or(2);
    if threads == 0 {
        args.fail("--threads takes a number");
    }
    let models = args.path("--models");
    let here = std::env::current_exe().ok().and_then(|me| Some(me.parent()?.to_path_buf()));
    let beside = |name: &str| here.as_ref().map(|d| d.join(name)).unwrap_or_else(|| PathBuf::from(name));
    let models = models.unwrap_or_else(|| paths::data("models", "models"));
    let ocr = modeld::ocr::Ocrs {
        worker: beside("ocr-worker"),
        models: models.clone(),
        threads,
        memory: modeld::ocr::WORKER_MEMORY,
        hold: Default::default(),
    };
    let library = [
        beside(modeld::llm::LIBRARY),
        modeld::llm::SYSTEM_LIBRARY.into(),
        modeld::llm::OLD_SYSTEM_LIBRARY.into(),
    ]
    .into_iter()
    .find(|p| p.exists())
    .unwrap_or_else(|| PathBuf::from(modeld::llm::SYSTEM_LIBRARY));
    let llm = modeld::llm::WorkerSpec { program: beside("llm-worker"), library, models };
    let config = modeld::Config { ocr: Arc::new(ocr), llm: Some(llm), install: Some(Default::default()) };
    service::run("modeld", async move {
        let bus = service::connect_and_claim(socket, protocol::model::SERVICE).await?;
        log::info!("modeld: serving model");
        modeld::serve(bus, config).await
    });
}
