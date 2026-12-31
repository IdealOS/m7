//! `permd [--db PATH] [--socket PATH]`: run the `perm` service.
//!
//! Grants live in `/data/perm/grants.db` on the device, and otherwise in
//! `$XDG_DATA_HOME/moxon/grants.db` (or `~/.local/share/moxon/grants.db`).
//! `IDEALOS_PERM_DB` overrides that, and `--db` overrides both.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};

const SPEC: Spec = Spec { program: "permd", flags: &[], values: &[("--db", "PATH")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let db = args
        .path("--db")
        .or_else(|| std::env::var_os("IDEALOS_PERM_DB").map(PathBuf::from))
        .unwrap_or_else(|| paths::data("perm/grants.db", "grants.db"));
    service::run("permd", run(db, args.socket()));
}

async fn run(db: PathBuf, socket: Option<PathBuf>) -> Result<(), String> {
    if let Some(dir) = db.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let mut store = permd::Store::open(&db).map_err(|e| format!("cannot open {}: {e}", db.display()))?;
    match store.rename_apps() {
        Ok(0) => {}
        Ok(n) => log::info!("permd: {n} permissions copied to the system apps' new ids"),
        Err(e) => log::error!("permd: the system apps' permissions aren't copied to their new ids: {e}"),
    }
    let bus = service::connect_and_claim(socket, protocol::perm::SERVICE).await?;
    log::info!("permd: serving {} from {}", protocol::perm::SERVICE, db.display());
    permd::serve(bus, store).await
}
