//! `chatd-imessage [--socket PATH]`: run the `chat-imessage` service with the messages of the
//! user's Mac (see the crate's docs).

use bus_client::args::{Args, Spec};
use bus_client::service;

const SPEC: Spec = Spec { program: "chatd-imessage", flags: &[], values: &[] };

fn main() {
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    service::run("chatd-imessage", async move {
        let bus = service::connect_and_claim(socket, protocol::chat::IMESSAGE_SERVICE).await?;
        log::info!("chatd-imessage: serving chat-imessage");
        chatd_imessage::serve(bus).await
    });
}
