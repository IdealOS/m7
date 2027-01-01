//! The `audio` service: plays `Track` documents, and owns the queue.
//!
//! Three parts, so a slow request never interrupts the sound:
//!
//! - this service, on the bus: requests, the queue, what's playing;
//! - the decoder thread ([`player`]): reads each track's blob (an open file db
//!   hands over), decodes it ([`decode`]), converts it to the output's rate
//!   ([`resample`]) and fills a ring buffer;
//! - the output ([`output`]): the sound device's callback mixes from the ring.
//!
//! It also records from a microphone ([`input`]), while something asks it to, and gives
//! recordings of the screen a copy of what it's playing ([`tap`]).
//!
//! The decoder says at which output frame each track begins; the mixer counts the
//! frames it plays. Comparing the two, the service knows which track is audible
//! and where in it, and that's what `status` and `watch` report. When a track is
//! heard to its end, its `playCount` and `lastPlayed` are updated.

pub mod auto;
pub mod bluetooth;
pub mod chime;
pub mod decode;
pub mod gain;
pub mod input;
pub mod output;
pub mod pipe;
pub mod player;
pub mod priority;
pub mod queue;
pub mod resample;
pub mod sound;
pub mod tap;

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bus_client::{CallError, Client, Incoming};
use protocol::audio::{
    ALARMS_AT_ZERO_KEY, AUTO_SWITCH_KEY, AudioStatus, EnqueueParams, INPUT_KEY, IndexParams, InputsResult,
    LEVELING_KEY, Leveling, MAX_QUEUE, OUTPUT_KEY, OutputsResult, PlayParams, PlayState, QueueItem,
    RECORD_RATE, RECORD_RATES, RecordOpened, RecordParams, Repeat, RepeatParams, SeekParams, ShuffleParams,
    SoundEvent, SoundFileParams, SoundParams, SoundSetParams, VolumeParams, code, method,
};
use protocol::bus::code as bus_code;
use protocol::db::{self, DocsResult};
use protocol::perm;
use protocol::{BusError, Sender};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

use bus_client::service::{bad_request, error, parse, to_value};
use gain::ReplayGain;
use output::{Output, Shared, Watchdog};
use player::{Cmd, Event, Input, Load};
use queue::{Key, Queue, Source, Wrap};
use sound::{Sound, Voice};

/// How often the service checks which track is audible.
pub const TICK: Duration = Duration::from_millis(100);
/// Within this many seconds of a track's start, `previous` goes to the track
/// before; after it, back to the start of this one.
pub const RESTART_AFTER: f64 = 3.0;

/// How audiod plays.
#[derive(Debug, Clone)]
pub struct Config {
    /// The sound device: the one with this id, or any whose name contains it;
    /// `None` for the default. The `audio.output` setting, once read, decides.
    pub device: Option<String>,
    /// Play to nowhere, keeping time (no sound device; for tests and machines
    /// without sound).
    pub silent: bool,
    /// Record a test tone in place of a microphone. For tests.
    pub tone_input: bool,
    /// How fast silent output runs: 1 is real time.
    pub speed: f64,
    pub volume: f32,
}

impl Default for Config {
    fn default() -> Config {
        Config { device: None, silent: false, tone_input: false, speed: 1.0, volume: 0.8 }
    }
}

/// The audio path: the output, the decoder threads (music, and a video's sound),
/// and how to reach them.
pub struct Engine {
    output: Output,
    shared: Arc<Shared>,
    cmds: std::sync::mpsc::Sender<Cmd>,
    events: UnboundedReceiver<Event>,
    sound: Voice,
    sound_events: UnboundedReceiver<Event>,
    /// Where the chime is written, to play over the rest.
    chime: rtrb::Producer<f32>,
    /// Where synthd's sound is written, to play over the rest.
    synth: rtrb::Producer<f32>,
    /// Where apps' own sound is written, a ring for each stream of it.
    apps: Vec<rtrb::Producer<f32>>,
    tap: tap::Reader,
    config: Config,
    /// The output asked for (`config.device`) couldn't be opened, so this is
    /// another one.
    fallback: bool,
}

impl Engine {
    /// Set to make the output stop asking for frames, as if its device had been
    /// unplugged (silent outputs only). For tests.
    #[doc(hidden)]
    pub fn unplug_switch(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.output.unplug_switch()
    }

    /// Open the output (the default one if the one asked for isn't there, and
    /// silent if there's no sound device at all) and start the decoder thread.
    pub fn start(config: &Config) -> Engine {
        Engine::build(config, false).expect("start always opens an output")
    }

    /// Open only the output asked for (`config.device`), with no fallback:
    /// `None` if it isn't there. Checking for a lost output this way keeps the
    /// stream it opens, rather than opening it once to see and again to play,
    /// which a Bluetooth headset can take badly (a suspend racing the reopen).
    pub fn try_start(config: &Config) -> Option<Engine> {
        Engine::build(config, true)
    }

    fn build(config: &Config, only_chosen: bool) -> Option<Engine> {
        let shared = Shared::new(config.volume.clamp(0.0, 1.0));
        let sound_shared = Shared::new(0.0);
        type Rings = Arc<Mutex<Option<output::Producers>>>;
        let ring: Rings = Arc::new(Mutex::new(None));
        let make = |shared: Arc<Shared>, ring: Rings| {
            let sound_shared = sound_shared.clone();
            move |rate: u32| {
                let (producers, mixer) = output::rings(rate, shared, sound_shared);
                *ring.lock().unwrap() = Some(producers);
                mixer
            }
        };
        let mut fallback = false;
        let output = if config.silent {
            Output::null(output::DEFAULT_RATE, config.speed, make(shared.clone(), ring.clone()))
        } else {
            let chosen = match &config.device {
                Some(d) => Output::device(Some(d), make(shared.clone(), ring.clone())).map_err(|e| {
                    // Looking again for a lost output fails quietly, every few seconds.
                    if !only_chosen {
                        log::warn!("audiod: {e}; playing to the default output");
                    }
                    fallback = true;
                }),
                None => Err(()),
            };
            if only_chosen && chosen.is_err() {
                return None;
            }
            match chosen.or_else(|()| Output::device(None, make(shared.clone(), ring.clone()))) {
                Ok(o) => o,
                Err(e) => {
                    log::warn!("audiod: {e}; playing silently");
                    Output::null(output::DEFAULT_RATE, 1.0, make(shared.clone(), ring.clone()))
                }
            }
        };
        let output::Producers { music: producer, sound: sound_producer, chime, synth, apps, tap } =
            ring.lock().unwrap().take().expect("the output made the rings");
        let (cmds, cmd_rx) = std::sync::mpsc::channel();
        let (event_tx, events) = tokio::sync::mpsc::unbounded_channel();
        // The threads end when their `cmds` are dropped.
        player::spawn(output.rate, shared.clone(), producer, cmd_rx, event_tx);
        let (sound, sound_events) = Voice::spawn(output.rate, sound_shared, sound_producer);
        log::info!(
            "audiod: playing to {} at {} Hz",
            output.name.as_deref().unwrap_or("nowhere (silent)"),
            output.rate
        );
        Some(Engine {
            output,
            shared,
            cmds,
            events,
            sound,
            sound_events,
            chime,
            synth,
            apps,
            tap,
            config: config.clone(),
            fallback,
        })
    }
}

/// Where a track begins in the stream.
#[derive(Debug, Clone, PartialEq)]
struct Mark {
    key: Key,
    frame: u64,
    start: f64,
    duration: Option<f64>,
}

