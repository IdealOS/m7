//! `netd [--fake] [--socket PATH]`: run the `net` service over NetworkManager
//! (on the system D-Bus), or, with `--fake`, a pretend network for development.
//! Without NetworkManager it still serves, reporting the network unavailable.

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "netd", flags: &["--fake"], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let fake = args.flag("--fake");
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
        let ssh = if fake {
            netd::ssh::Ssh::Fake(Default::default())
        } else {
            netd::ssh::Ssh::at(netd::ssh::SCRIPT.as_ref())
        };
        let bus = service::connect_and_claim(socket, protocol::net::SERVICE).await?;
        log::info!("netd: serving net");
        netd::serve(bus, backend, ssh).await
    });
}
