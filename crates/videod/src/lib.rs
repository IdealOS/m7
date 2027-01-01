//! The `video` service: a `Video`'s stream played into a surface (see
//! [`protocol::video`] for the methods).
//!
//! `open` reads the video from dbd as the app that asked (`"as"`), so dbd decides
//! whether it may, and gets the stream's bytes as a descriptor, which videod maps.
//! A thread of its own then plays it ([`player`]): it drives the hardware decoder
//! ([`source`]) and hands out each frame when it's due.
//!
//! A container's sound is played by audiod, from a copy of the same descriptor
//! ([`sound`]); frames are then shown by the sound's clock.
//!
//! The decoder writes frames into a few buffers of its own memory. Those go to the
//! compositor once, as NV12 dma-bufs, when it attaches; after that each frame is
//! just "buffer n". A buffer goes back to the decoder only when the compositor has
//! let go of it ([`wire::method::RELEASE`]) and it isn't the frame showing, which
//! is kept for the next attachment: a paused video shows again at once.

pub mod container;
pub mod cover;
pub mod cut;
mod describe;
pub mod hls;
pub mod lay;
pub mod player;
pub mod poster;
pub mod recode;
pub mod sound;
pub mod source;
pub mod stop;
pub mod stream;
pub mod ts;

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;

use bus_client::{CallError, Client, Incoming};
use protocol::bus::code as bus_code;
use protocol::bus::valid_app_id;
use protocol::db::{self, Doc};
use protocol::surface::{
    self as wire, AttachParams, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_Y_TILED, DRM_FORMAT_NV12,
    DRM_FORMAT_P010, DRM_FORMAT_P030, DmabufLayout, ReleaseParams, SizeParams, SurfacePart, columns_modifier,
};
use protocol::video::{
    self, DEFAULT_FRAME_RATE, Decodes, DescribeParams, MAX_SESSIONS, OpenVideoParams, PictureInfo,
    ProbeResult, SeekParams, SessionParams, VideoEvent, VideoInfo, code,
};
use protocol::{BusError, Sender};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc, oneshot};

use bus_client::service::{error, parse};
use player::{Command, Out};
use source::{Layout, MakeSource};
use stream::{Blob, Demux, Stream};

/// What videod needs to know.
#[derive(Clone)]
pub struct Config {
    /// Makes a stream's decoder.
    pub make_source: MakeSource,
    /// Makes an encoder, for cutting a video between keyframes.
    pub make_encoder: recode::MakeEncoder,
    /// Where a video being cut is written, until dbd has it: on the disk, as it may be
    /// bigger than memory.
    pub scratch: PathBuf,
    /// What that decoder takes.
    pub decodes: fn() -> Decodes,
}

impl Config {
    /// The device's decoder: the Pi 4's hardware, or a PC's graphics. Elsewhere, none.
    pub fn device() -> Config {
        #[cfg(target_os = "linux")]
        let (make_source, decodes): (MakeSource, fn() -> _) = (Arc::new(source::hardware), source::decodes);
        #[cfg(not(target_os = "linux"))]
        let (make_source, decodes): (MakeSource, fn() -> _) =
            (Arc::new(|_| Err("video decoding needs the device's hardware".into())), Decodes::default);
        Config {
            make_source,
            make_encoder: Arc::new(recode::hardware),
            decodes,
            scratch: bus_client::paths::state("video"),
        }
    }
}

/// Who a request is from: `app:ID`, `conn:N` or `service:NAME`. A system service
/// acting for an app (the compositor) says so with `"as"`, an app's id or
/// `conn:N` (an app run with `app-host --bundle` is a tool's connection). As pdfd's.
pub fn caller(from: Option<&Sender>, params: &mut Value) -> Result<String, BusError> {
    let on_behalf = params.as_object_mut().and_then(|p| p.remove("as"));
    match (from, on_behalf) {
        (Some(Sender::App { app, .. }), None) => Ok(format!("app:{app}")),
        (Some(Sender::App { .. }), Some(_)) => {
            Err(error(bus_code::PERMISSION_DENIED, "apps can't act for other apps"))
        }
        (_, Some(Value::String(app))) if valid_app_id(&app) => Ok(format!("app:{app}")),
        (_, Some(Value::String(conn)))
            if conn.strip_prefix("conn:").is_some_and(|n| n.parse::<u64>().is_ok()) =>
        {
            Ok(conn)
        }
        (_, Some(_)) => Err(error(bus_code::BAD_REQUEST, "`as` takes an app id")),
        (Some(Sender::Service(name)), None) => Ok(format!("service:{name}")),
        (Some(Sender::Conn(n)), None) => Ok(format!("conn:{n}")),
        (None, None) => Err(error(bus_code::BAD_REQUEST, "requests need a sender")),
    }
}