struct Service {
    bus: Client,
    shared: Arc<Shared>,
    cmds: std::sync::mpsc::Sender<Cmd>,
    rate: u32,
    output: Option<String>,
    output_id: Option<String>,
    /// How audiod was started, for starting again on another output.
    config: Config,
    /// The `audio.output` setting, once read (`Some(None)`: there's none).
    chosen: Option<Option<String>>,
    leveling: Leveling,
    queue: Queue,
    state: PlayState,
    shuffle: bool,
    repeat: Repeat,
    error: Option<String>,
    /// The track playing, paused, or to play next.
    current: Option<Key>,
    /// Bumped whenever the stream is dropped, so stale events are ignored.
    epoch: u64,
    /// The track heard now, and tracks decoded but not heard yet.
    mark: Option<Mark>,
    pending: VecDeque<Mark>,
    /// Where the stream ends, once nothing follows.
    finished_at: Option<u64>,
    /// The position when not playing.
    hold: f64,
    /// What the decoder was last told follows a track.
    told: Option<(Key, Option<Key>)>,
    /// Tracks that failed in a row; past the queue's length, playing stops.
    failures: usize,
    watchers: Vec<u64>,
    dirty: bool,
    /// Notices the output going (unplugged, switched off, out of range).
    watchdog: Watchdog,
    /// The chosen output isn't there: audiod plays to another and waits for it.
    lost: bool,
    /// When next to look for the lost output.
    retry_at: Instant,
    /// Playing to headsets as they connect.
    auto: auto::AutoSwitch,
    /// The `audio.auto_switch` setting.
    auto_switch: bool,
    /// When next to look at the headsets connected.
    headsets_at: Instant,
    /// The system bus, for looking at them.
    bt: bluetooth::Bus,
    /// The video sound's decoder thread, and the sound it plays, if any.
    voice: Voice,
    sound: Option<Sound>,
    /// Sounds opened, for their ids.
    sounds: u64,
    /// Where the chime is written (the output's ring for it). In a mutex only
    /// so that the service is `Sync`, as a ring's end isn't.
    chime: Mutex<rtrb::Producer<f32>>,
    /// The synth ring, while no `synth` stream has it (in a mutex as the
    /// chime is, so the service is `Sync`).
    synth_ring: Mutex<Option<rtrb::Producer<f32>>>,
    /// The `synth` stream from synthd, and the thread reading its pipe.
    synth: Option<pipe::Link>,
    /// The rings for apps' own sound that no `samples` stream has.
    app_rings: Mutex<Vec<rtrb::Producer<f32>>>,
    /// The `samples` streams, and the threads reading their pipes.
    apps: Vec<pipe::Link>,
    /// The `audio.input` setting: the microphone chosen.
    chosen_input: Option<String>,
    /// The apps holding the `microphone` capability. None until permd's grants
    /// are known.
    listeners: HashSet<String>,
    /// The reading end of the copy a `tap` gives out, of the output open now.
    played: tap::Slot,
    /// The `tap` stream, and where its thread says it has ended.
    tap: Option<tap::Tap>,
    tap_ended: tokio::sync::mpsc::UnboundedSender<u64>,
    /// What's being recorded, and for whom.
    recording: Option<Listener>,
}

/// Someone recording from the microphone.
struct Listener {
    /// The `record` stream.
    stream: u64,
    from: Option<Sender>,
    /// The app it's for, which must hold `microphone`: the one asking, or the
    /// one a service asks for.
    app: Option<String>,
    recording: input::Recording,
}

impl Listener {
    /// Who it is, as `status` says.
    fn who(&self) -> String {
        match (&self.app, &self.from) {
            (Some(app), _) | (None, Some(Sender::App { app, .. })) => app.clone(),
            (None, Some(Sender::Service(name))) => name.clone(),
            (None, Some(Sender::Conn(_)) | None) => "tool".into(),
        }
    }
}

/// What the decoder threads say: the music's, and the video sound's.
struct Events {
    music: UnboundedReceiver<Event>,
    sound: UnboundedReceiver<Event>,
}

/// How often to look for an output that went, to go back to it.
const RETRY: Duration = Duration::from_secs(3);

/// How often to look at the Bluetooth headsets connected, to play to one that
/// has just connected.
const HEADSETS_EVERY: Duration = Duration::from_secs(2);

/// Serve `engine` on `bus`, which must already have claimed `audio`.
pub async fn serve(bus: Client, engine: Engine) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let Engine { output, shared, cmds, events, sound, sound_events, chime, synth, apps, tap, config, .. } =
        engine;
    let mut events = Events { music: events, sound: sound_events };
    let (settings_tx, mut settings) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(follow_settings(bus.clone(), settings_tx.clone()));
    tokio::spawn(follow_grants(bus.clone(), settings_tx));
    let (tap_ended, mut taps) = tokio::sync::mpsc::unbounded_channel();
    let seed =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let mut s = Service {
        bus: bus.clone(),
        shared,
        cmds,
        rate: output.rate,
        output: output.name.clone(),
        output_id: output.id.clone(),
        config,
        chosen: None,
        leveling: Leveling::default(),
        queue: Queue::new(seed),
        state: PlayState::Stopped,
        shuffle: false,
        repeat: Repeat::Off,
        error: None,
        current: None,
        epoch: 0,
        mark: None,
        pending: VecDeque::new(),
        finished_at: None,
        hold: 0.0,
        told: None,
        failures: 0,
        watchers: Vec::new(),
        dirty: false,
        watchdog: Watchdog::new(Instant::now()),
        lost: false,
        retry_at: Instant::now(),
        auto: auto::AutoSwitch::default(),
        auto_switch: true,
        headsets_at: Instant::now(),
        bt: bluetooth::Bus::default(),
        voice: sound,
        sound: None,
        sounds: 0,
        chime: Mutex::new(chime),
        synth_ring: Mutex::new(Some(synth)),
        synth: None,
        app_rings: Mutex::new(apps),
        apps: Vec::new(),
        chosen_input: None,
        listeners: HashSet::new(),
        played: Arc::new(Mutex::new(tap)),
        tap: None,
        tap_ended,
        recording: None,
    };
    let mut output = Some(output);
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            incoming = requests.next() => match incoming {
                Some(Incoming::Request { id, from, method, params, stream, fds, .. }) => {
                    s.request(id, from, &method, params, stream, fds).await;
                }
                Some(Incoming::Cancel { id }) => {
                    s.watchers.retain(|w| *w != id);
                    s.sound_cancelled(id);
                    s.synth_cancelled(id).await;
                    s.samples_cancelled(id).await;
                    s.record_cancelled(id).await;
                    s.end_tap(id, None).await;
                }
                None => break,
            },
            Some(event) = events.music.recv() => s.event(event).await,
            Some(event) = events.sound.recv() => s.sound_event(event),
            Some(id) = taps.recv() => s.end_tap(id, Some(Ok(Value::Null))).await,
            Some(change) = settings.recv() => match change {
                Setting::Leveling(l) => s.set_leveling(l).await,
                Setting::AutoSwitch(on) => s.auto_switch = on,
                Setting::AlarmsAtZero(on) => s.shared.alarms_at_zero.store(on, Ordering::Relaxed),
                Setting::Input(id) => s.chosen_input = id,
                Setting::Listeners(apps) => {
                    s.listeners = apps;
                    s.stop_ungranted().await;
                }
                Setting::Output(id) => {
                    // With no setting at first, stay on the output audiod started with.
                    let started = s.chosen.is_none() && id.is_none();
                    if s.chosen.as_ref() != Some(&id) {
                        s.chosen = Some(id.clone());
                        if !started {
                            // A choice replaces a headset switched to, and any output
                            // audiod was waiting for; if
                            // the one chosen isn't there, wait for it instead.
                            s.auto.clear();
                            s.lost = s.switch_output(&mut output, &mut events, id).await;
                            s.retry_at = Instant::now() + RETRY;
                        }
                    }
                }
            },
            _ = tick.tick() => {
                s.sync();
                s.sound_tick().await;
                s.record_tick().await;
                s.watch_output(&mut output, &mut events).await;
                s.watch_headsets(&mut output, &mut events).await;
            }
        }
        if s.dirty {
            s.dirty = false;
            if !s.watchers.is_empty() {
                let v = to_value(s.status());
                for &w in &s.watchers {
                    let _ = s.bus.stream(w, v.clone()).await;
                }
            }
        }
    }
    drop(output);
    Ok(())
}

