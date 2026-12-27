//! `btd [--fake] [--socket PATH]`: run the `bluetooth` service over BlueZ (on
//! the system D-Bus), or, with `--fake`, pretend devices for development.
//! Without BlueZ or an adapter it still serves, reporting no Bluetooth.

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "btd", flags: &["--fake"], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let fake = args.flag("--fake");
    service::run("btd", async move {
        let backend = if fake {
            log::info!("btd: using pretend devices (--fake)");
            btd::Backend::Fake(btd::fake::Fake::default())
        } else {
            match btd::bluez::Bluez::connect().await {
                Ok(b) => btd::Backend::Bluez(b),
                Err(e) => {
                    log::warn!("btd: {}; reporting no Bluetooth", e.message);
                    btd::Backend::None
                }
            }
        };
        let bus = service::connect_and_claim(socket, protocol::bluetooth::SERVICE).await?;
        log::info!("btd: serving bluetooth");
        btd::serve(bus, backend).await
    });
}
