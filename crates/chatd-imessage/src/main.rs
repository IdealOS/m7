//! `chatd-imessage [--socket PATH]`: run the `chat` service with the messages of the
//! user's Mac (see the crate's docs).

use std::path::PathBuf;

use bus_client::service;

const USAGE: &str = "usage: chatd-imessage [--socket PATH]";

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            other => service::usage_error("chatd-imessage", &format!("unknown argument {other}"), USAGE),
        }
    }
    service::run("chatd-imessage", async move {
        let bus = service::connect_and_claim(socket, protocol::chat::SERVICE).await?;
        log::info!("chatd-imessage: serving chat");
        chatd_imessage::serve(bus).await
    });
}