impl Service {
    async fn request(
        &mut self,
        id: u64,
        from: Option<Sender>,
        method: &str,
        params: Value,
        stream: bool,
        fds: Vec<std::os::fd::OwnedFd>,
    ) {
        if method == method::SOUND {
            if let Err(e) = self.open_sound(id, from.as_ref(), stream, params, fds).await {
                let _ = self.bus.respond(id, Err(e)).await;
            }
            return;
        }
        if method == method::SYNTH {
            if let Err(e) = self.open_synth(id, from.as_ref(), stream, fds).await {
                let _ = self.bus.respond(id, Err(e)).await;
            }
            return;
        }
        if method == method::SAMPLES {
            if let Err(e) = self.open_samples(id, stream, fds).await {
                let _ = self.bus.respond(id, Err(e)).await;
            }
            return;
        }
        if method == method::RECORD {
            if let Err(e) = self.open_record(id, from, stream, params, fds).await {
                let _ = self.bus.respond(id, Err(e)).await;
            }
            return;
        }
        if method == method::TAP {
            if let Err(e) = self.open_tap(id, from.as_ref(), stream, fds).await {
                let _ = self.bus.respond(id, Err(e)).await;
            }
            return;
        }
        if method == method::INPUTS {
            let (tone, chosen) = (self.config.tone_input, self.chosen_input.clone());
            let found = tokio::task::spawn_blocking(move || {
                if tone {
                    let inputs = vec![input::stand_in()];
                    return InputsResult { current: Some(inputs[0].id.clone()), inputs };
                }
                let inputs = input::inputs();
                let default = input::default_input();
                let current =
                    input::pick(&inputs, chosen.as_deref(), default.as_deref()).map(|i| i.id.clone());
                InputsResult { inputs, current }
            });
            let result = found.await.unwrap_or(InputsResult { inputs: Vec::new(), current: None });
            let _ = self.bus.respond(id, Ok(to_value(result))).await;
            return;
        }
        if method == method::SOUND_SET {
            let answer = self.set_sound(params).map(|()| Value::Null);
            let _ = self.bus.respond(id, answer).await;
            return;
        }
        if method == method::OUTPUTS {
            bluetooth::refresh(&mut self.bt).await;
            let outputs = tokio::task::spawn_blocking(output::outputs).await.unwrap_or_default();
            let current = self.output_id.clone().filter(|c| outputs.iter().any(|o| &o.id == c));
            let _ = self.bus.respond(id, Ok(to_value(OutputsResult { outputs, current }))).await;
            return;
        }
        if method == method::WATCH {
            if stream {
                let _ = self.bus.stream(id, to_value(self.status())).await;
                self.watchers.push(id);
            } else {
                let e = bad_request("watch must be sent as a streamed request");
                let _ = self.bus.respond(id, Err(e)).await;
            }
            return;
        }
        let answer = match self.call(from.as_ref(), method, params).await {
            Ok(()) => Ok(to_value(self.status())),
            Err(e) => Err(e),
        };
        let _ = self.bus.respond(id, answer).await;
    }

    async fn call(&mut self, from: Option<&Sender>, m: &str, params: Value) -> Result<(), BusError> {
        match m {
            method::STATUS => return Ok(()),
            method::PLAY => {
                let p: PlayParams = parse(params)?;
                let items = self.tracks(from, &p.tracks).await?;
                if p.start as usize >= items.len() {
                    return Err(error(
                        code::NOT_FOUND,
                        format!("no track {} in a list of {}", p.start, items.len()),
                    ));
                }
                let keys = self.queue.replace(items);
                let first = keys[p.start as usize];
                if self.shuffle {
                    self.queue.set_shuffle(true, None);
                    self.queue.move_to_front(first);
                }
                self.error = None;
                self.failures = 0;
                self.play_from(first, 0.0).await;
            }
            method::ENQUEUE => {
                let p: EnqueueParams = parse(params)?;
                let items = self.tracks(from, &p.tracks).await?;
                if self.queue.len() + items.len() > MAX_QUEUE {
                    return Err(error(code::TOO_MANY, format!("the queue holds at most {MAX_QUEUE} tracks")));
                }
                let keys = self.queue.enqueue(items, if p.next { self.current } else { None });
                if self.current.is_none() {
                    self.current = keys.first().copied();
                }
                self.recheck_next().await;
            }
            method::PAUSE => self.pause(),
            method::RESUME => self.resume().await?,
            method::TOGGLE => match self.state {
                PlayState::Playing => self.pause(),
                _ => self.resume().await?,
            },
            method::STOP => {
                self.stop();
                self.hold = 0.0;
            }
            method::NEXT => {
                let cur = self.current.ok_or_else(empty)?;
                let wrap = if self.repeat == Repeat::Off { Wrap::No } else { Wrap::Yes };
                match self.queue.step(cur, 1, wrap) {
                    Some(k) => self.go_to(k, 0.0).await,
                    None => self.run_out(),
                }
            }
            method::PREVIOUS => {
                let cur = self.current.ok_or_else(empty)?;
                let wrap = if self.repeat == Repeat::Off { Wrap::No } else { Wrap::Yes };
                let target =
                    if self.position() > RESTART_AFTER { None } else { self.queue.step(cur, -1, wrap) };
                self.go_to(target.unwrap_or(cur), 0.0).await;
            }
            method::JUMP => {
                let p: IndexParams = parse(params)?;
                let k = self.queue.key_at(p.index as usize).ok_or_else(|| no_index(p.index))?;
                self.error = None;
                self.failures = 0;
                self.play_from(k, 0.0).await;
            }
            method::REMOVE => {
                let p: IndexParams = parse(params)?;
                let k = self.queue.key_at(p.index as usize).ok_or_else(|| no_index(p.index))?;
                self.remove(k).await;
            }
            method::CLEAR => {
                self.stop();
                self.queue.clear();
                self.current = None;
                self.hold = 0.0;
            }
            method::SEEK => {
                let p: SeekParams = parse(params)?;
                let cur = self.current.ok_or_else(empty)?;
                let mut to = if p.position.is_finite() { p.position.max(0.0) } else { 0.0 };
                if let Some(d) = self.duration() {
                    to = to.min(d);
                }
                if self.state == PlayState::Stopped {
                    self.hold = to;
                } else {
                    self.start(cur, to).await;
                }
            }
            method::VOLUME => {
                let p: VolumeParams = parse(params)?;
                let v = if p.volume.is_finite() { p.volume } else { 0.0 };
                self.shared.set_volume(v);
            }
            method::CHIME => {
                // Over a chime still playing, the new one plays after it, as far as the ring has room.
                let samples = chime::samples(self.rate);
                let mut ring = self.chime.lock().unwrap();
                let n = samples.len().min(ring.slots()) & !1;
                if let Ok(chunk) = ring.write_chunk_uninit(n) {
                    chunk.fill_from_iter(samples.into_iter().take(n));
                }
                return Ok(());
            }
            method::SHUFFLE => {
                let p: ShuffleParams = parse(params)?;
                self.shuffle = p.on;
                self.queue.set_shuffle(p.on, self.current);
                self.recheck_next().await;
            }
            method::REPEAT => {
                let p: RepeatParams = parse(params)?;
                self.repeat = p.repeat;
                self.recheck_next().await;
            }
            other => return Err(bad_request(format!("audio has no method {other:?}"))),
        }
        self.dirty = true;
        Ok(())
    }

