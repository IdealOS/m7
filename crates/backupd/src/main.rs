//! `backupd [--db-dir DIR] [--state-dir DIR] [--passwords-dir DIR] [--dir PATH]
//! [--manual] [--socket PATH]`:
//! run the `backup` service.
//!
//! dbd's database and blobs are read from `DIR/idealos.db` and `DIR/blobs`
//! (`/data/db` on the device, as dbd keeps them). Drives are USB drives holding
//! exFAT, unless `--dir` makes a directory stand in for one (for development).
//! `--manual` turns off the automatic backups (when a backup drive is plugged in, and
//! daily offsite). backupd keeps its own files (the record of offsite uploads) in
//! `--state-dir` (`/data/backup`). passwordsd's vault is in `--passwords-dir`
//! (`/data/passwords`).
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;

use bus_client::service;

use backupd::drives::Drives;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut db_dir = PathBuf::from("/data/db");
    let mut dir: Option<PathBuf> = None;
    let mut state_dir = PathBuf::from("/data/backup");
    let mut passwords_dir = PathBuf::from("/data/passwords");
    let mut automatic = true;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().map(PathBuf::from);
        match arg.as_str() {
            "--socket" => socket = value(),
            "--db-dir" => db_dir = value().unwrap_or(db_dir),
            "--dir" => dir = value(),
            "--state-dir" => state_dir = value().unwrap_or(state_dir),
            "--passwords-dir" => passwords_dir = value().unwrap_or(passwords_dir),
            "--manual" => automatic = false,
            other => {
                let usage = "usage: backupd [--db-dir DIR] [--state-dir DIR] [--passwords-dir DIR] [--dir PATH] [--manual] [--socket PATH]";
                service::usage_error("backupd", &format!("unknown argument {other}"), usage);
            }
        }
    }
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
