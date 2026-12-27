//! `videod [--socket PATH]`: run the `video` service.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::time::Duration;

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "videod", flags: &[], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let serve = async move {
        let bus = service::connect_and_claim(socket, protocol::video::SERVICE).await?;
        log::info!("videod: serving video");
        videod::serve(bus, videod::Config::device()).await
    };
    // Asked to stop: nothing else matters now, so this may hold up the rest.
    // session kills a service two seconds after asking.
    service::run_then("videod", serve, || {
        if !videod::stop::stop(Duration::from_millis(1500)) {
            log::warn!("videod: stopping with a video still open");
        }
    });
}