/// What the request loop hears besides requests.
enum Event {
    /// dbd answered for the `open` request `req`, and the stream was read.
    Fetched { req: u64, result: Result<Read, BusError> },
    /// A video's thread said something.
    Player { session: String, out: Out },
    /// A video's reads from its server are waiting on the network, or not any more.
    Network { session: String, waiting: bool },
    /// A `probe` request `req` is answered, with a poster (if `decoded`, it had
    /// the decoder).
    Probed { req: u64, result: Result<(ProbeResult, Option<Vec<u8>>), BusError>, decoded: bool },
}

/// An open video.
struct Session {
    /// Who opened it (`app:ID` or `conn:N`): only they may show or steer it.
    owner: String,
    /// The `open` request, whose stream its events go out on.
    open: u64,
    frame_rate: f64,
    commands: std_mpsc::Sender<Command>,
    /// Plays, pauses and seeks for the sound, while it has one.
    sound: Option<mpsc::UnboundedSender<sound::Set>>,
    /// The decoder's buffers, once it has read the stream's headers.
    buffers: Option<(Layout, Vec<OwnedFd>)>,
    /// The compositor's `attach` request, while it's attached.
    attach: Option<u64>,
    seq: u64,
    /// The buffer of the frame showing, kept from the decoder.
    current: Option<u32>,
    /// Buffers the compositor holds, by the frame it was sent (`seq`).
    held: HashMap<u32, u64>,
    /// Asked to play (and not paused or ended since), and a seek not yet shown:
    /// when a wait on the network holds it up.
    playing: bool,
    seeking: bool,
    /// Reads from the server are waiting, and the player waits on the sound.
    network: bool,
    sound_waits: bool,
    /// What the app was last told.
    buffering: bool,
}

impl Session {
    /// Whether playing is held up: on the sound, or, playing or seeking, on the network.
    fn held_up(&self) -> bool {
        self.sound_waits || (self.network && (self.playing || self.seeking))
    }

    /// Give buffer `index` back to the decoder, unless it's showing or held.
    fn free(&self, index: u32) {
        if self.current != Some(index) && !self.held.contains_key(&index) {
            let _ = self.commands.send(Command::Release(index));
        }
    }

    /// The attachment ended: whatever the compositor held is free, but the frame showing.
    fn detach(&mut self) {
        self.attach = None;
        for index in std::mem::take(&mut self.held).into_keys() {
            self.free(index);
        }
    }

    /// The part announcing the buffers, and their descriptors.
    fn buffers_part(&self) -> Option<(Value, Vec<OwnedFd>)> {
        let (l, fds) = self.buffers.as_ref()?;
        let fds = fds.iter().map(|f| f.try_clone()).collect::<Result<Vec<_>, _>>().ok()?;
        let modifier = match l.columns {
            None if l.tiled => DRM_FORMAT_MOD_Y_TILED,
            None => DRM_FORMAT_MOD_LINEAR,
            Some(c) => columns_modifier(c.rows),
        };
        let fourcc = match l.columns {
            _ if !l.ten => DRM_FORMAT_NV12,
            None => DRM_FORMAT_P010,
            Some(_) => DRM_FORMAT_P030,
        };
        let dmabuf = DmabufLayout {
            fourcc,
            modifier,
            chroma_offset: l.chroma_offset,
            colour: l.colour,
            ..DmabufLayout::default()
        };
        let part = SurfacePart::Buffers {
            width: l.width,
            height: l.height,
            stride: l.stride,
            count: fds.len() as u32,
            dmabuf: Some(dmabuf),
        };
        Some((serde_json::to_value(part).expect("serializes"), fds))
    }

    /// Send buffer `index` to the compositor, if attached: the part saying so.
    fn frame_part(&mut self, index: u32) -> Option<(u64, Value)> {
        let attach = self.attach?;
        self.seq += 1;
        self.held.insert(index, self.seq);
        let part = SurfacePart::Frame { buffer: index, seq: self.seq };
        Some((attach, serde_json::to_value(part).expect("serializes")))
    }
}

