//! `btd [--fake] [--socket PATH]`: run the `bluetooth` service over BlueZ (on
//! the system D-Bus), or, with `--fake`, pretend devices for development.
//! Without BlueZ or an adapter it still serves, reporting no Bluetooth.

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
                    "btd",
                    &format!("unknown argument {other}"),
                    "usage: btd [--fake] [--socket PATH]",
                );
            }
        }
    }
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
