//! `audiod [--device NAME] [--silent] [--volume V] [--socket PATH]`: run the
//! `audio` service, playing to the default sound device (or the one whose name
//! contains NAME). With no sound device, or `--silent`, it plays to nowhere,
//! keeping time, so everything else still works.

use std::path::PathBuf;

use bus_client::service;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut config = audiod::Config::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--device" => config.device = args.next(),
            "--silent" => config.silent = true,
            "--volume" => match args.next().and_then(|v| v.parse::<f32>().ok()) {
                Some(v) => config.volume = v,
                None => usage("--volume takes a number from 0 to 1"),
            },
            other => usage(&format!("unknown argument {other}")),
        }
    }
    service::run("audiod", async move {
        let bus = service::connect_and_claim(socket, protocol::audio::SERVICE).await?;
        audiod::bluetooth::refresh(&mut audiod::bluetooth::Bus::default()).await;
        let engine = audiod::Engine::start(&config);
        log::info!("audiod: serving audio");
        audiod::serve(bus, engine).await
    });
}

fn usage(problem: &str) -> ! {
    service::usage_error(
        "audiod",
        problem,
        "usage: audiod [--device NAME] [--silent] [--volume V] [--socket PATH]",
    )
}