struct Videod {
    bus: Client,
    config: Config,
    sessions: HashMap<String, Session>,
    /// `open` requests waiting on dbd: who asked.
    fetching: HashMap<u64, String>,
    /// Poster frames being decoded: they hold the decoder too.
    posters: usize,
    /// Cuts coding pictures again: each has a copy, and the decoder too.
    coding: cut::Place,
    /// Where they ask for one.
    places: mpsc::UnboundedSender<oneshot::Sender<Option<cut::Place>>>,
    next: u64,
    events: mpsc::UnboundedSender<Event>,
    /// Held while a video is cut: one at a time, as each may fill much of the disk.
    cutting: Arc<Semaphore>,
}

/// Serve `video` on `bus` (which has claimed it) until the bus closes.
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let (events, mut heard) = mpsc::unbounded_channel();
    let (places, mut asked) = mpsc::unbounded_channel();
    let mut v = Videod {
        bus,
        config,
        sessions: HashMap::new(),
        fetching: HashMap::new(),
        posters: 0,
        coding: cut::Place::default(),
        places,
        next: 1,
        events,
        cutting: Arc::new(Semaphore::new(1)),
    };
    loop {
        tokio::select! {
            incoming = requests.next() => match incoming {
                Some(Incoming::Request { id, from, method, mut params, fds, .. }) => {
                    match caller(from.as_ref(), &mut params) {
                        Ok(who) if method == video::method::PROBE => {
                            if let Err(e) = v.probe(id, &who, fds) {
                                v.respond(id, Err(e)).await;
                            }
                        }
                        Ok(who) => v.request(id, &who, &method, params).await,
                        Err(e) => v.respond(id, Err(e)).await,
                    }
                }
                Some(Incoming::Cancel { id }) => v.cancel(id).await,
                None => break,
            },
            Some(event) = heard.recv() => v.event(event).await,
            Some(ask) = asked.recv() => {
                let _ = ask.send((!v.busy()).then(|| v.coding.clone()));
            }
        }
    }
    Ok(())
}

impl Videod {
    async fn respond(&self, id: u64, result: Result<Value, BusError>) {
        let _ = self.bus.respond(id, result).await;
    }

    async fn part(&self, id: u64, data: Value, fds: Vec<OwnedFd>) {
        let _ = self.bus.stream_with(id, data, fds).await;
    }

    async fn event_part(&self, id: u64, event: VideoEvent) {
        self.part(id, serde_json::to_value(event).expect("serializes"), Vec::new()).await;
    }

    async fn request(&mut self, id: u64, who: &str, method: &str, params: Value) {
        let result = match method {
            video::method::OPEN => match self.open(id, who, params) {
                // Answered with parts until the video closes.
                Ok(()) => return,
                Err(e) => Err(e),
            },
            video::method::PLAY => self.steer(who, params, Command::Play).await,
            video::method::PAUSE => self.steer(who, params, Command::Pause).await,
            video::method::SEEK => match parse::<SeekParams>(params) {
                Ok(p) => {
                    let to = if p.exact { Command::SeekExactly(p.frame) } else { Command::Seek(p.frame) };
                    self.steer(who, json!({"id": p.id}), to).await
                }
                Err(e) => Err(e),
            },
            video::method::DESCRIBE => {
                // The file is dbd's to send, and reading its header takes a while.
                let (bus, who) = (self.bus.clone(), who.to_owned());
                tokio::spawn(async move {
                    let result = describe(&bus, &who, params).await;
                    let _ = bus.respond(id, result).await;
                });
                return;
            }
            video::method::CUT_POINTS => {
                let (bus, who) = (self.bus.clone(), who.to_owned());
                let encoder = self.config.make_encoder.clone();
                tokio::spawn(async move {
                    let result = cut::points(&bus, &who, params, encoder).await;
                    let _ = bus.respond(id, result).await;
                });
                return;
            }
            video::method::CUT => {
                let (bus, who) = (self.bus.clone(), who.to_owned());
                let turn = self.cutting.clone();
                let tools = cut::Tools {
                    make_source: self.config.make_source.clone(),
                    make_encoder: self.config.make_encoder.clone(),
                    scratch: self.config.scratch.clone(),
                    places: self.places.clone(),
                };
                tokio::spawn(async move {
                    let _turn = turn.acquire_owned().await;
                    let result = cut::cut(&bus, &who, params, tools).await;
                    let _ = bus.respond(id, result).await;
                });
                return;
            }
            video::method::DECODES => {
                // It may have a driver to load.
                let (bus, decodes) = (self.bus.clone(), self.config.decodes);
                tokio::spawn(async move {
                    let result = tokio::task::spawn_blocking(decodes)
                        .await
                        .map(|d| serde_json::to_value(d).expect("serializes"))
                        .map_err(|e| error(bus_code::BAD_REQUEST, format!("looking for a decoder: {e}")));
                    let _ = bus.respond(id, result).await;
                });
                return;
            }
            wire::method::ATTACH => match self.attach(id, who, params).await {
                Ok(()) => return,
                Err(e) => Err(e),
            },
            // Frames are the video's size whatever the surface's: the compositor scales them.
            wire::method::RESIZE => {
                parse::<SizeParams>(params).and_then(|p| self.session(who, &p.id).map(|_| Value::Null))
            }
            wire::method::RELEASE => self.release(who, params),
            // Nothing in a video responds to input; the app has the controls.
            wire::method::INPUT => Ok(Value::Null),
            // A hidden video keeps playing (its sound goes on), so frames keep coming.
            wire::method::VISIBLE => Ok(Value::Null),
            other => Err(error(bus_code::BAD_REQUEST, format!("video has no method {other:?}"))),
        };
        self.respond(id, result).await;
    }

