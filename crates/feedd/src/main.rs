//! `feedd [--socket PATH] [--state DIR]`: run the `feed` service, keeping the
//! user's feeds fresh. Its helpers, `net-fetch` and `feed-worker`, are found
//! beside it.

use std::sync::Arc;

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};
use feedd::engine::{Engine, Read};
use feedd::state::State;
use fetch::helper::NetFetch;

const SPEC: Spec = Spec { program: "feedd", flags: &[], values: &[("--state", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    // `/data/feeds` on the device, else under the user's state folder.
    let state_dir = args.path("--state").unwrap_or_else(|| paths::state("feeds"));
    if let Err(e) = std::fs::create_dir_all(&state_dir) {
        log::warn!("feedd: couldn't make {}: {e}", state_dir.display());
    }
    let beside = |name: &str| std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(name)));
    let (Some(net_fetch), Some(worker)) = (beside("net-fetch"), beside("feed-worker")) else {
        args.fail("can't find its own program");
    };
    for helper in [&net_fetch, &worker] {
        if !helper.is_file() {
            log::warn!("feedd: no {} beside feedd, so feeds can't be fetched", helper.display());
        }
    }
    let sandboxed = std::env::var_os("IDEALOS_NO_SANDBOX").is_none();
    let fetch = Arc::new(NetFetch { program: net_fetch, sandboxed });
    let read: Read = Arc::new(move |url, xml| feedd::worker::run_with(&worker, url, xml, sandboxed));
    let state = State::load(&state_dir.join("state.json"));
    service::run("feedd", async move {
        let bus = service::connect_and_claim(socket, protocol::feed::SERVICE).await?;
        let engine = Engine::new(feedd::docs::BusDocs { bus: bus.clone() }, fetch, read, state);
        log::info!("feedd: serving feeds");
        feedd::serve(bus, engine).await
    });
}
