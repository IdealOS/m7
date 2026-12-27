//! `audiod [--device NAME] [--silent] [--volume V] [--socket PATH]`: run the
//! `audio` service, playing to the default sound device (or the one whose name
//! contains NAME). With no sound device, or `--silent`, it plays to nowhere,
//! keeping time, so everything else still works.

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec =
    Spec { program: "audiod", flags: &["--silent"], values: &[("--device", "NAME"), ("--volume", "V")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let defaults = audiod::Config::default();
    let mut config = audiod::Config {
        device: args.value("--device").map(str::to_owned).or(defaults.device.clone()),
        silent: args.flag("--silent") || defaults.silent,
        ..defaults
    };
    if let Some(volume) = args.parsed::<f32>("--volume", "a number from 0 to 1") {
        config.volume = volume;
    }
    service::run("audiod", async move {
        let bus = service::connect_and_claim(socket, protocol::audio::SERVICE).await?;
        audiod::bluetooth::refresh(&mut audiod::bluetooth::Bus::default()).await;
        let engine = audiod::Engine::start(&config);
        log::info!("audiod: serving audio");
        audiod::serve(bus, engine).await
    });
}
