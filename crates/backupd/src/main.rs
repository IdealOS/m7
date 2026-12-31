//! `backupd [--db-dir DIR] [--state-dir DIR] [--passwords-dir DIR] [--dir PATH]
//! [--manual] [--socket PATH]`:
//! run the `backup` service.
//!
//! dbd's database and blobs are read from `DIR/idealos.db` (or `moxon.db`) and `DIR/blobs`
//! (`/data/db` on the device, as dbd keeps them). Drives are USB drives holding
//! exFAT, unless `--dir` makes a directory stand in for one (for development).
//! `--manual` turns off the automatic backups (when a backup drive is plugged in, and
//! daily offsite). backupd keeps its own files (the record of offsite uploads) in
//! `--state-dir` (`/data/backup`). passwordsd's vault is in `--passwords-dir`
//! (`/data/passwords`).
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};

use backupd::drives::Drives;

const SPEC: Spec = Spec {
    program: "backupd",
    flags: &["--manual"],
    values: &[("--db-dir", "DIR"), ("--state-dir", "DIR"), ("--passwords-dir", "DIR"), ("--dir", "PATH")],
};

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    // Backups are of the device's data, wherever backupd runs.
    let data = std::path::Path::new(paths::DATA);
    let db_dir = args.path("--db-dir").unwrap_or_else(|| data.join("db"));
    let dir = args.path("--dir");
    let state_dir = args.path("--state-dir").unwrap_or_else(|| data.join("backup"));
    let passwords_dir = args.path("--passwords-dir").unwrap_or_else(|| data.join("passwords"));
    let automatic = !args.flag("--manual");
    let drives = match dir {
        Some(path) => Drives::Dir(path),
        None => Drives::Block { mounts: "/run/idealos/backup".into() },
    };
    let config = backupd::Config {
        db_dir,
        drives,
        automatic,
        state_dir,
        passwords_dir,
        kdf: backup_crypto::KdfParams::DEFAULT,
        allow_http: false,
    };
    service::run("backupd", async move {
        let bus = service::connect_and_claim(socket, protocol::backup::SERVICE).await?;
        log::info!("backupd: serving backup (database in {})", config.db_dir.display());
        backupd::serve(bus, config).await
    });
}
