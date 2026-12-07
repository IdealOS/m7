//! `netd [--fake] [--socket PATH]`: run the `net` service over NetworkManager
//! (on the system D-Bus), or, with `--fake`, a pretend network for development.
//! Without NetworkManager it still serves, reporting the network unavailable.

use std::path::PathBuf;

use bus_client::service;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut fake = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--fake" => fake = true,
            other => {
                service::usage_error(
                    "netd",
                    &format!("unknown argument {other}"),
                    "usage: netd [--fake] [--socket PATH]",
                );
            }
        }
    }
    service::run("netd", async move {
        let backend = if fake {
            log::info!("netd: using a pretend network (--fake)");
            netd::Backend::Fake(netd::fake::Fake::default())
        } else {
            match netd::nm::Nm::connect().await {
                Ok(nm) => netd::Backend::Nm(nm),
                Err(e) => {
                    log::warn!("netd: {}; reporting the network unavailable", e.message);
                    netd::Backend::None
                }
            }
        };
        let bus = service::connect_and_claim(socket, protocol::net::SERVICE).await?;
        log::info!("netd: serving net");
        netd::serve(bus, backend).await
    });
}