    /// The queue entries for track ids, read as the caller.
    async fn tracks(
        &self,
        from: Option<&Sender>,
        ids: &[String],
    ) -> Result<Vec<(QueueItem, Source)>, BusError> {
        if ids.is_empty() {
            return Err(bad_request("no tracks given"));
        }
        if ids.len() > MAX_QUEUE {
            return Err(error(code::TOO_MANY, format!("the queue holds at most {MAX_QUEUE} tracks")));
        }
        let mut unique: Vec<&String> = ids.iter().collect();
        unique.sort();
        unique.dedup();
        let mut q = json!({"type": "Track", "where": {"$id": unique}, "limit": unique.len()});
        if let Some(Sender::App { app, .. }) = from {
            q["as"] = json!(app);
        }
        let found: DocsResult = self.db(db::method::QUERY, q).await?;
        ids.iter()
            .map(|id| {
                let doc = found
                    .docs
                    .iter()
                    .find(|d| &d.id == id)
                    .ok_or_else(|| error(code::NOT_FOUND, format!("{id} isn't a Track you may read")))?;
                let text = |k: &str| doc.data.get(k).and_then(Value::as_str).map(str::to_owned);
                let blob = |k: &str| {
                    doc.data.get(k).and_then(|v| v.get("$blob")).and_then(Value::as_str).map(str::to_owned)
                };
                let audio =
                    blob("audio").ok_or_else(|| error(code::NOT_FOUND, format!("{id} has no audio")))?;
                let item = QueueItem {
                    id: id.clone(),
                    title: text("title").unwrap_or_else(|| "Untitled".into()),
                    artist: text("artist"),
                    album: text("album"),
                    duration: doc.data.get("duration").and_then(Value::as_f64),
                    artwork: blob("artwork"),
                };
                Ok((item, Source { audio, gain: ReplayGain::from_doc(doc.data.get("replayGain")) }))
            })
            .collect()
    }

    /// What to scale track `key`'s samples by, as levelling is set now.
    fn gain(&self, key: Key) -> f32 {
        self.queue.get(key).map_or(1.0, |e| e.gain.factor(self.leveling))
    }

    /// Level loudness another way, from where the music is now.
    async fn set_leveling(&mut self, leveling: Leveling) {
        if self.leveling == leveling {
            return;
        }
        log::info!("audiod: levelling {leveling:?}");
        self.leveling = leveling;
        if self.state != PlayState::Stopped {
            self.restart_here().await;
        }
    }

    /// The output to play to: a headset switched to as it connected, the one
    /// chosen, or the one audiod started with.
    fn wanted(&self) -> Option<String> {
        self.auto
            .using()
            .map(str::to_owned)
            .or_else(|| self.chosen.clone().flatten())
            .or_else(|| self.config.device.clone())
    }

    /// Play to a headset as it connects, and go back to the output chosen,
    /// paused, as it leaves (see [`auto`]). Runs every tick, looking every
    /// [`HEADSETS_EVERY`].
    async fn watch_headsets(&mut self, output: &mut Option<Output>, events: &mut Events) {
        let now = Instant::now();
        if now < self.headsets_at {
            return;
        }
        self.headsets_at = now + HEADSETS_EVERY;
        // Not known this time (the system bus was slow): look again next time.
        let Some(connected) = bluetooth::refresh(&mut self.bt).await else { return };
        match self.auto.update(&connected, self.auto_switch) {
            auto::Change::None => {}
            // Chosen, and found again by the retry already.
            auto::Change::SwitchTo(id) if self.output_id.as_deref() == Some(id.as_str()) => self.auto.clear(),
            auto::Change::SwitchTo(id) => {
                log::info!("audiod: {id} connected; playing to it");
                // Going on as before, playing or paused, as phones do.
                self.lost = self.switch_output(output, events, Some(id)).await;
                if self.lost {
                    // It didn't open: wait for the output chosen instead.
                    self.auto.clear();
                } else {
                    self.error = None;
                }
                self.retry_at = now + RETRY;
            }
            auto::Change::Left(id) => {
                let name = match self.output_id.as_deref() == Some(id.as_str()) {
                    true => self.output.clone().unwrap_or(id),
                    false => id,
                };
                log::info!("audiod: {name} went; back to the output chosen, paused");
                if self.state == PlayState::Playing {
                    self.error = Some(format!("{name} went away"));
                }
                self.pause();
                self.lost = self.switch_output(output, events, self.wanted()).await;
                self.retry_at = now + RETRY;
                self.dirty = true;
            }
        }
    }

    /// Notice an output that has gone, and go back to the chosen one when it
    /// returns. Runs every tick.
    async fn watch_output(&mut self, output: &mut Option<Output>, events: &mut Events) {
        let now = Instant::now();
        let failed = output.as_ref().is_some_and(Output::failed);
        if failed || self.watchdog.gone(self.shared.fills.load(Ordering::Relaxed), now) {
            self.output_gone(output, events).await;
        } else if self.lost && now >= self.retry_at {
            self.retry_at = now + RETRY;
            // Open it beside the output playing now (another device), and move
            // to it only if it opened.
            let config = Config {
                device: self.wanted().or_else(|| self.config.device.clone()),
                volume: self.shared.volume(),
                ..self.config.clone()
            };
            // A headset's PCM left the ALSA configuration when it went (the
            // refresh in `switch_output`): it has to be written again, once the
            // headset is back, before it can open.
            if config.device.as_deref().is_some_and(bluetooth::is_headset) {
                bluetooth::refresh(&mut self.bt).await;
            }
            let opened = tokio::task::spawn_blocking(move || Engine::try_start(&config)).await.ok().flatten();
            if let Some(engine) = opened {
                let (state, at) = (self.state, self.position());
                self.stop();
                *output = None;
                self.adopt(output, events, engine, state, at).await;
                log::info!("audiod: {} is back", self.output.as_deref().unwrap_or("the sound output"));
                self.lost = false;
                self.error = None;
            }
        }
    }

    /// The output stopped: reopen it, going on as before if it's still there
    /// (a hiccup, such as a Bluetooth headset changing codec). If it isn't,
    /// pause, as phones do, rather than play out loud elsewhere, and play to the
    /// default output until it's back.
    async fn output_gone(&mut self, output: &mut Option<Output>, events: &mut Events) {
        let name = self.output.clone().unwrap_or_else(|| "the sound output".into());
        log::warn!("audiod: {name} stopped; opening it again");
        let was_playing = self.state == PlayState::Playing;
        self.pause();
        if self.switch_output(output, events, self.wanted()).await {
            log::warn!("audiod: {name} has gone; paused until it's back");
            self.error = Some(format!("{name} went away"));
            self.lost = true;
            self.retry_at = Instant::now() + RETRY;
        } else if was_playing {
            let _ = self.resume().await;
        }
        self.dirty = true;
    }

    /// Play to another output (`device`, or the one audiod started with), going
    /// on from where the music was. The old one is closed first: a sound card
    /// plays one stream at a time. Returns whether `device` couldn't be opened,
    /// so another is playing.
    async fn switch_output(
        &mut self,
        output: &mut Option<Output>,
        events: &mut Events,
        device: Option<String>,
    ) -> bool {
        let (state, at, volume) = (self.state, self.position(), self.shared.volume());
        self.stop();
        *output = None;
        let config =
            Config { device: device.or_else(|| self.config.device.clone()), volume, ..self.config.clone() };
        // A headset chosen by name needs its PCM written before it can open.
        bluetooth::refresh(&mut self.bt).await;
        // Opening a device takes a moment; audiod answers nothing meanwhile.
        let engine = Engine::start(&config);
        self.adopt(output, events, engine, state, at).await
    }

