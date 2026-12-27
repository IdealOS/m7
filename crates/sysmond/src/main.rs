//! `sysmond [--fake] [--root DIR] [--socket PATH]`: run the `sysmon` service,
//! reading the device's counters from `/proc` and `/sys` (or from a directory laid
//! out like `/`, with `--root`), or, with `--fake`, a pretend device for
//! development on a computer without `/proc`.

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "sysmond", flags: &["--fake"], values: &[("--root", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let fake = args.flag("--fake");
    let root = args.path("--root");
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