    async fn steer(&mut self, who: &str, params: Value, c: Command) -> Result<Value, BusError> {
        let p: SessionParams = parse(params)?;
        let s = self.session(who, &p.id)?;
        // Said here, not when the player hears it: it may be stuck on the network.
        match c {
            Command::Play => s.playing = true,
            Command::Pause => s.playing = false,
            Command::Seek(_) | Command::SeekExactly(_) => s.seeking = true,
            Command::Release(_) => {}
        }
        let _ = s.commands.send(c);
        self.tell_buffering(&p.id).await;
        Ok(Value::Null)
    }

    /// Tell `session`'s app if whether it's held up has changed.
    async fn tell_buffering(&mut self, session: &str) {
        let Some(s) = self.sessions.get_mut(session) else { return };
        let held = s.held_up();
        if held == s.buffering {
            return;
        }
        s.buffering = held;
        let open = s.open;
        log::info!("videod: video {session} {}", if held { "buffering" } else { "going on" });
        self.event_part(open, VideoEvent::Buffering { buffering: held }).await;
    }

    /// Session `id`, if it's `who`'s.
    fn session(&mut self, who: &str, id: &str) -> Result<&mut Session, BusError> {
        match self.sessions.get_mut(id) {
            Some(s) if s.owner != who => Err(error(bus_code::PERMISSION_DENIED, "that video isn't yours")),
            Some(s) => Ok(s),
            None => Err(error(bus_code::BAD_REQUEST, format!("no video {id:?}"))),
        }
    }

