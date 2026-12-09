//! `weatherd [--socket PATH] [--fake]`: run the `weather` service. Its helper,
//! `net-fetch`, is found beside it; `--fake` answers from [`weatherd::fake`]
//! instead, without the network.

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;
use fetch::helper::NetFetch;
use weatherd::Weatherd;

const USAGE: &str = "usage: weatherd [--socket PATH] [--fake]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut fake = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--fake" => fake = true,
            other => service::usage_error("weatherd", &format!("unknown argument {other}"), USAGE),
        }
    }
    let Some(net_fetch) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("net-fetch")))
    else {
        service::usage_error("weatherd", "can't find its own program", USAGE);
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
