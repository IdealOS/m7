//! `devd --repo DIR [--node PATH] [--socket PATH]`: run the `dev` service for the
//! desktop `tools/run-hosted` starts on a Mac, with the repository at `DIR`.
//! Not for the device: it writes into the source tree it's given.

use std::path::PathBuf;

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "devd", flags: &[], values: &[("--repo", "DIR"), ("--node", "PATH")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let repo = args.path("--repo");
    let node = args.path("--node").unwrap_or_else(|| PathBuf::from("node"));
    let Some(repo) = repo else {
        args.fail("which repository? (--repo)");
    };
    if !repo.join("tools/ui-save.ts").is_file() {
        eprintln!("devd: {} has no tools/ui-save.ts; --repo is the idealos repository", repo.display());
        std::process::exit(2);
    }
    service::run("devd", async move {
        let bus = service::connect_and_claim(socket, protocol::dev::SERVICE).await?;
        log::info!("devd: serving dev for {}", repo.display());
        devd::serve(bus, devd::Dev { repo, node }).await
    });
}