    fn open(&mut self, req: u64, who: &str, params: Value) -> Result<(), BusError> {
        let p: OpenVideoParams = parse(params)?;
        // Apps, and tools: a service has no window to show a video in.
        if !(who.starts_with("app:") || who.starts_with("conn:")) {
            return Err(error(bus_code::PERMISSION_DENIED, "videos are opened by apps"));
        }
        if self.busy() {
            return Err(error(bus_code::LIMIT_EXCEEDED, format!("{MAX_SESSIONS} videos are open already")));
        }
        self.fetching.insert(req, who.to_owned());
        let (bus, events, who) = (self.bus.clone(), self.events.clone(), who.to_owned());
        tokio::spawn(async move {
            let fetched = match &p.ticket {
                Some(ticket) => redeem(&bus, ticket).await,
                None => fetch(&bus, &who, &p.doc).await,
            };
            let result = match fetched {
                Ok(fetched) => {
                    // audiod can open a server's film while its picture is, from the same
                    // download: reading its header takes a while on a slow network.
                    let runtime = tokio::runtime::Handle::current();
                    let start = move |film: OwnedFd| {
                        let _in = runtime.enter();
                        Sound::start(&bus, sound::From::Served(film))
                    };
                    tokio::task::spawn_blocking(move || demux(fetched, start))
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()))
                        .map_err(|e| error(code::UNREADABLE, e))
                }
                Err(e) => Err(e),
            };
            let _ = events.send(Event::Fetched { req, result });
        });
        Ok(())
    }

    /// How many cuts have the decoder.
    fn cuts(&self) -> usize {
        Arc::strong_count(&self.coding) - 1
    }

    /// Whether every decoder slot is taken: by videos playing or opening, posters or cuts.
    fn busy(&self) -> bool {
        self.sessions.len() + self.fetching.len() + self.posters + self.cuts() >= MAX_SESSIONS
    }

    /// `probe`: what the video file in `fds` is, and its poster if the decoder's free.
    fn probe(&mut self, req: u64, who: &str, fds: Vec<OwnedFd>) -> Result<(), BusError> {
        // importd's (and tools') to ask: an app reads a video through dbd, as the app.
        if who.starts_with("app:") {
            return Err(error(bus_code::PERMISSION_DENIED, "probe is for system services"));
        }
        let [fd] = <[_; 1]>::try_from(fds)
            .map_err(|_| error(bus_code::BAD_REQUEST, "probe takes one descriptor: the file"))?;
        let decoded = !self.busy();
        if decoded {
            self.posters += 1;
        }
        let (make, events) = (self.config.make_source.clone(), self.events.clone());
        tokio::task::spawn_blocking(move || {
            let result = probed(&make, std::fs::File::from(fd), decoded);
            let _ = events.send(Event::Probed { req, result, decoded });
        });
        Ok(())
    }

    async fn event(&mut self, event: Event) {
        match event {
            Event::Probed { req, result, decoded } => {
                if decoded {
                    self.posters -= 1;
                }
                let reply = result.and_then(|(found, jpeg)| {
                    let fds = match jpeg {
                        Some(jpeg) => {
                            vec![anon_file(&jpeg).map_err(|e| error(code::UNREADABLE, e.to_string()))?]
                        }
                        None => Vec::new(),
                    };
                    Ok((serde_json::to_value(found).expect("serializes"), fds))
                });
                let _ = match reply {
                    Ok((v, fds)) => self.bus.respond_with(req, Ok(v), fds).await,
                    Err(e) => self.bus.respond(req, Err(e)).await,
                };
            }
            Event::Fetched { req, result } => {
                // Gone if the app gave up meanwhile.
                let Some(who) = self.fetching.remove(&req) else { return };
                match result {
                    Ok(read) => self.start(req, who, read).await,
                    Err(e) => self.respond(req, Err(e)).await,
                }
            }
            Event::Player { session, out } => self.heard(&session, out).await,
            Event::Network { session, waiting } => {
                if let Some(s) = self.sessions.get_mut(&session) {
                    s.network = waiting;
                    self.tell_buffering(&session).await;
                }
            }
        }
    }

    /// Start the thread playing `read`'s stream (and audiod its sound), for
    /// `open` request `req`.
    async fn start(&mut self, req: u64, owner: String, read: Read) {
        let Read { demux: stream, sound: sound_file, started, waiting } = read;
        let session = self.next.to_string();
        self.next += 1;
        if let Some(waiting) = waiting {
            let (events, id) = (self.events.clone(), session.clone());
            waiting.on_change(move |waiting| {
                let _ = events.send(Event::Network { session: id.clone(), waiting });
            });
        }
        let (commands, received) = std_mpsc::channel();
        let frame_rate = stream.frame_rate();
        let sound = started.or_else(|| sound_file.map(|from| Sound::start(&self.bus, from)));
        let clock = sound.as_ref().map(|s| s.clock.clone()).unwrap_or_default();
        let (make, events, id) = (self.config.make_source.clone(), self.events.clone(), session.clone());
        let spawned = std::thread::Builder::new().name(format!("video-{session}")).spawn(move || {
            player::run(&make, stream, clock, &received, |out| {
                let _ = events.send(Event::Player { session: id.clone(), out });
            });
        });
        if let Err(e) = spawned {
            log::error!("videod: no thread for a video: {e}");
            self.respond(req, Err(error(code::UNREADABLE, "videod is out of threads"))).await;
            return;
        }
        log::info!("videod: video {session} opening for {owner}");
        let s = Session {
            owner,
            open: req,
            frame_rate,
            commands,
            sound: sound.map(|s| s.sets),
            buffers: None,
            attach: None,
            seq: 0,
            current: None,
            held: HashMap::new(),
            playing: false,
            seeking: false,
            network: false,
            sound_waits: false,
            buffering: false,
        };
        self.sessions.insert(session, s);
    }

    async fn heard(&mut self, session: &str, out: Out) {
        let Some(s) = self.sessions.get_mut(session) else { return };
        match out {
            Out::NoDecoder(why) => {
                let open = s.open;
                self.close(session).await;
                log::warn!("videod: no decoder: {why}");
                self.respond(open, Err(error(code::NO_DECODER, why))).await;
            }
            Out::Ready { layout, buffers, frames } => {
                s.buffers = Some((layout, buffers));
                let opened = VideoEvent::Opened {
                    id: session.to_owned(),
                    width: layout.width,
                    height: layout.height,
                    frame_rate: s.frame_rate,
                    frames,
                };
                let (open, attach, part) = (s.open, s.attach, s.buffers_part());
                self.event_part(open, opened).await;
                if let (Some(attach), Some((part, fds))) = (attach, part) {
                    self.part(attach, part, fds).await;
                }
            }
            Out::Show(index) => {
                let old = s.current.replace(index);
                let sent = s.frame_part(index);
                if let Some(old) = old.filter(|&o| o != index) {
                    s.free(old);
                }
                if let Some((attach, part)) = sent {
                    self.part(attach, part, Vec::new()).await;
                }
            }
            Out::Ended => {
                s.playing = false;
                let open = s.open;
                self.event_part(open, VideoEvent::Ended).await;
                self.tell_buffering(session).await;
            }
            Out::Position { frame, playing } => {
                s.playing = playing;
                s.seeking = false;
                let open = s.open;
                self.event_part(open, VideoEvent::Position { frame, playing }).await;
                self.tell_buffering(session).await;
            }
            Out::Buffering(waits) => {
                s.sound_waits = waits;
                self.tell_buffering(session).await;
            }
            Out::Sound { frame, playing, seq } => {
                if let Some(sets) = &s.sound {
                    let position = f64::from(frame) / s.frame_rate;
                    let _ = sets.send(sound::Set { position, playing, seq });
                }
            }
            Out::Failed(reason) => {
                log::warn!("videod: video {session} failed: {reason}");
                let (open, opened) = (s.open, s.buffers.is_some());
                if opened {
                    self.event_part(open, VideoEvent::Failed { reason }).await;
                    self.close(session).await;
                    self.respond(open, Ok(Value::Null)).await;
                } else {
                    self.close(session).await;
                    self.respond(open, Err(error(code::UNREADABLE, reason))).await;
                }
            }
        }
    }

    async fn attach(&mut self, req: u64, who: &str, params: Value) -> Result<(), BusError> {
        let p: AttachParams = parse(params)?;
        if !p.dmabuf {
            return Err(error("unavailable", "video frames are dma-bufs, which this compositor can't show"));
        }
        let s = self.session(who, &p.id)?;
        // A video is shown in one place: a new attachment ends the old.
        let old = s.attach.take();
        s.detach();
        s.attach = Some(req);
        let buffers = s.buffers_part();
        let frame = match (&buffers, s.current) {
            (Some(_), Some(index)) => s.frame_part(index),
            _ => None,
        };
        if let Some(old) = old {
            self.respond(old, Ok(Value::Null)).await;
        }
        if let Some((part, fds)) = buffers {
            self.part(req, part, fds).await;
        }
        if let Some((_, part)) = frame {
            self.part(req, part, Vec::new()).await;
        }
        Ok(())
    }

    fn release(&mut self, who: &str, params: Value) -> Result<Value, BusError> {
        let p: ReleaseParams = parse(params)?;
        let s = self.session(who, &p.id)?;
        if s.held.get(&p.buffer) == Some(&p.seq) {
            s.held.remove(&p.buffer);
            s.free(p.buffer);
        }
        Ok(Value::Null)
    }

    /// Request `id` ended: an `open` closes its video, an `attach` detaches it.
    async fn cancel(&mut self, id: u64) {
        if self.fetching.remove(&id).is_some() {
            return;
        }
        if let Some(session) = self.sessions.iter().find(|(_, s)| s.open == id).map(|(k, _)| k.clone()) {
            self.close(&session).await;
            return;
        }
        if let Some(s) = self.sessions.values_mut().find(|s| s.attach == Some(id)) {
            s.detach();
        }
    }

    /// Close `session`: its thread stops (its commands end) and its attachment ends.
    async fn close(&mut self, session: &str) {
        let Some(s) = self.sessions.remove(session) else { return };
        log::info!("videod: video {session} closed");
        if let Some(attach) = s.attach {
            self.respond(attach, Ok(Value::Null)).await;
        }
    }
}

