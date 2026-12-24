//! `weblited [--socket PATH]`: run the `weblite` service. Its helpers,
//! `net-fetch` and `weblite-worker`, are found beside it.

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;
use fetch::helper::NetFetch;
use weblited::Weblited;

const USAGE: &str = "usage: weblited [--socket PATH]";

fn main() {
    weblited::malloc::tune();
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            other => service::usage_error("weblited", &format!("unknown argument {other}"), USAGE),
        }
    }
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) else {
        service::usage_error("weblited", "can't find its own program", USAGE);
    };
    let (net_fetch, worker) = (dir.join("net-fetch"), dir.join("weblite-worker"));
    for helper in [&net_fetch, &worker] {
        if !helper.is_file() {
            log::warn!("weblited: no {} beside weblited, so no page can be shown", helper.display());
        }
    }
    let sandboxed = std::env::var_os("IDEALOS_NO_SANDBOX").is_none();
    let fetch = Arc::new(NetFetch { program: net_fetch, sandboxed });
    let read: weblited::Read =
        Arc::new(move |job, body| weblited::worker::run(&worker, job, body, sandboxed));
    service::run("weblited", async move {
        let bus = service::connect_and_claim(socket, protocol::weblite::SERVICE).await?;
        log::info!("weblited: serving pages");
        weblited::serve(bus, Weblited::new(fetch, read)).await
    });
}
