//! `sociald [--socket PATH] [--fake]`: run the `social` service, posting to
//! the accounts whose sign-ins are kept in secretsd; `--fake` answers from a
//! pretend Bluesky ([`sociald::fake`]) instead, without the network, and
//! keeps sessions in memory only, starting with one account connected.

use std::sync::Arc;

use bus_client::args::{Args, Spec};
use bus_client::service;
use sociald::http::{Http, Https};

const SPEC: Spec = Spec { program: "sociald", flags: &["--fake"], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let fake = args.flag("--fake");
    let http: Arc<dyn Http> =
        if fake { Arc::new(sociald::fake::Fake::default()) } else { Arc::new(Https::default()) };
    service::run("sociald", async move {
        let bus = service::connect_and_claim(socket, protocol::social::SERVICE).await?;
        log::info!("sociald: serving social accounts{}", if fake { " (--fake)" } else { "" });
        sociald::serve(bus, http, fake).await
    });
}