    /// Play to `engine`'s output, which has just opened, going on from `at`
    /// in `state`. Returns whether it's a fallback for the output asked for.
    async fn adopt(
        &mut self,
        output: &mut Option<Output>,
        events: &mut Events,
        engine: Engine,
        state: PlayState,
        at: f64,
    ) -> bool {
        // Where the video's sound was, at the old output's rate.
        let sound_at = self.sound.as_ref().map(|s| s.position(&self.voice.shared, self.rate));
        self.rate = engine.output.rate;
        self.output = engine.output.name.clone();
        self.output_id = engine.output.id.clone();
        self.shared = engine.shared;
        self.cmds = engine.cmds;
        *events = Events { music: engine.events, sound: engine.sound_events };
        self.voice = engine.sound;
        self.chime = Mutex::new(engine.chime);
        // synthd's sound and apps' go on at the new output's rate: their streams
        // end, and they open others.
        for link in self.synth.take().into_iter().chain(std::mem::take(&mut self.apps)) {
            let stream = link.stream;
            let _ = tokio::task::spawn_blocking(move || link.stop()).await;
            let e = error(code::OUTPUT_CHANGED, "the sound output changed");
            let _ = self.bus.respond(stream, Err(e)).await;
        }
        *self.synth_ring.lock().unwrap() = Some(engine.synth);
        *self.app_rings.lock().unwrap() = engine.apps;
        *self.played.lock().unwrap() = engine.tap;
        if let (Some(s), Some(at)) = (&mut self.sound, sound_at) {
            s.moved(at, &self.voice);
        }
        *output = Some(engine.output);
        self.watchdog = Watchdog::new(Instant::now());
        self.hold = at;
        self.dirty = true;
        let Some(cur) = self.current else { return engine.fallback };
        match state {
            PlayState::Playing => self.play_from(cur, at).await,
            PlayState::Paused => {
                self.shared.paused.store(true, Ordering::Relaxed);
                self.state = PlayState::Paused;
                self.start(cur, at).await;
            }
            PlayState::Stopped => {}
        }
        engine.fallback
    }

    /// Play `key` from `at`, playing (not paused).
    async fn play_from(&mut self, key: Key, at: f64) {
        self.shared.paused.store(false, Ordering::Relaxed);
        self.state = PlayState::Playing;
        self.start(key, at).await;
    }

    /// Move to `key`: start it if playing or paused (staying paused), else just
    /// make it current.
    async fn go_to(&mut self, key: Key, at: f64) {
        if self.state == PlayState::Stopped {
            self.current = Some(key);
            self.hold = at;
        } else {
            self.start(key, at).await;
        }
    }

    /// Drop the stream and decode `key` from `at`. A track whose audio can't be
    /// had is skipped.
    async fn start(&mut self, mut key: Key, at: f64) {
        let mut at = at;
        loop {
            self.epoch += 1;
            self.pending.clear();
            self.mark = None;
            self.finished_at = None;
            self.told = None;
            self.current = Some(key);
            self.hold = at;
            self.dirty = true;
            match self.open_audio(key).await {
                Ok(file) => {
                    let _ = self.cmds.send(Cmd::Start {
                        epoch: self.epoch,
                        load: Load { key, file: file.into(), gain: self.gain(key) },
                        at,
                    });
                    return;
                }
                Err(e) => {
                    self.failed(key, &e);
                    let next = self.queue.after(key, self.skip_repeat());
                    match next {
                        Some(n) if self.failures <= self.queue.len() => {
                            key = n;
                            at = 0.0;
                        }
                        _ => {
                            self.run_out();
                            return;
                        }
                    }
                }
            }
        }
    }

    fn pause(&mut self) {
        if self.state == PlayState::Playing {
            self.hold = self.position();
            self.shared.paused.store(true, Ordering::Relaxed);
            self.state = PlayState::Paused;
        }
    }

    async fn resume(&mut self) -> Result<(), BusError> {
        match self.state {
            PlayState::Playing => {}
            PlayState::Paused => {
                self.shared.paused.store(false, Ordering::Relaxed);
                self.state = PlayState::Playing;
            }
            PlayState::Stopped => {
                let k = self.current.or_else(|| self.queue.key_at(0)).ok_or_else(empty)?;
                self.failures = 0;
                self.play_from(k, self.hold).await;
            }
        }
        Ok(())
    }

    /// Stop playing, keeping the queue and the current track.
    fn stop(&mut self) {
        self.epoch += 1;
        let _ = self.cmds.send(Cmd::Stop { epoch: self.epoch });
        self.pending.clear();
        self.mark = None;
        self.finished_at = None;
        self.told = None;
        self.shared.paused.store(false, Ordering::Relaxed);
        self.state = PlayState::Stopped;
        self.dirty = true;
    }

    /// The queue ran out: stop, ready to play it again from the top.
    fn run_out(&mut self) {
        self.stop();
        self.current = self.queue.key_at(0);
        self.hold = 0.0;
    }

    async fn remove(&mut self, key: Key) {
        if Some(key) == self.current {
            let next = self.queue.after(key, self.skip_repeat());
            self.queue.remove(key);
            match (self.state, next) {
                (PlayState::Stopped, n) => {
                    self.current = n.or_else(|| self.queue.key_at(0));
                    self.hold = 0.0;
                }
                (_, Some(n)) => self.start(n, 0.0).await,
                (_, None) => self.run_out(),
            }
        } else if self.pending.iter().any(|m| m.key == key) {
            // Already decoded after the current track: decode again without it.
            self.queue.remove(key);
            self.restart_here().await;
        } else {
            self.queue.remove(key);
            self.recheck_next().await;
        }
    }

    /// The queue changed: if what follows the last decoded track isn't what the
    /// decoder was told, tell it again (or, if it has already started on it,
    /// decode again from where the music is).
    async fn recheck_next(&mut self) {
        let Some((after, told)) = self.told else { return };
        if self.queue.after(after, self.repeat) == told {
            return;
        }
        if told.is_some_and(|n| self.pending.iter().any(|m| m.key == n)) {
            self.restart_here().await;
        } else {
            self.want(after).await;
        }
    }

    async fn restart_here(&mut self) {
        if let Some(cur) = self.current {
            let at = self.position();
            self.start(cur, at).await;
        }
    }

    /// The repeat mode for moving on past a track that failed or was removed:
    /// repeating one would play it again.
    fn skip_repeat(&self) -> Repeat {
        if self.repeat == Repeat::One { Repeat::All } else { self.repeat }
    }

    fn failed(&mut self, key: Key, e: &str) {
        let title = self.queue.get(key).map_or("a track", |e| e.item.title.as_str());
        log::warn!("audiod: {title}: {e}");
        self.error = Some(format!("{title}: {e}"));
        self.failures += 1;
        self.dirty = true;
    }

    async fn event(&mut self, event: Event) {
        let epoch = match &event {
            Event::Began { epoch, .. }
            | Event::Want { epoch, .. }
            | Event::Failed { epoch, .. }
            | Event::Finished { epoch, .. } => *epoch,
        };
        if epoch != self.epoch {
            return;
        }
        match event {
            Event::Began { key, frame, start, duration, .. } => {
                self.failures = 0;
                self.pending.push_back(Mark { key, frame, start, duration });
                self.sync();
            }
            Event::Want { after, .. } => self.want(after).await,
            Event::Failed { key, error, .. } => {
                self.failed(key, &error);
                if self.failures > self.queue.len() {
                    self.run_out();
                }
            }
            Event::Finished { frame, .. } => {
                self.finished_at = Some(frame);
                self.sync();
            }
        }
    }

