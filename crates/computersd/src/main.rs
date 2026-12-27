//! `computersd [--socket PATH] [--state DIR]`: run the `computers` service, which lets
//! the user's other computers control this one while it's on in Settings. Whether it's
//! on and which computers are allowed are kept in DIR/computers.json; this computer's
//! key is kept in secretsd.

use bus_client::args::{Args, Spec};
use bus_client::service;
use computersd::Config;

const SPEC: Spec = Spec { program: "computersd", flags: &[], values: &[("--state", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    // `/data/computers` on the device, else under the user's state folder.
    let state_dir = args.state_dir("computers");
    let config = Config::new(state_dir);
    service::run("computersd", async move {
        let bus = service::connect_and_claim(socket, protocol::computers::SERVICE).await?;
        log::info!("computersd: serving computers");
        computersd::serve(bus, config).await
    });
}
