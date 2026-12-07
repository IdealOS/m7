//! `sysmond [--fake] [--root DIR] [--socket PATH]`: run the `sysmon` service,
//! reading the device's counters from `/proc` and `/sys` (or from a directory laid
//! out like `/`, with `--root`), or, with `--fake`, a pretend device for
//! development on a computer without `/proc`.

use std::path::PathBuf;

use bus_client::service;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut root: Option<PathBuf> = None;
    let mut fake = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--root" => root = args.next().map(PathBuf::from),
            "--fake" => fake = true,
            other => {
                let usage = "usage: sysmond [--fake] [--root DIR] [--socket PATH]";
                service::usage_error("sysmond", &format!("unknown argument {other}"), usage);
            }
        }
    }
    let source = if fake {
        log::info!("sysmond: using a pretend device (--fake)");
        sysmond::Source::Fake(Default::default())
    } else {
        let mut fs = sysmond::reading::ProcFs::system();
        if let Some(root) = root {
            fs.root = root;
        }
        if !fs.root.join("proc/stat").exists() {
            log::warn!("sysmond: no {:?}; every sample will fail (try --fake)", fs.root.join("proc/stat"));
        }
        sysmond::Source::Proc(fs)
    };
    service::run("sysmond", async move {
        let bus = service::connect_and_claim(socket, protocol::sysmon::SERVICE).await?;
        log::info!("sysmond: serving sysmon");
        sysmond::serve(bus, sysmond::Monitor::new(source)).await
    });
}
