//! `secretsd [--dir DIR] [--socket PATH]`: run the `secrets` service.
//!
//! Secrets live in `secrets.db`, sealed with the key in `key`, both in
//! `/data/secrets` on the device, and otherwise in `$XDG_DATA_HOME/idealos/secrets`
//! (or `~/.local/share/idealos/secrets`). `IDEALOS_SECRETS_DIR` overrides that, and
//! `--dir` overrides both. The directory is made readable by its owner only.

use std::path::PathBuf;

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};

const SPEC: Spec = Spec { program: "secretsd", flags: &[], values: &[("--dir", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let dir =
        args.path_or_env("--dir", "IDEALOS_SECRETS_DIR").unwrap_or_else(|| paths::data("secrets", "secrets"));
    service::run("secretsd", run(dir, args.socket()));
}

async fn run(dir: PathBuf, socket: Option<PathBuf>) -> Result<(), String> {
    paths::private_dir(&dir)?;
    let key = secretsd::store::load_key(&dir.join("key")).map_err(|e| e.to_string())?;
    let store = secretsd::Store::open(&dir.join("secrets.db"), &key).map_err(|e| e.to_string())?;
    let bus = service::connect_and_claim(socket, protocol::secrets::SERVICE).await?;
    log::info!("secretsd: serving {} from {}", protocol::secrets::SERVICE, dir.display());
    secretsd::serve(bus, store).await
}
