//! `maild [--fake] [--socket PATH]`: run the `mail` service, syncing the Gmail
//! account whose sign-in is kept in secretsd, or with `--fake` a pretend account
//! for development.

use std::path::PathBuf;

use bus_client::service;
use std::sync::Arc;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut fake = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--fake" => fake = true,
            other => {
                service::usage_error(
                    "maild",
                    &format!("unknown argument {other}"),
                    "usage: maild [--fake] [--socket PATH]",
                );
            }
        }
    }
    // HTML bodies are read by html-worker, from beside maild's own program.
    if let Some(worker) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("html-worker")))
        && worker.is_file()
    {
        maild::html::set_worker(worker);
    } else {
        log::warn!("maild: no html-worker beside maild, so emails keep only their text");
    }
    // Emails' pictures from the web, when asked for, come through net-fetch,
    // sandboxed, from beside maild too.
    if let Some(net_fetch) =
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("net-fetch")))
        && net_fetch.is_file()
    {
        let sandboxed = std::env::var_os("IDEALOS_NO_SANDBOX").is_none();
        maild::pictures::set_fetch(Arc::new(fetch::helper::NetFetch { program: net_fetch, sandboxed }));
    } else {
        log::warn!("maild: no net-fetch beside maild, so emails' pictures from the web can't be shown");
    }
    service::run("maild", async move {
        let source = if fake {
            log::info!("maild: using a pretend account (--fake)");
            maild::Source::Fake(Arc::new(maild::fake::Fake::sample()))
        } else {
            maild::Source::Google
        };
        let bus = service::connect_and_claim(socket, protocol::mail::SERVICE).await?;
        log::info!("maild: serving mail");
        maild::serve(bus, source).await
    });
}
