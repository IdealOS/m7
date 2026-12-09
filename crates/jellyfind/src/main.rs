//! `jellyfind [--fake] [--socket PATH]`: run the `jellyfin` service, keeping the
//! library of the Jellyfin server signed in to as documents, or with `--fake` a
//! pretend server's (any address, user `demo`, password `demo`) for development.

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut fake = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--fake" => fake = true,
            other => service::usage_error(
                "jellyfind",
                &format!("unknown argument {other}"),
                "usage: jellyfind [--fake] [--socket PATH]",
            ),
        }
    }
    service::run("jellyfind", async move {
        let api: Arc<dyn jellyfind::api::Api> = if fake {
            log::info!("jellyfind: using a pretend server (--fake)");
            Arc::new(jellyfind::fake::Fake::sample())
        } else {
            Arc::new(jellyfind::api::Http::new())
        };
        let bus = service::connect_and_claim(socket, protocol::jellyfin::SERVICE).await?;
        log::info!("jellyfind: serving jellyfin");
        jellyfind::serve(bus, api).await
    });
}
