//! `devd --repo DIR [--node PATH] [--socket PATH]`: run the `dev` service for the
//! desktop `tools/run-hosted` starts on a Mac, with the repository at `DIR`.
//! Not for the device: it writes into the source tree it's given.

use std::path::PathBuf;

use bus_client::service;

fn main() {
    service::init_logging();
    let usage = "usage: devd --repo DIR [--node PATH] [--socket PATH]";
    let mut socket: Option<PathBuf> = None;
    let mut repo: Option<PathBuf> = None;
    let mut node = PathBuf::from("node");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--socket", Some(v)) => socket = Some(v.into()),
            ("--repo", Some(v)) => repo = Some(v.into()),
            ("--node", Some(v)) => node = v.into(),
            (other, _) => {
                service::usage_error("devd", &format!("unknown argument {other}"), usage);
            }
        }
    }
    let Some(repo) = repo else {
        service::usage_error("devd", "which repository? (--repo)", usage);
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