/// Read a container's header, and decode its poster frame if `decode`.
fn probed(
    make: &MakeSource,
    file: std::fs::File,
    decode: bool,
) -> Result<(ProbeResult, Option<Vec<u8>>), BusError> {
    let c = container::Container::open(file).map_err(|e| error(code::UNREADABLE, e))?;
    let (frames, frame_rate) = (c.frames(), c.frame_rate());
    let mut found = ProbeResult {
        width: c.size().map(|s| s.0),
        height: c.size().map(|s| s.1),
        frame_rate,
        frames,
        duration: c.duration(),
        sound: c.has_sound(),
        poster: false,
    };
    let jpeg = if decode {
        poster::poster(make, Box::new(c), poster::frame_for(frames, frame_rate))
            .map_err(|e| log::info!("videod: no poster frame: {e}"))
            .ok()
    } else {
        None
    };
    found.poster = jpeg.is_some();
    Ok((found, jpeg))
}

/// A file nobody else can open, holding `bytes`, read from the start.
fn anon_file(bytes: &[u8]) -> std::io::Result<OwnedFd> {
    use std::io::{Seek, Write};
    #[cfg(target_os = "linux")]
    let mut file = {
        // SAFETY: a constant name and flags.
        let fd = unsafe { libc::memfd_create(c"poster".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a new descriptor that nothing else owns.
        std::fs::File::from(unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) })
    };
    #[cfg(not(target_os = "linux"))]
    let mut file = {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("videod-poster-{}-{n}", std::process::id()));
        let f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
        std::fs::remove_file(&path)?;
        f
    };
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file.into())
}

