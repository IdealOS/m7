//! `jellyfind [--fake] [--socket PATH]`: run the `jellyfin` service, keeping the
//! library of the Jellyfin server signed in to as documents, or with `--fake` a
//! pretend server's (any address, user `demo`, password `demo`) for development.

use std::sync::Arc;

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "jellyfind", flags: &["--fake"], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let fake = args.flag("--fake");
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