    /// Tell the decoder what follows `after`.
    async fn want(&mut self, after: Key) {
        let mut next = self.queue.after(after, self.repeat);
        loop {
            let Some(k) = next else {
                let _ = self.cmds.send(Cmd::Last { epoch: self.epoch, after });
                self.told = Some((after, None));
                return;
            };
            match self.open_audio(k).await {
                Ok(file) => {
                    let _ = self.cmds.send(Cmd::Next {
                        epoch: self.epoch,
                        after,
                        load: Load { key: k, file: file.into(), gain: self.gain(k) },
                    });
                    self.told = Some((after, Some(k)));
                    return;
                }
                Err(e) => {
                    self.failed(k, &e);
                    next = if self.failures > self.queue.len() {
                        None
                    } else {
                        self.queue.after(k, self.skip_repeat())
                    };
                }
            }
        }
    }

    /// Catch up with what's audible: tracks heard to their end, and the end of
    /// the queue.
    fn sync(&mut self) {
        if self.state == PlayState::Stopped {
            return;
        }
        let heard = self.shared.since_flush();
        while self.pending.front().is_some_and(|m| m.frame <= heard) {
            let m = self.pending.pop_front().expect("checked");
            if let Some(prev) = self.mark.replace(m.clone()) {
                self.played_through(prev.key);
            }
            self.current = Some(m.key);
            self.dirty = true;
        }
        if self.finished_at.is_some_and(|end| heard >= end) {
            if let Some(m) = self.mark.take() {
                self.played_through(m.key);
            }
            self.run_out();
        }
    }

    /// Track `key` was heard to its end: count it.
    fn played_through(&self, key: Key) {
        let Some(entry) = self.queue.get(key) else { return };
        let (bus, id) = (self.bus.clone(), entry.item.id.clone());
        tokio::spawn(async move {
            let count = match bus.request(db::SERVICE, db::method::GET, json!({"id": id})).await {
                Ok(doc) => doc["data"]["playCount"].as_u64().unwrap_or(0),
                Err(e) => {
                    log::warn!("audiod: counting a play of {id}: {}", message(e));
                    return;
                }
            };
            let patch = json!({"id": id, "patch": {"playCount": count + 1, "lastPlayed": now_ms()}});
            if let Err(e) = bus.request(db::SERVICE, db::method::UPDATE, patch).await {
                log::warn!("audiod: counting a play of {id}: {}", message(e));
            }
        });
    }

    /// Where the current track is, in seconds.
    fn position(&self) -> f64 {
        // Paused or stopped, it's where it was left; playing, it's counted from
        // where the track began in the stream.
        let at = match (&self.mark, self.state) {
            (Some(m), PlayState::Playing) => {
                m.start + self.shared.since_flush().saturating_sub(m.frame) as f64 / self.rate as f64
            }
            _ => self.hold,
        };
        match self.duration() {
            Some(d) => at.min(d),
            None => at,
        }
    }

    fn duration(&self) -> Option<f64> {
        let cur = self.current?;
        match &self.mark {
            Some(m) if m.key == cur && m.duration.is_some() => m.duration,
            _ => self.queue.get(cur).and_then(|e| e.item.duration),
        }
    }

    fn status(&self) -> AudioStatus {
        AudioStatus {
            state: self.state,
            queue: self.queue.entries().iter().map(|e| e.item.clone()).collect(),
            current: self.current.and_then(|k| self.queue.index(k)).map(|i| i as u32),
            position: self.position(),
            at: now_ms(),
            duration: self.duration(),
            volume: self.shared.volume(),
            shuffle: self.shuffle,
            repeat: self.repeat,
            output: self.output.clone(),
            headset: self.output_id.as_deref().is_some_and(bluetooth::is_headset),
            recording: self.recording.as_ref().map(Listener::who),
            error: self.error.clone(),
        }
    }

    /// `sound`: play the video file in `fds` (its audio track) in place of any
    /// sound before, paused at the start.
    async fn open_sound(
        &mut self,
        id: u64,
        from: Option<&Sender>,
        stream: bool,
        params: Value,
        fds: Vec<std::os::fd::OwnedFd>,
    ) -> Result<(), BusError> {
        if !stream {
            return Err(bad_request("sound must be sent as a streamed request"));
        }
        // videod's to ask for: an app plays a video through it.
        if matches!(from, Some(Sender::App { .. })) {
            return Err(error(bus_code::PERMISSION_DENIED, "a video's sound is played by videod"));
        }
        let served = fds.len() == 1 && !params.is_null() && parse::<SoundFileParams>(params.clone())?.served;
        // The file, or a socket to read it through, or with neither the address of a stream
        // from a Jellyfin server.
        let file = match <[_; 1]>::try_from(fds) {
            Ok([fd]) if served => {
                let film = tokio::task::spawn_blocking(|| httpfile::Served::open(fd)).await;
                Input::Served(
                    film.unwrap_or_else(|e| Err(std::io::Error::other(e)))
                        .map_err(|e| error(code::NO_SOUND, e.to_string()))?,
                )
            }
            Ok([fd]) => Input::File(File::from(fd)),
            Err(fds) if fds.is_empty() => {
                let SoundParams { url, start, first } = parse(params)?;
                Input::Live { url, start, first: first.unwrap_or(0.0) }
            }
            Err(_) => return Err(bad_request("sound takes one descriptor: the file")),
        };
        let probe = file.try_clone().map_err(|e| error(code::NO_SOUND, e.to_string()))?;
        // Read its header off the request loop: is there sound, and how long? Not
        // a live stream's: opening it has the server start converting, and it
        // doesn't say how long anyway; it's opened once, to play.
        let track = if matches!(probe, Input::Live { .. }) {
            None
        } else {
            let track = tokio::task::spawn_blocking(move || probe.open())
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
                .map_err(|e| error(code::NO_SOUND, e))?;
            Some(track)
        };
        let duration = track.as_ref().and_then(|t| t.duration());
        if let Some(old) = self.sound.take() {
            self.end_sound(old, Err(error(code::REPLACED, "another video's sound took over"))).await;
        }
        // Opening a server's file again to play it might read its header over the
        // network a second time.
        if let (Some(track), Input::Served(film)) = (track, &file) {
            let _ = self.voice.cmds.send(Cmd::Keep { film: film.clone(), track });
        }
        self.sounds += 1;
        let sound = Sound::new(id, self.sounds.to_string(), file, duration);
        let latency = self.voice.shared.clock().latency as f64 / 1e6;
        log::info!("audiod: video sound {} open ({duration:?} s; output latency {latency:.1} ms)", sound.id);
        let opened = SoundEvent::Opened { id: sound.id.clone(), duration };
        let _ = self.bus.stream(id, to_value(opened)).await;
        self.sound = Some(sound);
        self.sound_tick().await;
        Ok(())
    }

    /// `synth`: mix what synthd writes to the pipe in `fds`, in place of any
    /// pipe before.
    async fn open_synth(
        &mut self,
        id: u64,
        from: Option<&Sender>,
        stream: bool,
        fds: Vec<std::os::fd::OwnedFd>,
    ) -> Result<(), BusError> {
        if !stream {
            return Err(bad_request("synth must be sent as a streamed request"));
        }
        if matches!(from, Some(Sender::App { .. })) {
            return Err(error(bus_code::PERMISSION_DENIED, "synth's sound is played by synthd"));
        }
        let Ok([pipe]) = <[_; 1]>::try_from(fds) else {
            return Err(bad_request("synth takes one descriptor: the pipe"));
        };
        if let Some(old) = self.synth.take() {
            let stream = old.stream;
            if let Ok(ring) = tokio::task::spawn_blocking(move || old.stop()).await {
                *self.synth_ring.lock().unwrap() = Some(ring);
            }
            let _ = self.bus.respond(stream, Err(error(code::REPLACED, "another synth took over"))).await;
        }
        let ring =
            self.synth_ring.lock().unwrap().take().expect("the ring is back once its link has stopped");
        let opened = protocol::audio::SynthOpened { rate: self.rate };
        let _ = self.bus.stream(id, to_value(opened)).await;
        log::info!("audiod: synth stream open at {} Hz", self.rate);
        self.synth = Some(pipe::Link::spawn(id, pipe, ring, 4 * self.rate));
        Ok(())
    }