/// A video's stream: a Video's, as dbd sent it, or one on a Jellyfin server.
enum Fetched {
    Blob {
        /// The blob.
        fd: OwnedFd,
        /// Its MIME type (the Video's `type`).
        mime: String,
        /// What the Video says its frame rate is (a raw stream doesn't say).
        frame_rate: f64,
    },
    /// A container file on a web server that takes Range requests: its address, and
    /// where its sound comes from if not the file.
    Http { url: String, sound: Option<protocol::audio::SoundParams> },
    /// A film the server converts as it's played: its playlist, where it's to play
    /// from first, and its sound.
    Live { url: String, start: f64, sound: Option<protocol::audio::SoundParams> },
}

/// A stream read, where its sound is if it may have some, and (one from a
/// server) who hears when reading it waits on the network.
struct Read {
    demux: Box<dyn Demux>,
    sound: Option<sound::From>,
    /// Its sound, if audiod was asked for it already.
    started: Option<Sound>,
    waiting: Option<httpfile::Waiting>,
}

/// A video's sound, being opened by audiod: it's closed once `sets` is dropped.
struct Sound {
    clock: Arc<sound::SoundClock>,
    sets: mpsc::UnboundedSender<sound::Set>,
}

impl Sound {
    fn start(bus: &Client, from: sound::From) -> Sound {
        let clock = Arc::new(sound::SoundClock::default());
        let (sets, heard) = mpsc::unbounded_channel();
        tokio::spawn(sound::link(bus.clone(), from, clock.clone(), heard));
        Sound { clock, sets }
    }
}

/// Read a stream's headers, by its type. A film's sound that's in its own file is
/// `start`ed, given a socket to read the file through.
fn demux(f: Fetched, start: impl FnOnce(OwnedFd) -> Sound) -> Result<Read, String> {
    let (fd, mime, frame_rate) = match f {
        Fetched::Blob { fd, mime, frame_rate } => (fd, mime, frame_rate),
        Fetched::Http { url, sound } => {
            let waiting = httpfile::Waiting::default();
            let film = httpfile::HttpFile::open(&url)?.watched_by(waiting.clone());
            let started = match &sound {
                Some(_) => None,
                None => Some(start(film.serve().map_err(|e| e.to_string())?)),
            };
            let c = container::Container::open_from(container::Origin::Http(film))?;
            // A live stream doesn't say where its sound starts: the file does.
            let sound = sound.map(|live| {
                let first = live.first.or(c.sound_start());
                sound::From::Url(protocol::audio::SoundParams { first, ..live })
            });
            return Ok(Read { demux: Box::new(c), sound, started, waiting: Some(waiting) });
        }
        Fetched::Live { url, start, sound } => {
            let waiting = httpfile::Waiting::default();
            let film = hls::Hls::open(&url, start, waiting.clone())?;
            let first = film.sound_start();
            let sound = sound.map(|s| protocol::audio::SoundParams { first: s.first.or(first), ..s });
            return Ok(Read {
                demux: Box::new(film),
                sound: sound.map(sound::From::Url),
                started: None,
                waiting: Some(waiting),
            });
        }
    };
    match mime.as_str() {
        "video/h264" => {
            let demux = Box::new(Stream::new(Box::new(Blob::map(&fd)?), frame_rate)?);
            Ok(Read { demux, sound: None, started: None, waiting: None })
        }
        "video/mp4" | "video/x-matroska" => {
            // audiod gets a copy; it's only told what to play, never the doc.
            let sound = fd.try_clone().map_err(|e| e.to_string())?;
            let demux = Box::new(container::Container::open(std::fs::File::from(fd))?);
            Ok(Read { demux, sound: Some(sound::From::File(sound)), started: None, waiting: None })
        }
        other => Err(format!("videos of type {other:?} can't be played")),
    }
}

