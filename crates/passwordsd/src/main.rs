//! `passwordsd [--dir DIR] [--socket PATH]`: run the `passwords` service.
//!
//! The vault is `vault.db`, in `/data/passwords` on the device, and otherwise in
//! `$XDG_DATA_HOME/idealos/passwords` (or `~/.local/share/idealos/passwords`).
//! `IDEALOS_PASSWORDS_DIR` overrides that, and `--dir` overrides both. The
//! directory is made readable by its owner only. The vault starts locked.

use std::path::PathBuf;

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};

const SPEC: Spec = Spec { program: "passwordsd", flags: &[], values: &[("--dir", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let dir = args
        .path_or_env("--dir", "IDEALOS_PASSWORDS_DIR")
        .unwrap_or_else(|| paths::data("passwords", "passwords"));
    service::run("passwordsd", run(dir, args.socket()));
}

async fn run(dir: PathBuf, socket: Option<PathBuf>) -> Result<(), String> {
    paths::private_dir(&dir)?;
    let vault = passwordsd::Vault::open(&dir.join("vault.db"), passwordsd::Kdf::DEFAULT)
        .map_err(|e| e.to_string())?;
    let bus = service::connect_and_claim(socket, protocol::passwords::SERVICE).await?;
    log::info!("passwordsd: serving {} from {}", protocol::passwords::SERVICE, dir.display());
    passwordsd::serve(bus, passwordsd::Service::new(vault).in_dir(&dir)).await
}
