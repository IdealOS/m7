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

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec {
    program: "importd",
    flags: &[],
    values: &[
        ("--dir", "ROOT"),
        ("--drive", "DIR"),
        ("--mounts", "DIR"),
        ("--reader", "PROGRAM"),
        ("--covers", "URL|off"),
    ],
};

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("import-reader")));
    let mounts = args.path("--mounts").unwrap_or_else(|| "/run/idealos/import".into());
    // --covers names where covers come from, or turns them off; either way nothing
    // is then asked of the archive.
    let (covers, archive) = match args.value("--covers") {
        None => (Some(importd::covers::ITUNES.to_owned()), Some(Default::default())),
        Some("off") => (None, None),
        Some(url) => (Some(url.to_owned()), None),
    };
    let config = importd::Config {
        drives: match args.path("--drive") {
            Some(dir) => drives::Drives::Dir(dir),
            None => drives::Drives::Block { mounts: mounts.clone() },
        },
        mounts,
        dir_root: args.path("--dir"),
        reader: args.path("--reader").or(beside).unwrap_or_else(|| "import-reader".into()),
        zone: importd::photo::Zone::Device,
        covers,
        archive,
        cover_pause: std::time::Duration::from_secs(3),
    };
    service::run("importd", async move {
        let bus = service::connect_and_claim(socket, protocol::import::SERVICE).await?;
        log::info!("importd: serving import");
        importd::serve(bus, config).await
    });
}