/// `params` for dbd, asked as `who` if it's an app.
fn as_who(who: &str, mut params: Value) -> Value {
    if let Some(app) = who.strip_prefix("app:") {
        params["as"] = json!(app);
    }
    params
}

fn from_db(e: CallError) -> BusError {
    match e {
        CallError::Bus(e) => e,
        CallError::Disconnected => error(bus_code::SERVICE_GONE, "videod lost the bus"),
    }
}

/// Read `Video` `doc` from dbd as `who`: its stream.
async fn fetch(bus: &Client, who: &str, doc: &str) -> Result<Fetched, BusError> {
    let with_as = |params| as_who(who, params);
    let found =
        bus.request(db::SERVICE, db::method::GET, with_as(json!({"id": doc}))).await.map_err(from_db)?;
    let found: Doc = serde_json::from_value(found).map_err(|e| error(code::UNREADABLE, e.to_string()))?;
    if found.doc_type != "Video" {
        return Err(error(bus_code::BAD_REQUEST, format!("{doc} is a {}, not a Video", found.doc_type)));
    }
    let hash = found
        .data
        .get("video")
        .and_then(|b| b.get("$blob"))
        .and_then(Value::as_str)
        .ok_or_else(|| error(code::UNREADABLE, "the Video has no stream"))?;
    let mime = found.data.get("type").and_then(Value::as_str).unwrap_or("video/h264").to_owned();
    let frame_rate = found
        .data
        .get("frameRate")
        .and_then(Value::as_f64)
        .filter(|r| (1.0..=120.0).contains(r))
        .unwrap_or(DEFAULT_FRAME_RATE);
    let mut reply = bus
        .request_with(db::SERVICE, db::method::GET_BLOB, with_as(json!({"hash": hash})), Vec::new(), None)
        .await
        .map_err(from_db)?;
    let fd = reply.fds.pop().ok_or_else(|| error(code::UNREADABLE, "dbd sent no blob"))?;
    Ok(Fetched::Blob { fd, mime, frame_rate })
}

/// What `who`'s `Video` holds, for `describe`.
async fn describe(bus: &Client, who: &str, params: Value) -> Result<Value, BusError> {
    let p: DescribeParams = parse(params)?;
    let Fetched::Blob { fd, mime, frame_rate } = fetch(bus, who, &p.doc).await? else {
        return Err(error(code::UNREADABLE, "the Video has no file"));
    };
    let read = move || -> Result<VideoInfo, String> {
        let file = std::fs::File::from(fd);
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        if mime == "video/h264" {
            // A raw stream has no header to say more.
            let picture = PictureInfo {
                codec: Some("h264".into()),
                frame_rate: Some(frame_rate),
                ..PictureInfo::default()
            };
            return Ok(VideoInfo { size: Some(size), picture: Some(picture), ..VideoInfo::default() });
        }
        Ok(container::Container::open(file)?.info(Some(size)))
    };
    let info = tokio::task::spawn_blocking(read).await.unwrap_or_else(|e| Err(e.to_string()));
    info.map(|i| serde_json::to_value(i).expect("serializes")).map_err(|e| error(code::UNREADABLE, e))
}

/// Trade a ticket the app had from jellyfind for the stream's address. Only
/// videod may: the address carries the server's access token.
async fn redeem(bus: &Client, ticket: &str) -> Result<Fetched, BusError> {
    let v = bus
        .request(protocol::jellyfin::SERVICE, protocol::jellyfin::method::REDEEM, json!({"ticket": ticket}))
        .await
        .map_err(|e| match e {
            CallError::Bus(e) => e,
            CallError::Disconnected => error(bus_code::SERVICE_GONE, "videod lost the bus"),
        })?;
    let r: protocol::jellyfin::RedeemResult =
        serde_json::from_value(v).map_err(|_| error(code::UNREADABLE, "jellyfin gave no stream"))?;
    Ok(match r.live {
        Some(live) => Fetched::Live { url: r.url, start: live.start, sound: r.sound },
        None => Fetched::Http { url: r.url, sound: r.sound },
    })
}
