//! `sociald [--socket PATH] [--fake]`: run the `social` service, posting to
//! the accounts whose sign-ins are kept in secretsd; `--fake` answers from a
//! pretend Bluesky ([`sociald::fake`]) instead, without the network, and
//! keeps sessions in memory only, starting with one account connected.

use std::sync::Arc;

use bus_client::args::{Args, Spec};
use bus_client::service;
use fetch::helper::NetFetch;
use sociald::http::{Http, Https};
use sociald::thumbs::Fetcher;

const SPEC: Spec = Spec { program: "sociald", flags: &["--fake"], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let fake = args.flag("--fake");
    let (http, fetch): (Arc<dyn Http>, Fetcher) = if fake {
        let fake = Arc::new(sociald::fake::Fake::default());
        (fake.clone(), fake)
    } else {
        let program = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("net-fetch")));
        let program = program.filter(|p| p.is_file()).unwrap_or_else(|| {
            log::warn!("sociald: no net-fetch beside it, so the timeline has no pictures");
            "net-fetch".into()
        });
        let sandboxed = std::env::var_os("MOXON_NO_SANDBOX").is_none();
        (Arc::new(Https::default()), Arc::new(NetFetch { program, sandboxed }))
    };
    service::run("sociald", async move {
        let bus = service::connect_and_claim(socket, protocol::social::SERVICE).await?;
        log::info!("sociald: serving social accounts{}", if fake { " (--fake)" } else { "" });
        sociald::serve(bus, http, fetch, fake).await
    });
}
