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
