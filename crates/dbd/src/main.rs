//! `dbd [--db PATH] [--blobs DIR] [--no-restore-points] [--socket PATH]`: run the `db` service.
//!
//! The database is `/data/db/idealos.db` on the device, and otherwise
//! `$XDG_DATA_HOME/idealos/idealos.db` (or `~/.local/share/idealos/idealos.db`).
//! `IDEALOS_DB` overrides that, and `--db` overrides both. Restore points and
//! blobs go in `points/` and `blobs/` beside the database; `--blobs` moves the blobs,
//! and `--no-restore-points` takes none (those already taken stay until deleted).
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;

use bus_client::service;

fn main() {
    service::init_logging();
    let Args { db: db_path, config, socket } = match parse_args(std::env::args().skip(1)) {
        Ok(p) => p,
        Err(e) => {
            service::usage_error(
                "dbd",
                &e,
                "usage: dbd [--db PATH] [--blobs DIR] [--no-restore-points] [--socket PATH]",
            );
        }
    };
    service::run("dbd", run(db_path, config, socket));
}

struct Args {
    db: PathBuf,
    config: dbd::Config,
    socket: Option<PathBuf>,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut db = std::env::var_os("IDEALOS_DB").map(PathBuf::from).unwrap_or_else(default_db_path);
    let (mut blobs, mut socket): (Option<PathBuf>, _) = (None, None);
    let mut points = true;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a path"));
        match arg.as_str() {
            "--db" => db = value()?.into(),
            "--blobs" => blobs = Some(value()?.into()),
            "--socket" => socket = Some(value()?.into()),
            "--no-restore-points" => points = false,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let beside = dbd::Config::beside(&db);
    let config =
        dbd::Config { points: beside.points.filter(|_| points), blobs: blobs.unwrap_or(beside.blobs) };
    Ok(Args { db, config, socket })
}

fn default_db_path() -> PathBuf {
    // On the device, /data is the one writable filesystem (the root is read-only).
    if cfg!(target_os = "linux") && std::path::Path::new("/data/etc").is_dir() {
        return "/data/db/idealos.db".into();
    }
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(".local/share")
    });
    base.join("idealos/idealos.db")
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
