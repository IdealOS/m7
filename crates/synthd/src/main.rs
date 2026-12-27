//! `synthd [--socket PATH]`: run the `synth` service, playing through audiod.

use bus_client::args::{Args, Spec};
use bus_client::service;
use synthd::Synthd;

const SPEC: Spec = Spec { program: "synthd", flags: &[], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    service::run("synthd", async move {
        let bus = service::connect_and_claim(socket, protocol::synth::SERVICE).await?;
        log::info!("synthd: serving synth");
        synthd::serve(bus, std::rc::Rc::new(std::cell::RefCell::new(Synthd::new()))).await
    });
}
