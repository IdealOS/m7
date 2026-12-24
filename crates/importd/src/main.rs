//! `importd [--dir ROOT] [--drive DIR] [--mounts DIR] [--reader PROGRAM] [--covers URL|off] [--socket PATH]`:
//! run the `import` service.
//!
//! Album covers for music without one are looked up at the iTunes Search API,
//! or at `--covers URL` (a server answering the same way), or not at all with
//! `--covers off`. Covers asked for in Music are also looked for in MusicBrainz,
//! unless `--covers` is given.
//!
//! USB drives and shares are mounted under `DIR` while in use
//! (`/run/idealos/import`). `--drive` makes a folder stand in for one USB drive
//! (serial number 0000-0000), for development. `--dir`
//! lets `dir:` sources import from folders inside `ROOT` on this machine, for
//! development; without it, only shares can be imported from. Music and pictures
//! are read by `import-reader`, from beside importd's own program unless
//! `--reader` says where.
//!
//! Started by session as a `bus=system` service, it uses the bus connection session
//! made for it; otherwise it connects to the default socket (or `--socket`).

use std::path::PathBuf;

use bus_client::service;

const USAGE: &str = "usage: importd [--dir ROOT] [--drive DIR] [--mounts DIR] [--reader PROGRAM] [--covers URL|off] [--socket PATH]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("import-reader")));
    let mut drive: Option<PathBuf> = None;
    let mut config = importd::Config {
        mounts: "/run/idealos/import".into(),
        drives: drives::Drives::Dir(PathBuf::new()),
        dir_root: None,
        reader: beside.unwrap_or_else(|| "import-reader".into()),
        zone: importd::photo::Zone::Device,
        covers: Some(importd::covers::ITUNES.to_owned()),
        archive: Some(Default::default()),
        cover_pause: std::time::Duration::from_secs(3),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().map(PathBuf::from);
        match arg.as_str() {
            "--socket" => socket = value(),
            "--dir" => config.dir_root = value(),
            "--drive" => drive = value(),
            "--mounts" => config.mounts = value().unwrap_or(config.mounts),
            "--reader" => config.reader = value().unwrap_or(config.reader),
            "--covers" => {
                config.archive = None;
                config.covers = match args.next().as_deref() {
                    Some("off") => None,
                    Some(url) => Some(url.to_owned()),
                    None => service::usage_error("importd", "--covers needs an address or off", USAGE),
                }
            }
            other => {
                service::usage_error("importd", &format!("unknown argument {other}"), USAGE);
            }
        }
    }
    config.drives = match drive {
        Some(dir) => drives::Drives::Dir(dir),
        None => drives::Drives::Block { mounts: config.mounts.clone() },
    };
    service::run("importd", async move {
        let bus = service::connect_and_claim(socket, protocol::import::SERVICE).await?;
        log::info!("importd: serving import");
        importd::serve(bus, config).await
    });
}
