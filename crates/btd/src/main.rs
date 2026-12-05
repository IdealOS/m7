//! `btd [--fake] [--socket PATH]`: run the `bluetooth` service over BlueZ (on
//! the system D-Bus), or, with `--fake`, pretend devices for development.
//! Without BlueZ or an adapter it still serves, reporting no Bluetooth.

use std::path::PathBuf;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut socket: Option<PathBuf> = None;
    let mut fake = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--fake" => fake = true,
            other => {
                eprintln!("btd: unknown argument {other}\nusage: btd [--fake] [--socket PATH]");
                std::process::exit(2);
            }
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let result = runtime.block_on(async move {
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
        let bus = match &socket {
            Some(path) => bus_client::Client::connect(path).await,
            None => bus_client::Client::connect_default().await,
        }
        .map_err(|e| format!("cannot reach the bus: {e}"))?;
        bus.claim(protocol::bluetooth::SERVICE).await.map_err(|e| format!("cannot claim bluetooth: {e}"))?;
        log::info!("btd: serving bluetooth");
        btd::serve(bus, backend).await?;
        Err::<(), String>("the bus closed the connection".into())
    });
    if let Err(e) = result {
        log::error!("btd: {e}");
        std::process::exit(1);
    }
}
