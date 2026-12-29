//! `chatd-matrix [--socket PATH] [--state DIR] [--html-worker PROGRAM]`: run the `chat-matrix`
//! service for Matrix accounts (see the crate's docs).

// As in lib.rs: the limit is each crate's own, and the image's Rust applies it here too.
#![recursion_limit = "256"]

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};
use chatd_matrix::Config;

const SPEC: Spec =
    Spec { program: "chatd-matrix", flags: &[], values: &[("--state", "DIR"), ("--html-worker", "PROGRAM")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let state = args.path("--state").unwrap_or_else(|| paths::state("chat-matrix"));
    let worker = args.path("--html-worker").or_else(|| {
        let beside = std::env::current_exe().ok()?.with_file_name("html-worker");
        beside.is_file().then_some(beside)
    });
    if worker.is_none() {
        log::warn!("chatd-matrix: no html-worker: messages keep only their text");
    }
    service::run("chatd-matrix", async move {
        let bus = service::connect_and_claim(socket, protocol::chat::MATRIX_SERVICE).await?;
        log::info!("chatd-matrix: serving chat-matrix");
        chatd_matrix::serve(bus, Config { state, worker }).await
    });
}
