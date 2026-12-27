//! `chatd-imessage`: the chat service (`protocol::chat`, `docs/chat-service.md`) that
//! shows the messages of the user's Mac, and sends text through it if the user allows that
//! there.
//!
//! The Companion app on the Mac reads the conversations the user chose from Messages and
//! passes them on to computersd, which holds the connection and hands them over
//! ([`computer_link::relay`]). They're kept as documents, as every chat service keeps
//! them, so the Chat app shows them like any other. This service never connects to
//! anything itself.
//!
//! What's no longer shared, and what's of a computer that isn't allowed any more, is
//! erased: the documents and all their history.

pub mod convert;
mod keeper;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use bus_client::service::{error, parse, to_value, wait_for_service};
use bus_client::{Client, Incoming};
use computer_link::relay::{self, Allowed, Opened, Sends};
use protocol::BusError;
use protocol::bus::{Sender, code as bus_code};
use protocol::chat::{code, method};
use protocol::db;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify};

use convert::{KIND, READ_ONLY};
use keeper::Keeper;

/// How often to look at messages that wait for their Mac.
const LOOK_AGAIN: Duration = Duration::from_secs(5);
/// How long until db is asked again after it went away.
const RETRY: Duration = Duration::from_secs(5);

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

struct Service {
    bus: Client,
    /// Held while documents change, so one thing happens at a time.
    keeper: Mutex<Keeper>,
    /// An app changed something.
    act: Notify,
    watchers: RefCell<Vec<u64>>,
}

impl Service {
    /// Refuse anyone but computersd.
    fn check(from: Option<&Sender>) -> Result<(), BusError> {
        match from {
            Some(Sender::Service(s)) if s == protocol::computers::SERVICE => Ok(()),
            _ => Err(error(bus_code::PERMISSION_DENIED, "only computersd may pass messages on")),
        }
    }

    async fn call(&self, method: &str, params: Value, from: Option<Sender>) -> Result<Value, BusError> {
        if method.starts_with("relay_") {
            Service::check(from.as_ref())?;
            return self.relay(method, params).await;
        }
        match method {
            method::STATUS => Ok(to_value(self.keeper.lock().await.status().await?)),
            method::SIGN_IN => {
                Err(error(code::REFUSED, "Choose conversations in the Companion app on your Mac"))
            }
            method::SIGN_OUT => Err(error(
                code::REFUSED,
                "Stop sharing in the Companion app on your Mac, or in Settings here",
            )),
            // The Mac passes things on as they come.
            method::SYNC => Ok(Value::Null),
            method::TYPING => Err(error(code::REFUSED, READ_ONLY)),
            other => Err(error(bus_code::BAD_REQUEST, format!("chat has no method {other:?}"))),
        }
    }

    async fn relay(&self, method: &str, params: Value) -> Result<Value, BusError> {
        let keeper = self.keeper.lock().await;
        let answer = match method {
            relay::method::ALLOWED => {
                keeper.allow_only(&parse::<Allowed>(params)?.computers).await?;
                Value::Null
            }
            relay::method::OPEN => to_value(Opened { store: keeper.open(parse(params)?).await? }),
            relay::method::SENT => {
                keeper.sent(parse(params)?).await?;
                return Ok(Value::Null);
            }
            relay::method::BATCH => {
                keeper.batch(parse(params)?).await?;
                return Ok(Value::Null);
            }
            other => return Err(error(bus_code::BAD_REQUEST, format!("chat has no method {other:?}"))),
        };
        // The accounts may have changed.
        let status = to_value(keeper.status().await?);
        let watchers = self.watchers.borrow().clone();
        for w in watchers {
            let _ = self.bus.stream(w, status.clone()).await;
        }
        Ok(answer)
    }
}

/// Do what apps ask, whenever they do.
async fn act(service: Rc<Service>) {
    let mut waiting = false;
    loop {
        if waiting {
            let _ = tokio::time::timeout(LOOK_AGAIN, service.act.notified()).await;
        } else {
            service.act.notified().await;
        }
        match service.keeper.lock().await.act().await {
            Ok(more) => waiting = more,
            Err(e) => {
                log::warn!("chatd-imessage: what an app changed waits: {}", e.message);
                waiting = true;
            }
        }
    }
}

/// Wake the service whenever the documents `q` finds change.
async fn follow(service: Rc<Service>, q: Value) {
    loop {
        match service.bus.request_stream(db::SERVICE, db::method::WATCH, q.clone()).await {
            Ok(mut parts) => {
                while let Some(Ok(_)) = parts.next().await {
                    service.act.notify_one();
                }
            }
            Err(e) => log::info!("chatd-imessage: waiting for db: {e}"),
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Serve on `bus`, which must already have claimed `chat-imessage`, until it closes. Call it inside
/// a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    wait_for_service(&bus, "chatd-imessage", db::SERVICE).await?;
    let service = Rc::new(Service {
        bus: bus.clone(),
        keeper: Mutex::new(Keeper::new(bus.clone())),
        act: Notify::new(),
        watchers: RefCell::default(),
    });
    let read = json!({"type": "Conversation", "where": {"service": KIND, "pending": true}, "limit": 1000, "fields": ["pending"]});
    let outbox = json!({"type": "Message", "where": {"outbox": true}, "limit": 100, "fields": ["sendError"]});
    let acting = tokio::task::spawn_local(act(service.clone()));
    let following = [read, outbox].map(|q| tokio::task::spawn_local(follow(service.clone(), q)));

    while let Some(incoming) = requests.next().await {
        match incoming {
            // Nobody's presence is known, so it says nothing, but stays open.
            Incoming::Request { method, stream: true, .. } if method == method::PRESENCE => {}
            Incoming::Request { id, method, stream: true, .. } if method == method::WATCH => {
                let service = service.clone();
                tokio::task::spawn_local(async move {
                    service.watchers.borrow_mut().push(id);
                    let now = service.keeper.lock().await.status().await;
                    let _ = match now {
                        Ok(status) => service.bus.stream(id, to_value(status)).await,
                        Err(e) => service.bus.respond(id, Err(e)).await,
                    };
                });
            }
            Incoming::Request { id, method, params, from, stream: true, .. }
                if method == relay::method::SENDS =>
            {
                let service = service.clone();
                tokio::task::spawn_local(async move {
                    let keeper = service.keeper.lock().await;
                    let open = Service::check(from.as_ref()).and_then(|()| {
                        let Sends { computer } = parse(params)?;
                        keeper.sends(&computer, id)
                    });
                    match open {
                        Ok(()) => service.act.notify_one(),
                        Err(e) => _ = service.bus.respond(id, Err(e)).await,
                    }
                });
            }
            Incoming::Request { id, method, .. } if method == method::WATCH || method == method::PRESENCE => {
                let e = error(bus_code::BAD_REQUEST, format!("{method} must be sent as a streamed request"));
                let _ = bus.respond(id, Err(e)).await;
            }
            Incoming::Request { id, method, params, from, .. } => {
                let service = service.clone();
                tokio::task::spawn_local(async move {
                    let answer = service.call(&method, params, from).await;
                    let _ = service.bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => {
                service.watchers.borrow_mut().retain(|w| *w != id);
                let service = service.clone();
                tokio::task::spawn_local(async move { service.keeper.lock().await.hung_up(id) });
            }
        }
    }
    acting.abort();
    following.iter().for_each(|f| f.abort());
    Ok(())
}
