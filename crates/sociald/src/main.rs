//! `sociald [--socket PATH] [--fake]`: run the `social` service, posting to
//! the accounts whose sign-ins are kept in secretsd; `--fake` answers from a
//! pretend Bluesky ([`sociald::fake`]) instead, without the network, and
//! keeps sessions in memory only, starting with one account connected.

use std::path::PathBuf;
use std::sync::Arc;

use bus_client::service;
use sociald::http::{Http, Https};

const USAGE: &str = "usage: sociald [--socket PATH] [--fake]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut fake = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--fake" => fake = true,
            other => service::usage_error("sociald", &format!("unknown argument {other}"), USAGE),
        }
    }
    let http: Arc<dyn Http> =
        if fake { Arc::new(sociald::fake::Fake::default()) } else { Arc::new(Https::default()) };
    service::run("sociald", async move {
        let bus = service::connect_and_claim(socket, protocol::social::SERVICE).await?;
        log::info!("sociald: serving social accounts{}", if fake { " (--fake)" } else { "" });
        sociald::serve(bus, http, fake).await
    });
}
