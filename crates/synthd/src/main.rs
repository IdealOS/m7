//! `synthd [--socket PATH]`: run the `synth` service, playing through audiod.

use std::path::PathBuf;

use bus_client::service;
use synthd::Synthd;

const USAGE: &str = "usage: synthd [--socket PATH]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => {
                socket = Some(
                    args.next()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| service::usage_error("synthd", "--socket needs a value", USAGE)),
                )
            }
            other => service::usage_error("synthd", &format!("unknown argument {other}"), USAGE),
        }
    }
    service::run("synthd", async move {
        let bus = service::connect_and_claim(socket, protocol::synth::SERVICE).await?;
        log::info!("synthd: serving synth");
        synthd::serve(bus, std::rc::Rc::new(std::cell::RefCell::new(Synthd::new()))).await
    });
}
