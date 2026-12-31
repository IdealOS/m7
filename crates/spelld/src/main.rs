//! `spelld [--socket PATH] [--state DIR]`: run the `spell` service, checking
//! spelling in the languages it has dictionaries for: American English, built
//! in, and those in DIR.

use bus_client::args::{Args, Spec};
use bus_client::service;
use spelld::Config;

const SPEC: Spec = Spec { program: "spelld", flags: &[], values: &[("--state", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    // `/data/dictionaries` on the device, else under the user's state folder.
    let config = Config::new(args.state_dir("dictionaries"));
    service::run("spelld", async move {
        let bus = service::connect_and_claim(socket, protocol::spell::SERVICE).await?;
        log::info!("spelld: serving spell");
        spelld::serve(bus, config).await
    });
}
