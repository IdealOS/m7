//! `videod [--socket PATH]`: run the `video` service.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::time::Duration;

use bus_client::args::{Args, Spec};
use bus_client::service;
use tokio::signal::unix::{SignalKind, signal};

const SPEC: Spec = Spec { program: "videod", flags: &[], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    service::run("videod", async move {
        let mut term = signal(SignalKind::terminate()).map_err(|e| format!("SIGTERM: {e}"))?;
        tokio::spawn(async move {
            term.recv().await;
            // Nothing else matters now, so this may hold up the rest. session kills a
            // service two seconds after asking.
            let closed = videod::stop::stop(Duration::from_millis(1500));
            log::info!("videod: stopped{}", if closed { "" } else { " with a video still open" });
            std::process::exit(0);
        });
        let bus = service::connect_and_claim(socket, protocol::video::SERVICE).await?;
        log::info!("videod: serving video");
        videod::serve(bus, videod::Config::device()).await
    });
}
