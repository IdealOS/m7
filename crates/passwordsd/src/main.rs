//! `passwordsd [--dir DIR] [--socket PATH]`: run the `passwords` service.
//!
//! The vault is `vault.db`, in `/data/passwords` on the device, and otherwise in
//! `$XDG_DATA_HOME/idealos/passwords` (or `~/.local/share/idealos/passwords`).
//! `IDEALOS_PASSWORDS_DIR` overrides that, and `--dir` overrides both. The
//! directory is made readable by its owner only. The vault starts locked.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;

use bus_client::service;

fn main() {
    service::init_logging();
    let (dir, socket) = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            service::usage_error("passwordsd", &e, "usage: passwordsd [--dir DIR] [--socket PATH]");
        }
    };
    service::run("passwordsd", run(dir, socket));
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<(PathBuf, Option<PathBuf>), String> {
    let mut dir = std::env::var_os("IDEALOS_PASSWORDS_DIR").map(PathBuf::from).unwrap_or_else(default_dir);
    let mut socket = None;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a path"));
        match arg.as_str() {
            "--dir" => dir = value()?.into(),
            "--socket" => socket = Some(value()?.into()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok((dir, socket))
}

fn default_dir() -> PathBuf {
    if cfg!(target_os = "linux") && std::path::Path::new("/data/etc").is_dir() {
        return "/data/passwords".into();
    }
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(".local/share")
    });
    base.join("idealos/passwords")
}

async fn run(dir: PathBuf, socket: Option<PathBuf>) -> Result<(), String> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // Made before, perhaps by someone else: keep it private anyway.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let vault = passwordsd::Vault::open(&dir.join("vault.db"), passwordsd::Kdf::DEFAULT)
        .map_err(|e| e.to_string())?;
    let bus = service::connect_and_claim(socket, protocol::passwords::SERVICE).await?;
    log::info!("passwordsd: serving {} from {}", protocol::passwords::SERVICE, dir.display());
    passwordsd::serve(bus, passwordsd::Service::new(vault).in_dir(&dir)).await
}
