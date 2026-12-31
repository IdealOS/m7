//! `schedd [--socket PATH] [--state DIR]`: run the `sched` service, waking apps
//! at the times they ask for. Wakeups are kept in DIR/wakeups.json.

use bus_client::args::{Args, Spec};
use bus_client::service;
use schedd::{Config, Store};

const SPEC: Spec = Spec { program: "schedd", flags: &[], values: &[("--state", "DIR")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    // `/data/sched` on the device, else under the user's state folder.
    let state_dir = args.state_dir("sched");
    let mut store = Store::load(&state_dir.join("wakeups.json"));
    store.rename_apps();
    service::run("schedd", async move {
        let bus = service::connect_and_claim(socket, protocol::sched::SERVICE).await?;
        log::info!("schedd: serving sched");
        schedd::serve(bus, store, Config::default()).await
    });
}