    /// synthd closed its `synth` stream: stop reading its pipe.
    async fn synth_cancelled(&mut self, id: u64) {
        if self.synth.as_ref().is_some_and(|l| l.stream == id) {
            let link = self.synth.take().expect("checked");
            if let Ok(ring) = tokio::task::spawn_blocking(move || link.stop()).await {
                *self.synth_ring.lock().unwrap() = Some(ring);
            }
        }
    }

    /// `samples`: mix what an app writes to the pipe in `fds`.
    async fn open_samples(
        &mut self,
        id: u64,
        stream: bool,
        fds: Vec<std::os::fd::OwnedFd>,
    ) -> Result<(), BusError> {
        if !stream {
            return Err(bad_request("samples must be sent as a streamed request"));
        }
        let Ok([pipe]) = <[_; 1]>::try_from(fds) else {
            return Err(bad_request("samples takes one descriptor: the pipe"));
        };
        let Some(ring) = self.app_rings.lock().unwrap().pop() else {
            return Err(error(code::TOO_MANY, "too many apps are playing their own sound"));
        };
        let opened = protocol::audio::SamplesOpened { rate: self.rate };
        let _ = self.bus.stream(id, to_value(opened)).await;
        self.apps.push(pipe::Link::spawn(id, pipe, ring, 2 * self.rate));
        Ok(())
    }

    /// An app closed its `samples` stream, or ended: stop reading its pipe.
    async fn samples_cancelled(&mut self, id: u64) {
        let Some(at) = self.apps.iter().position(|l| l.stream == id) else { return };
        let link = self.apps.swap_remove(at);
        if let Ok(ring) = tokio::task::spawn_blocking(move || link.stop()).await {
            self.app_rings.lock().unwrap().push(ring);
        }
    }

    /// `record`: write what the microphone hears to the pipe in `fds`.
    async fn open_record(
        &mut self,
        id: u64,
        from: Option<Sender>,
        stream: bool,
        params: Value,
        fds: Vec<std::os::fd::OwnedFd>,
    ) -> Result<(), BusError> {
        let p: RecordParams = if params.is_null() { RecordParams::default() } else { parse(params)? };
        let app = match &from {
            Some(Sender::App { app, .. }) => Some(app.clone()),
            _ => p.for_app,
        };
        if app.as_ref().is_some_and(|a| !self.listeners.contains(a)) {
            return Err(error(
                bus_code::PERMISSION_DENIED,
                "only apps holding `microphone` may listen with the microphone",
            ));
        }
        if !stream {
            return Err(bad_request("record must be sent as a streamed request"));
        }
        let rate = p.rate.unwrap_or(RECORD_RATE);
        let (low, high) = RECORD_RATES;
        if !(low..=high).contains(&rate) {
            return Err(bad_request(format!("record's rate is from {low} to {high} Hz, not {rate}")));
        }
        let Ok([pipe]) = <[_; 1]>::try_from(fds) else {
            return Err(bad_request("record takes one descriptor: the pipe"));
        };
        if let Some(r) = &self.recording {
            return Err(error(code::BUSY, format!("{} is recording", r.who())));
        }
        let (tone, chosen) = (self.config.tone_input, self.chosen_input.clone());
        let opening = tokio::task::spawn_blocking(move || {
            let source = if tone {
                input::Source::Tone
            } else {
                let inputs = input::inputs();
                let default = input::default_input();
                match input::pick(&inputs, chosen.as_deref(), default.as_deref()) {
                    Some(i) => input::Source::Device(i.id.clone()),
                    None if chosen.is_some() => return Err("the microphone chosen isn't connected".into()),
                    None => return Err("there's no microphone".to_owned()),
                }
            };
            input::Recording::start(source, rate, pipe)
        });
        let recording = match opening.await {
            Ok(r) => r.map_err(|e| error(code::NO_INPUT, e))?,
            Err(_) => return Err(error(code::NO_INPUT, "the microphone couldn't be opened")),
        };
        let opened = RecordOpened { rate, input: recording.name.clone() };
        let _ = self.bus.stream(id, to_value(opened)).await;
        let listener = Listener { stream: id, from, app, recording };
        log::info!("audiod: {} started recording", listener.who());
        self.recording = Some(listener);
        self.dirty = true;
        Ok(())
    }

    /// Close the microphone: whoever was recording, if anyone.
    async fn stop_recording(&mut self) -> Option<u64> {
        let listener = self.recording.take()?;
        log::info!("audiod: {} stopped recording", listener.who());
        self.dirty = true;
        let stream = listener.stream;
        let _ = tokio::task::spawn_blocking(move || drop(listener)).await;
        Some(stream)
    }

    /// The `record` stream was cancelled, or its caller ended.
    async fn record_cancelled(&mut self, id: u64) {
        if self.recording.as_ref().is_some_and(|r| r.stream == id) {
            self.stop_recording().await;
        }
    }

    /// The grants changed: an app that no longer holds `microphone` stops listening now.
    async fn stop_ungranted(&mut self) {
        let Some(app) = self.recording.as_ref().and_then(|r| r.app.as_ref()) else { return };
        if self.listeners.contains(app) {
            return;
        }
        if let Some(stream) = self.stop_recording().await {
            let e = error(bus_code::PERMISSION_DENIED, "the app may no longer use the microphone");
            let _ = self.bus.respond(stream, Err(e)).await;
        }
    }

    /// Notice a recording that has ended by itself. Runs every tick.
    async fn record_tick(&mut self) {
        let Some(ended) = self.recording.as_mut().and_then(|r| r.recording.ended()) else { return };
        let Some(stream) = self.stop_recording().await else { return };
        let result = match ended {
            input::Ended::Closed => Ok(Value::Null),
            input::Ended::Lost => Err(error(code::NO_INPUT, "the microphone went away")),
        };
        let _ = self.bus.respond(stream, result).await;
    }

    /// `tap`: write a copy of what's playing to the pipe in `fds`.
    async fn open_tap(
        &mut self,
        id: u64,
        from: Option<&Sender>,
        stream: bool,
        fds: Vec<std::os::fd::OwnedFd>,
    ) -> Result<(), BusError> {
        if !stream {
            return Err(bad_request("tap must be sent as a streamed request"));
        }
        if matches!(from, Some(Sender::App { .. })) {
            return Err(error(bus_code::PERMISSION_DENIED, "apps may not listen to what others play"));
        }
        let Ok([pipe]) = <[_; 1]>::try_from(fds) else {
            return Err(bad_request("tap takes one descriptor: the pipe"));
        };
        if let Some(old) = self.tap.as_ref().map(|t| t.stream) {
            self.end_tap(old, Some(Err(error(code::REPLACED, "another tap took over")))).await;
        }
        let tap = tap::Tap::start(id, self.played.clone(), pipe, self.tap_ended.clone())
            .map_err(|e| bad_request(format!("the pipe: {e}")))?;
        let opened = protocol::audio::TapOpened { rate: protocol::audio::TAP_RATE };
        let _ = self.bus.stream(id, to_value(opened)).await;
        log::info!("audiod: what's playing is being recorded");
        self.tap = Some(tap);
        Ok(())
    }

    /// The `tap` stream `id` is over, if it's the one there is: say `result`, unless
    /// its caller was the one to end it.
    async fn end_tap(&mut self, id: u64, result: Option<Result<Value, BusError>>) {
        let Some(tap) = self.tap.take_if(|t| t.stream == id) else { return };
        let _ = tokio::task::spawn_blocking(move || drop(tap)).await;
        log::info!("audiod: what's playing is no longer recorded");
        if let Some(result) = result {
            let _ = self.bus.respond(id, result).await;
        }
    }

