//! `remoted [--socket PATH] [--state DIR]`: run the `remote` service, opening
//! files on other machines over SSH as documents and writing edits back. The
//! servers and their host keys are kept in DIR/servers.json; the device's key
//! is kept in secretsd.

use bus_client::args::{Args, Spec};
use bus_client::service;
use remoted::{Config, Servers};

const SPEC: Spec = Spec { program: "remoted", flags: &[], values: &[("--state", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    // `/data/remote` on the device, else under the user's state folder.
    let state_dir = args.state_dir("remote");
    let servers = Servers::load(&state_dir.join("servers.json"));
    service::run("remoted", async move {
        let bus = service::connect_and_claim(socket, protocol::remote::SERVICE).await?;
        log::info!("remoted: serving remote");
        remoted::serve(bus, servers, Config::default()).await
    });
}
