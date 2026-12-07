//! `ptyd [--socket PATH] [--shell CMD...]`: run the `pty` service.
//!
//! Sessions run `$SHELL -l` (or `/bin/sh -l`), or the command after `--shell`, in
//! `$HOME` (or `/`). Started by session as a `bus=system` service, it uses the bus
//! connection session made for it; otherwise it connects to the default socket
//! (or `--socket`).

use std::path::PathBuf;

use bus_client::service;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut shell: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--shell" => {
                shell = args.by_ref().collect();
                break;
            }
            other => {
                service::usage_error(
                    "ptyd",
                    &format!("unknown argument {other}"),
                    "usage: ptyd [--socket PATH] [--shell CMD...]",
                );
            }
        }
    }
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