    /// `sound_set`: play or pause the video's sound from a position.
    fn set_sound(&mut self, params: Value) -> Result<(), BusError> {
        let p: SoundSetParams = parse(params)?;
        if !self.sound.as_ref().is_some_and(|s| s.id == p.id) {
            return Err(error(code::NOT_FOUND, format!("no video sound {:?}", p.id)));
        }
        // A video's sound takes over from the music, as phones do.
        if p.playing && self.state == PlayState::Playing {
            self.pause();
            self.dirty = true;
        }
        let sound = self.sound.as_mut().expect("checked");
        sound.set(p.position, p.playing, p.seq, &self.voice, self.rate);
        Ok(())
    }

    /// What the video sound's decoder thread said.
    fn sound_event(&mut self, event: Event) {
        if let Some(s) = &mut self.sound {
            s.event(event, &self.voice);
        }
    }

    /// Tell videod where its sound is, if that's news.
    async fn sound_tick(&mut self) {
        let Some(s) = &mut self.sound else { return };
        let stream = s.stream;
        for e in s.tick(&self.voice, self.rate) {
            let _ = self.bus.stream(stream, to_value(e)).await;
        }
    }

    /// videod closed its `sound` stream: stop the sound.
    fn sound_cancelled(&mut self, id: u64) {
        if self.sound.as_ref().is_some_and(|s| s.stream == id) {
            let mut s = self.sound.take().expect("checked");
            s.stop(&self.voice);
            let _ = self.voice.cmds.send(Cmd::Forget);
        }
    }

    /// Stop `sound` and end its stream with `result`.
    async fn end_sound(&mut self, mut sound: Sound, result: Result<Value, BusError>) {
        sound.stop(&self.voice);
        let _ = self.voice.cmds.send(Cmd::Forget);
        let _ = self.bus.respond(sound.stream, result).await;
    }

    /// Track `key`'s audio, open, from db.
    async fn open_audio(&self, key: Key) -> Result<File, String> {
        let hash = self.queue.get(key).map(|e| e.audio.clone()).ok_or("it's no longer queued")?;
        let reply = self
            .bus
            .request_with(db::SERVICE, db::method::GET_BLOB, json!({"hash": hash}), Vec::new(), None)
            .await
            .map_err(|e| format!("its audio: {}", message(e)))?;
        let fd = reply.fds.into_iter().next().ok_or("db sent no audio")?;
        Ok(File::from(fd))
    }

    async fn db<T: DeserializeOwned>(&self, m: &str, params: Value) -> Result<T, BusError> {
        let v = self.bus.request(db::SERVICE, m, params).await.map_err(|e| match e {
            CallError::Bus(e) => e,
            CallError::Disconnected => error(bus_code::NO_SUCH_SERVICE, "the bus closed the connection"),
        })?;
        serde_json::from_value(v).map_err(|e| error(bus_code::BAD_REQUEST, format!("db answered oddly: {e}")))
    }
}

/// A change to one of the settings audiod follows.
#[derive(Debug, Clone, PartialEq)]
enum Setting {
    Output(Option<String>),
    Leveling(Leveling),
    AutoSwitch(bool),
    AlarmsAtZero(bool),
    Input(Option<String>),
    /// Not a setting but permd's grants: the apps that may use the microphone.
    Listeners(HashSet<String>),
}

/// Keep up with which apps hold `microphone`. Until the grants are known, none do.
async fn follow_grants(bus: Client, changes: tokio::sync::mpsc::UnboundedSender<Setting>) {
    let mut sub = match bus.subscribe(perm::GRANTS_TOPIC).await {
        Ok(sub) => sub,
        Err(e) => return log::error!("audiod: can't follow grants: {}", message(e)),
    };
    let mut newest = -1;
    let mut take = |table: Value| match serde_json::from_value::<perm::GrantsResult>(table) {
        Ok(table) if table.version < newest => {}
        Ok(table) => {
            newest = table.version;
            let rule = perm::Rule::capability(perm::capability::MICROPHONE);
            let apps = table.grants.into_iter().filter(|g| g.rule == rule).map(|g| g.app);
            let _ = changes.send(Setting::Listeners(apps.collect()));
        }
        Err(e) => log::warn!("audiod: ignored grants that make no sense: {e}"),
    };
    match bus.request(perm::SERVICE, perm::method::GRANTS, json!({})).await {
        Ok(table) => take(table),
        Err(e) => log::warn!("audiod: can't read the grants yet: {}", message(e)),
    }
    while let Some(p) = sub.next().await {
        if p.from == Some(Sender::Service(perm::SERVICE.into())) {
            take(p.data);
        }
    }
}

/// Follow the `audio.output`, `audio.input`, `audio.leveling`, `audio.auto_switch` and
/// `audio.alarms_at_zero` settings with a live query,
/// sending each change (the output also when there's no setting, so the first
/// report says so). If dbd isn't there (yet, or any more), try again a little
/// later.
async fn follow_settings(bus: Client, changes: tokio::sync::mpsc::UnboundedSender<Setting>) {
    use std::ops::ControlFlow;
    let query = json!({"type": "Setting", "where": {"key": {"$in": [OUTPUT_KEY, INPUT_KEY, LEVELING_KEY, AUTO_SWITCH_KEY, ALARMS_AT_ZERO_KEY]}}});
    let mut last: (Option<Option<String>>, Option<Leveling>, Option<bool>, Option<bool>) =
        (None, None, None, None);
    let mut last_input = None;
    bus_client::live::follow(&bus, query, |docs| {
        let value = |key: &str| bus_client::live::setting(docs, key).cloned();
        let id = |key: &str| value(key).and_then(|v| v.as_str().map(str::to_owned)).filter(|s| !s.is_empty());
        let (output, input) = (id(OUTPUT_KEY), id(INPUT_KEY));
        let leveling = value(LEVELING_KEY).and_then(|v| serde_json::from_value::<Leveling>(v).ok());
        let mut sent = true;
        if last.0.as_ref() != Some(&output) {
            last.0 = Some(output.clone());
            sent &= changes.send(Setting::Output(output)).is_ok();
        }
        let leveling = leveling.unwrap_or_default();
        if last.1 != Some(leveling) {
            last.1 = Some(leveling);
            sent &= changes.send(Setting::Leveling(leveling)).is_ok();
        }
        if last_input != input {
            last_input = input.clone();
            sent &= changes.send(Setting::Input(input)).is_ok();
        }
        // On unless switched off.
        let auto_switch = value(AUTO_SWITCH_KEY).and_then(|v| v.as_bool()).unwrap_or(true);
        if last.2 != Some(auto_switch) {
            last.2 = Some(auto_switch);
            sent &= changes.send(Setting::AutoSwitch(auto_switch)).is_ok();
        }
        // Off unless switched on.
        let at_zero = value(ALARMS_AT_ZERO_KEY).and_then(|v| v.as_bool()).unwrap_or(false);
        if last.3 != Some(at_zero) {
            last.3 = Some(at_zero);
            sent &= changes.send(Setting::AlarmsAtZero(at_zero)).is_ok();
        }
        // Nobody is listening any more.
        if sent { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
    })
    .await;
}

fn empty() -> BusError {
    error(code::EMPTY, "nothing is queued")
}

fn no_index(i: u32) -> BusError {
    error(code::NOT_FOUND, format!("the queue has no entry {i}"))
}

fn message(e: CallError) -> String {
    match e {
        CallError::Bus(e) => e.message,
        CallError::Disconnected => "the bus closed the connection".into(),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
