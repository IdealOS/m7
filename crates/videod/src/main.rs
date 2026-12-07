//! `videod [--socket PATH]`: run the `video` service.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;

use bus_client::service;

const USAGE: &str = "usage: videod [--socket PATH]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            other => {
                service::usage_error("videod", &format!("unknown argument {other}"), USAGE);
            }
        }
    }
    service::run("videod", async move {
        let bus = service::connect_and_claim(socket, protocol::video::SERVICE).await?;
        log::info!("videod: serving video");
        videod::serve(bus, videod::Config::device()).await
    });
}
