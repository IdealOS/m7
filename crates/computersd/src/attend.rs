//! One connection: the handshake, then a computer that's waiting to be allowed, has
//! control, or neither. One that comes to show its messages goes on in [`crate::share`].

use std::rc::Rc;
use std::time::Duration;

use bus_client::Stream;
use computer_link::{Handshake, Link, Peer, Reply, Request, SILENCE};
use protocol::computers::Permission;
use protocol::scene::{self, ControlEvent, ControlInputParams, ControlState, MAX_CONTROL_EVENTS};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};

use crate::{Service, now_ms};

/// How long the whole handshake may take.
const HANDSHAKE: Duration = Duration::from_secs(5);
/// How long one frame may take to send.
const SEND: Duration = Duration::from_secs(4);
/// Why a connection ends when what it's for is turned off here, or taken back.
pub(crate) use computer_link::messages::OFF;
/// How long the other end has to hang up once this one is done.
const LINGER: Duration = Duration::from_secs(1);
/// Frames read ahead of being handled. Past these, the sender waits.
const AHEAD: usize = 32;

/// See to `socket` until either end hangs up. The error is for the log.
pub async fn attend(service: &Rc<Service>, socket: TcpStream) -> Result<(), String> {
    socket.set_nodelay(true).map_err(|e| e.to_string())?;
    let (mut from, mut to) = socket.into_split();
    let (link, peer) = timeout(HANDSHAKE, shake(service, &mut from, &mut to))
        .await
        .map_err(|_| "it took too long to say who it is")??;
    log::info!("computersd: {} connected", peer.name);

    // Frames are read by a task of their own: giving up on half a frame would lose it.
    let (frames_in, frames) = mpsc::channel(AHEAD);
    let mut reading = tokio::task::spawn_local(async move {
        while let Ok(frame) = read_frame(&mut from).await {
            // Read on when nobody wants them any more: see below.
            let _ = frames_in.send(frame).await;
        }
    });
    let mut attending =
        Attending { service: service.clone(), link, peer, to, asked: false, wants: false, control: None };
    let result = attending.run(frames).await;
    attending.leave();
    // Closing a socket with something unread resets it, and then the other end may never
    // hear why this ended. So it's the one to hang up, unless it doesn't.
    let _ = attending.to.shutdown().await;
    let _ = timeout(LINGER, &mut reading).await;
    reading.abort();
    result
}

async fn shake(
    service: &Service,
    from: &mut OwnedReadHalf,
    to: &mut OwnedWriteHalf,
) -> Result<(Link, Peer), String> {
    let shared = service.shared().await.map_err(|e| e.message)?;
    let mut shake = Handshake::accept(&service.identity, &shared, &service.config.name);
    shake.read(&read_frame(from).await?).map_err(|e| e.to_string())?;
    write_frame(to, &shake.write().map_err(|e| e.to_string())?).await?;
    shake.read(&read_frame(from).await?).map_err(|e| e.to_string())?;
    shake.finish().map_err(|e| e.to_string())
}

/// The compositor's `control_start`, and which `control` it said that is.
struct Control {
    stream: Stream,
    id: u64,
}

pub(crate) struct Attending {
    pub service: Rc<Service>,
    link: Link,
    pub peer: Peer,
    to: OwnedWriteHalf,
    /// It has asked for control.
    asked: bool,
    /// It asked for control, and hasn't got it because the user must allow it.
    wants: bool,
    control: Option<Control>,
}

