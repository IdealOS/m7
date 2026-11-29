//! `sysmond [--fake] [--root DIR] [--socket PATH]`: run the `sysmon` service,
//! reading the device's counters from `/proc` and `/sys` (or from a directory laid
//! out like `/`, with `--root`), or, with `--fake`, a pretend device for
//! development on a computer without `/proc`.

use std::path::PathBuf;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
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
                eprintln!(
                    "sysmond: unknown argument {other}\nusage: sysmond [--fake] [--root DIR] [--socket PATH]"
                );
                std::process::exit(2);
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
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let result = runtime.block_on(async move {
        let bus = match &socket {
            Some(path) => bus_client::Client::connect(path).await,
            None => bus_client::Client::connect_default().await,
        }
        .map_err(|e| format!("cannot reach the bus: {e}"))?;
        bus.claim(protocol::sysmon::SERVICE).await.map_err(|e| format!("cannot claim sysmon: {e}"))?;
        log::info!("sysmond: serving sysmon");
        sysmond::serve(bus, sysmond::Monitor::new(source)).await?;
        Err::<(), String>("the bus closed the connection".into())
    });
    if let Err(e) = result {
        log::error!("sysmond: {e}");
        std::process::exit(1);
    }
}
