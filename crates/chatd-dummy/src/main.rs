//! `chatd-dummy [--socket PATH] [--still]`: run the `chat` service with
//! made-up friends (see the crate's docs). `--still` keeps it from changing on
//! its own: nobody chats unprompted or comes and goes, and no send is refused
//! unless it says `/fail`.

use std::path::PathBuf;

use bus_client::service;

fn main() {
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut still = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--still" => still = true,
            other => service::usage_error(
                "chatd-dummy",
                &format!("unknown argument {other}"),
                "usage: chatd-dummy [--socket PATH] [--still]",
            ),
        }
    }
    service::run("chatd-dummy", async move {
        let bus = service::connect_and_claim(socket, protocol::chat::SERVICE).await?;
        let config = if still {
            let clock = chatd_dummy::Config::default().clock;
            chatd_dummy::Config {
                chatter_every: None,
                presence_every: None,
                refuse_every: 0,
                clock,
                ..Default::default()
            }
        } else {
            chatd_dummy::Config::default()
        };
        log::info!("chatd-dummy: serving chat");
        chatd_dummy::serve(bus, config).await
    });
}
