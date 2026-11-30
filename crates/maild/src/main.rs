//! `maild [--fake] [--socket PATH]`: run the `mail` service, syncing the Gmail
//! account whose sign-in is kept in secretsd, or with `--fake` a pretend account
//! for development.

use std::path::PathBuf;
use std::sync::Arc;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut socket: Option<PathBuf> = None;
    let mut fake = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--fake" => fake = true,
            other => {
                eprintln!("maild: unknown argument {other}\nusage: maild [--fake] [--socket PATH]");
                std::process::exit(2);
            }
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let local = tokio::task::LocalSet::new();
    let result = local.block_on(&runtime, async move {
        let source = if fake {
            log::info!("maild: using a pretend account (--fake)");
            maild::Source::Fake(Arc::new(maild::fake::Fake::sample()))
        } else {
            maild::Source::Google
        };
        let bus = match &socket {
            Some(path) => bus_client::Client::connect(path).await,
            None => bus_client::Client::connect_default().await,
        }
        .map_err(|e| format!("cannot reach the bus: {e}"))?;
        bus.claim(protocol::mail::SERVICE).await.map_err(|e| format!("cannot claim mail: {e}"))?;
        log::info!("maild: serving mail");
        maild::serve(bus, source).await?;
        Err::<(), String>("the bus closed the connection".into())
    });
    if let Err(e) = result {
        log::error!("maild: {e}");
        std::process::exit(1);
    }
}
