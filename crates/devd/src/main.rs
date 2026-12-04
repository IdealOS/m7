//! `devd --repo DIR [--node PATH] [--socket PATH]`: run the `dev` service for the
//! desktop `tools/run-hosted` starts on a Mac, with the repository at `DIR`.
//! Not for the device: it writes into the source tree it's given.

use std::path::PathBuf;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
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
                eprintln!("devd: unknown argument {other}\n{usage}");
                std::process::exit(2);
            }
        }
    }
    let Some(repo) = repo else {
        eprintln!("devd: which repository? (--repo)\n{usage}");
        std::process::exit(2);
    };
    if !repo.join("tools/ui-save.ts").is_file() {
        eprintln!("devd: {} has no tools/ui-save.ts; --repo is the idealos repository", repo.display());
        std::process::exit(2);
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let result = runtime.block_on(async move {
        let bus = match &socket {
            Some(path) => bus_client::Client::connect(path).await,
            None => bus_client::Client::connect_default().await,
        }
        .map_err(|e| format!("cannot reach the bus: {e}"))?;
        bus.claim(protocol::dev::SERVICE).await.map_err(|e| format!("cannot claim dev: {e}"))?;
        log::info!("devd: serving dev for {}", repo.display());
        devd::serve(bus, devd::Dev { repo, node }).await?;
        Err::<(), String>("the bus closed the connection".into())
    });
    if let Err(e) = result {
        log::error!("devd: {e}");
        std::process::exit(1);
    }
}
