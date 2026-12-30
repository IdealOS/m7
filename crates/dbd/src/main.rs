//! `dbd [--db PATH] [--blobs DIR] [--no-restore-points] [--socket PATH]`: run the `db` service.
//!
//! The database is `/data/db/idealos.db` on the device, and otherwise
//! `$XDG_DATA_HOME/idealos/idealos.db` (or `~/.local/share/idealos/idealos.db`).
//! One called `moxon.db` is used where that's what is there (see `db::file_in`).
//! `IDEALOS_DB` overrides that, and `--db` overrides both. Restore points and
//! blobs go in `points/` and `blobs/` beside the database; `--blobs` moves the blobs,
//! and `--no-restore-points` takes none (those already taken stay until deleted).
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};

const SPEC: Spec =
    Spec { program: "dbd", flags: &["--no-restore-points"], values: &[("--db", "PATH"), ("--blobs", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let db = args.path_or_env("--db", "IDEALOS_DB").unwrap_or_else(|| {
        let dir = paths::data("db", "");
        db::file_in(&dir).unwrap_or_else(|e| args.fail(&format!("which database? {e}")))
    });
    let beside = dbd::Config::beside(&db);
    let config = dbd::Config {
        points: beside.points.filter(|_| !args.flag("--no-restore-points")),
        blobs: args.path("--blobs").unwrap_or(beside.blobs),
    };
    // Asked to stop, it leaves the database whole in its one file: what was only
    // in the write-ahead log is copied in, and the log emptied.
    let file = db.clone();
    service::run_then("dbd", run(db, config, args.socket()), move || match db::put_away(&file) {
        Ok(()) => log::info!("dbd: the database is whole in {}", file.display()),
        Err(e) => log::warn!("dbd: left the write-ahead log beside {}: {e}", file.display()),
    });
}

async fn run(db_path: PathBuf, config: dbd::Config, socket: Option<PathBuf>) -> Result<(), String> {
    if let Some(dir) = db_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let store = db::Store::open(&db_path).map_err(|e| format!("cannot open {}: {e}", db_path.display()))?;
    let bus = service::connect_and_claim(socket, protocol::db::SERVICE).await?;
    log::info!(
        "dbd: serving {} from {} (restore points {}, blobs in {})",
        protocol::db::SERVICE,
        db_path.display(),
        config.points.as_ref().map_or("off".into(), |p| format!("in {}", p.display())),
        config.blobs.display()
    );
    dbd::serve(bus, store, config).await
}