impl Attending {
    async fn run(&mut self, mut frames: mpsc::Receiver<Vec<u8>>) -> Result<(), String> {
        let mut changes = self.service.changes();
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                frame = frames.recv() => {
                    let Some(frame) = frame else { return Ok(()) };
                    heard = Instant::now();
                    let mut next = Some(self.open(&frame)?);
                    while let Some(request) = next {
                        next = match request {
                            Request::Messages { .. } if self.asked => {
                                return Err("it asked to show messages while it's here for control".into());
                            }
                            Request::Messages { version, sends } => return self.share(version, sends, frames).await,
                            Request::Input { events } => self.input(events, &mut frames).await?,
                            request => {
                                self.take(request).await?;
                                None
                            }
                        };
                    }
                }
                _ = changes.changed() => {
                    let (allowed, listening) = {
                        let known = self.service.known.borrow();
                        (known.allowed(&self.peer.key, Permission::Control), known.listening())
                    };
                    match allowed {
                        // It hasn't said yet what it's here for.
                        None if !self.asked && listening => {}
                        // Turned off, or removed.
                        None => {
                            self.leave();
                            self.say(&Reply::Ended { reason: OFF.into() }).await?;
                            return Ok(());
                        }
                        Some(true) if self.wants => self.start().await?,
                        Some(_) => {}
                    }
                }
                part = next_part(&mut self.control) => {
                    // The compositor says one thing at the start; after that, its end.
                    if part.is_none_or(|p| p.is_err()) {
                        self.leave();
                        self.say(&Reply::Ended { reason: "Ended there".into() }).await?;
                    }
                }
                () = sleep_until(heard + SILENCE) => return Err("it fell silent".into()),
            }
        }
    }

    async fn take(&mut self, request: Request) -> Result<(), String> {
        match request {
            Request::Ping => self.say(&Reply::Pong).await,
            Request::Start if self.control.is_some() => Ok(()),
            Request::Start => {
                if !self.service.known.borrow().on(Permission::Control) {
                    return self.say(&Reply::Ended { reason: OFF.into() }).await;
                }
                self.meet(Permission::Control)?;
                self.asked = true;
                let allowed = self.service.known.borrow().allowed(&self.peer.key, Permission::Control);
                if allowed == Some(true) {
                    return self.start().await;
                }
                self.wants = true;
                self.say(&Reply::Waiting).await
            }
            Request::Stop => {
                self.wants = false;
                self.leave();
                Ok(())
            }
            Request::Input { .. } => unreachable!("goes to `input`"),
            Request::Messages { .. } => unreachable!("goes to `share`"),
        }
    }

    /// Pass on `events`, and with them all the input that has come since. The mouse may
    /// say more in a second than the compositor answers while it's busy drawing: one at a
    /// time, they'd queue up, and the pointer would trail the hand ever further. Returns
    /// what came after them, if it has been read.
    async fn input(
        &mut self,
        mut events: Vec<ControlEvent>,
        frames: &mut mpsc::Receiver<Vec<u8>>,
    ) -> Result<Option<Request>, String> {
        let (mut requests, mut next) = (1, None);
        while let Ok(frame) = frames.try_recv() {
            match self.open::<Request>(&frame)? {
                Request::Input { events: more } if events.len() + more.len() <= MAX_CONTROL_EVENTS => {
                    events.extend(more);
                    requests += 1;
                }
                other => {
                    next = Some(other);
                    break;
                }
            }
        }
        // Sent before it heard that control ended.
        let Some(control) = &self.control else { return Ok(next) };
        let params = ControlInputParams { control: control.id, events };
        let params = serde_json::to_value(params).map_err(|e| e.to_string())?;
        match self.service.bus.request("compositor", scene::method::CONTROL_INPUT, params).await {
            Ok(v) => {
                let state = serde_json::from_value(v).map_err(|e| e.to_string())?;
                // The computer counts the answers, to know which of its input is still
                // on the way.
                for _ in 0..requests {
                    self.say(&Reply::State { state }).await?;
                }
            }
            Err(e) => {
                self.leave();
                self.say(&Reply::Ended { reason: e.to_string() }).await?;
            }
        }
        Ok(next)
    }

    /// List it as one that asks to do `what`. One that's removed while it's connected is
    /// listed again only when it asks again.
    pub fn meet(&mut self, what: Permission) -> Result<(), String> {
        let new = !self.service.known.borrow().has_asked(&self.peer.key, what);
        if !self.service.known.borrow_mut().met(&self.peer, what, now_ms()) {
            return Err("the list of computers is full".into());
        }
        self.service.change();
        if new {
            self.service.ask_user(&self.peer, what);
        }
        Ok(())
    }

    pub fn open<T: DeserializeOwned>(&mut self, frame: &[u8]) -> Result<T, String> {
        self.link.open(frame).map_err(|e| e.to_string())
    }

    /// Take control for this computer, which is allowed.
    async fn start(&mut self) -> Result<(), String> {
        self.wants = false;
        match self.ask_control().await {
            Ok((control, state)) => {
                self.control = Some(control);
                self.service.set_controlling(Some(&self.peer.key));
                self.say(&Reply::Started { state }).await
            }
            Err(reason) => self.say(&Reply::Ended { reason }).await,
        }
    }

    async fn ask_control(&self) -> Result<(Control, ControlState), String> {
        let bus = &self.service.bus;
        let mut stream = bus
            .request_stream("compositor", scene::method::CONTROL_START, Value::Null)
            .await
            .map_err(|e| e.to_string())?;
        let first = stream.next().await.ok_or("The desktop didn't answer")?.map_err(|e| e.to_string())?;
        let state: ControlState = serde_json::from_value(first).map_err(|e| e.to_string())?;
        Ok((Control { stream, id: state.control }, state))
    }

    /// Give up control, if it has it: dropping the stream tells the compositor.
    fn leave(&mut self) {
        if self.control.take().is_some() && self.service.is_controlling(&self.peer.key) {
            self.service.set_controlling(None);
        }
    }

    pub async fn say(&mut self, reply: &impl Serialize) -> Result<(), String> {
        let frame = self.link.seal(reply).map_err(|e| e.to_string())?;
        write_frame(&mut self.to, &frame).await
    }
}

/// What the compositor says next, or nothing, ever, while it isn't in control.
async fn next_part(control: &mut Option<Control>) -> Option<Result<Value, bus_client::CallError>> {
    match control {
        Some(c) => c.stream.next().await,
        None => std::future::pending().await,
    }
}

async fn read_frame(from: &mut OwnedReadHalf) -> Result<Vec<u8>, String> {
    let len = from.read_u16().await.map_err(|e| e.to_string())?;
    let mut frame = vec![0; len.into()];
    from.read_exact(&mut frame).await.map_err(|e| e.to_string())?;
    Ok(frame)
}

async fn write_frame(to: &mut OwnedWriteHalf, frame: &[u8]) -> Result<(), String> {
    let len = u16::try_from(frame.len()).map_err(|e| e.to_string())?;
    let out = [&len.to_be_bytes()[..], frame].concat();
    timeout(SEND, to.write_all(&out)).await.map_err(|_| "it stopped listening")?.map_err(|e| e.to_string())
}
