//! A connection that passes on a Mac's messages ([`computer_link::messages`]).
//! chatd-imessage keeps them; this hands it what comes, once the user allows the Mac.

use std::pin::Pin;

use bus_client::Client;
use computer_link::SILENCE;
use computer_link::messages::{Reply, Request, VERSION};
use computer_link::relay::{self, Batch, Open, Opened};
use protocol::chat;
use protocol::computers::Permission;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};

use crate::attend::{Attending, OFF};

/// What chatd-imessage was asked, and what to say once it's done. Pings are answered
/// meanwhile.
type Asked = Pin<Box<dyn Future<Output = Result<Reply, String>>>>;

/// Ask chatd-imessage. The error is for the user of the Mac.
pub(crate) async fn relay(bus: &Client, method: &str, params: impl Serialize) -> Result<Value, String> {
    let params = serde_json::to_value(params).map_err(|e| e.to_string())?;
    bus.request(chat::SERVICE, method, params)
        .await
        .map_err(|e| format!("It couldn't keep the messages: {e}"))
}

impl Attending {
    /// See to a computer that has asked, as `version` has it, to show its messages.
    pub async fn share(&mut self, version: u32, mut frames: mpsc::Receiver<Vec<u8>>) -> Result<(), String> {
        if version != VERSION {
            return self.say(&Reply::Unsupported { version: VERSION }).await;
        }
        if !self.service.known.borrow().on(Permission::Messages) {
            return self.end(OFF).await;
        }
        let mut changes = self.service.changes();
        self.meet(Permission::Messages)?;
        let _sharing = self.service.sharing(&self.peer.key);
        let mut ready = false;
        let mut asked: Option<Asked> = None;
        let mut heard = Instant::now();
        if self.may_share() == Some(false) {
            self.say(&Reply::Waiting).await?;
        }
        loop {
            tokio::select! {
                frame = frames.recv() => {
                    let Some(frame) = frame else { return Ok(()) };
                    heard = Instant::now();
                    match self.open(&frame)? {
                        Request::Ping => self.say(&Reply::Pong).await?,
                        Request::Batch { .. } if !ready || asked.is_some() => {
                            return Err("it sent a batch before it should".into());
                        }
                        Request::Batch { number, shared, changes } => {
                            let batch = Batch { computer: self.peer.key.clone(), shared, changes };
                            let bus = self.service.bus.clone();
                            asked = Some(Box::pin(async move {
                                relay(&bus, relay::method::BATCH, batch).await.map(|_| Reply::Stored { number })
                            }));
                        }
                    }
                }
                // It's marked as changed by `meet` above, so this comes first.
                _ = changes.changed() => match self.may_share() {
                    None => return self.end(OFF).await,
                    Some(true) if !ready && asked.is_none() => {
                        let open = Open { computer: self.peer.key.clone(), name: self.peer.name.clone() };
                        let bus = self.service.bus.clone();
                        asked = Some(Box::pin(async move {
                            let opened = relay(&bus, relay::method::OPEN, open).await?;
                            let Opened { store } = serde_json::from_value(opened).map_err(|e| e.to_string())?;
                            Ok(Reply::Ready { store })
                        }));
                    }
                    Some(_) => {}
                },
                done = async { asked.as_mut().expect("there's one").await }, if asked.is_some() => {
                    asked = None;
                    heard = Instant::now();
                    match done {
                        Ok(reply) => {
                            ready = true;
                            self.say(&reply).await?;
                        }
                        Err(e) => return self.end(&e).await,
                    }
                }
                // It may say nothing while it waits for an answer.
                () = sleep_until(heard + SILENCE), if asked.is_none() => return Err("it fell silent".into()),
            }
        }
    }

    fn may_share(&self) -> Option<bool> {
        self.service.known.borrow().allowed(&self.peer.key, Permission::Messages)
    }

    async fn end(&mut self, reason: &str) -> Result<(), String> {
        self.say(&Reply::Ended { reason: reason.into() }).await
    }
}
