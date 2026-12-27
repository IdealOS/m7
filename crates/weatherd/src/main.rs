//! `weatherd [--socket PATH] [--fake]`: run the `weather` service. Its helper,
//! `net-fetch`, is found beside it; `--fake` answers from [`weatherd::fake`]
//! instead, without the network.

use std::sync::Arc;

use bus_client::args::{Args, Spec};
use bus_client::service;
use fetch::helper::NetFetch;
use weatherd::Weatherd;

const SPEC: Spec = Spec { program: "weatherd", flags: &["--fake"], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let (socket, fake) = (args.socket(), args.flag("--fake"));
    let Some(net_fetch) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("net-fetch")))
    else {
        args.fail("can't find its own program");
    };
    if !fake && !net_fetch.is_file() {
        log::warn!("weatherd: no {} beside weatherd, so the weather can't be fetched", net_fetch.display());
    }
    let sandboxed = std::env::var_os("IDEALOS_NO_SANDBOX").is_none();
    let fetch: Arc<dyn fetch::helper::Fetch + Send + Sync> = if fake {
        Arc::new(weatherd::fake::Fake)
    } else {
        Arc::new(NetFetch { program: net_fetch, sandboxed })
    };
    service::run("weatherd", async move {
        let bus = service::connect_and_claim(socket, protocol::weather::SERVICE).await?;
        log::info!("weatherd: serving the weather");
        weatherd::serve(bus, Weatherd::new(fetch)).await
    });
}
