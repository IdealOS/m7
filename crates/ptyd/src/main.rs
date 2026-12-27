//! `ptyd [--socket PATH] [--shell CMD...]`: run the `pty` service.
//!
//! Sessions run `$SHELL -l` (or `/bin/sh -l`), or the command after `--shell`, in
//! `$HOME` (or `/`). Started by session as a `bus=system` service, it uses the bus
//! connection session made for it; otherwise it connects to the default socket
//! (or `--socket`).

use std::path::PathBuf;

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "ptyd", flags: &[], values: &[("--shell", "CMD...")] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let mut shell = args.rest("--shell").to_vec();
    if shell.is_empty() {
        shell = vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()), "-l".into()];
    }
    let dir =
        std::env::var_os("HOME").map(PathBuf::from).filter(|d| d.is_dir()).unwrap_or_else(|| "/".into());
    service::run("ptyd", async move {
        let bus = service::connect_and_claim(socket, protocol::pty::SERVICE).await?;
        log::info!("ptyd: serving pty, running {}", shell.join(" "));
        ptyd::serve(bus, ptyd::Config { shell, dir }).await
    });
}
