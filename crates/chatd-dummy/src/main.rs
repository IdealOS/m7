//! `chatd-dummy [--socket PATH] [--still]`: run the `chat-dummy`
//! service with made-up friends (see the crate's docs). `--still` keeps it from changing on
//! its own: nobody chats unprompted or comes and goes, and no send is refused
//! unless it says `/fail`.

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "chatd-dummy", flags: &["--still"], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let still = args.flag("--still");
    service::run("chatd-dummy", async move {
        let bus = service::connect_and_claim(socket, protocol::chat::DUMMY_SERVICE).await?;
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
        log::info!("chatd-dummy: serving chat-dummy");
        chatd_dummy::serve(bus, config).await
    });
}
