//! The `speech` service (see `protocol::speech`): text to speech on the device,
//! and speech to text.
//!
//! [`voices`] knows the voices and their files; [`synth`] makes speech with the
//! [`engine`], a sandboxed process that keeps a voice's model loaded, in
//! sherpa-onnx or (the voice built in) [`heart`], and runs sherpa-onnx's programs; [`listen`]
//! knows the recognizers and sample clips, and hears speech with the runtime's
//! recognizer, and [`hearing`] hears the microphone as it's spoken to (audiod
//! opens it: [`Microphone`]); [`Speechd`] answers the bus, one utterance at a time, and has a
//! [`Player`] (audiod, in [`AudiodPlayer`]) play what was made, a piece at a
//! time (cut by [`pieces`]) when it's asked to `stream`. [`install`]
//! fetches the runtime, voices and recognizers into the voices directory.

pub mod engine;
pub mod hearing;
mod heart;
pub mod install;
pub mod listen;
pub mod pieces;
pub mod synth;
pub mod voices;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bus_client::service::{error, parse, to_value};
use bus_client::{CallError, Client, Incoming};
use protocol::BusError;
use protocol::audio::{self, RecordOpened, RecordParams, SoundEvent, SoundSetParams};
use protocol::bus::{Sender, code as bus_code};
use protocol::speech::{
    ListenParams, ListenPart, ListenResult, ListenSource, MAX_TEXT, Piece, RecognitionTiming,
    RecognizersResult, SpeakParams, SpeakPart, SpeakResult, Timing, VoicesResult, code, method,
};
use serde_json::Value;
use tokio::sync::oneshot;

use listen::{Hearing, Listener};
use synth::{Failed, Made, Synth};

/// How long a voice not spoken with stays loaded: it can take about 200 MB.
pub const KEEP_VOICE: Duration = Duration::from_secs(5 * 60);

/// Plays speech. A trait so tests can play it without audiod.
pub trait Player {
    /// Play `wav` to its end. Dropping the future stops it.
    fn play(&self, wav: File) -> impl Future<Output = Result<(), String>>;
}

/// Records the microphone. A trait so tests can listen without audiod.
pub trait Microphone {
    /// Write what the microphone hears to `pipe`, for `app` (who must be allowed
    /// to listen) or for a tool, telling `opened` its name once it's on. Ends only
    /// when the microphone closes by itself; dropping the future closes it.
    fn record(
        &self,
        app: Option<String>,
        pipe: OwnedFd,
        opened: oneshot::Sender<String>,
    ) -> impl Future<Output = Result<(), BusError>>;
}

/// Plays through audiod, as its sound (a video's sound is played the same way),
/// and records with its microphone.
pub struct AudiodPlayer {
    pub bus: Client,
}

impl Player for AudiodPlayer {
    async fn play(&self, wav: File) -> Result<(), String> {
        let fds = vec![OwnedFd::from(wav)];
        let mut stream = self
            .bus
            .request_stream_with(audio::SERVICE, audio::method::SOUND, Value::Null, fds)
            .await
            .map_err(|e| format!("audiod wouldn't play it: {e:?}"))?;
        // Dropping the stream (when done, or when this future is dropped) cancels
        // the request, and audiod stops the sound.
        loop {
            match stream.next().await {
                Some(Ok(v)) => match serde_json::from_value::<SoundEvent>(v) {
                    Ok(SoundEvent::Opened { id, .. }) => {
                        let set = SoundSetParams { id, position: 0.0, playing: true, seq: 1 };
                        let params = serde_json::to_value(set).expect("plain data");
                        self.bus
                            .request(audio::SERVICE, audio::method::SOUND_SET, params)
                            .await
                            .map_err(|e| format!("audiod wouldn't start it: {e:?}"))?;
                    }
                    Ok(SoundEvent::Ended) => return Ok(()),
                    Ok(SoundEvent::Clock { .. }) => {}
                    Err(e) => log::warn!("speechd: audiod said something odd: {e}"),
                },
                Some(Err(e)) => return Err(format!("audiod stopped it: {e:?}")),
                None => return Ok(()),
            }
        }
    }
}

impl Microphone for AudiodPlayer {
    async fn record(
        &self,
        app: Option<String>,
        pipe: OwnedFd,
        opened: oneshot::Sender<String>,
    ) -> Result<(), BusError> {
        let params = to_value(RecordParams { rate: Some(hearing::RATE), for_app: app });
        let mut stream = self
            .bus
            .request_stream_with(audio::SERVICE, audio::method::RECORD, params, vec![pipe])
            .await
            .map_err(from_audiod)?;
        let mut opened = Some(opened);
        loop {
            match stream.next().await {
                Some(Ok(v)) => match serde_json::from_value::<RecordOpened>(v) {
                    Ok(o) => {
                        if let Some(tell) = opened.take() {
                            let _ = tell.send(o.input);
                        }
                    }
                    Err(e) => log::warn!("speechd: audiod said something odd: {e}"),
                },
                Some(Err(e)) => return Err(from_audiod(e)),
                None => return Ok(()),
            }
        }
    }
}

/// audiod's own error, which says why in words (no microphone, another app
/// listening, not allowed to), or that it can't be reached.
fn from_audiod(e: CallError) -> BusError {
    match e {
        CallError::Bus(e) => e,
        other => error(code::FAILED, format!("the sound service can't be reached: {other}")),
    }
}

/// How long the last words have to be recognized once the microphone is closed.
const FINISH: Duration = Duration::from_secs(30);

/// The utterance under way.
struct Current {
    /// Its number, to tell it from a later one.
    n: u64,
    /// The request that asked for it.
    request: u64,
    /// Set to stop the runtime making it.
    stop: Arc<AtomicBool>,
    /// Sent (or dropped) to stop it playing.
    cancel: oneshot::Sender<()>,
    /// Sent by the first `stop`, for the microphone to close and the last words
    /// to be recognized. None for everything else, which just stops.
    finish: Option<oneshot::Sender<()>>,
}

/// The install under way.
struct Installing {
    /// The request that asked for it.
    request: u64,
    /// Set to stop it.
    stop: Arc<AtomicBool>,
}

pub struct Speechd<P: Player> {
    voices: PathBuf,
    synth: Arc<dyn Synth>,
    listener: Arc<dyn Listener>,
    player: P,
    current: RefCell<Option<Current>>,
    count: Cell<u64>,
    /// Where `install` fetches from, and what (none on a machine sherpa-onnx
    /// makes no runtime for).
    source: Arc<dyn install::Source>,
    archives: Option<Vec<install::Archive>>,
    installing: RefCell<Option<Installing>>,
}

/// What a request is answered with, and the parts sent first (a streamed
/// `speak`'s states).
pub trait Reply {
    fn part(&self, part: Value) -> impl Future<Output = ()>;

    /// Whether anyone hears the parts, and can cancel.
    fn streamed(&self) -> bool {
        true
    }
}

/// No parts: a request that wasn't streamed.
pub struct NoParts;

impl Reply for NoParts {
    async fn part(&self, _: Value) {}

    fn streamed(&self) -> bool {
        false
    }
}

/// A streamed request's parts, sent on the bus.
pub struct BusParts {
    pub bus: Client,
    pub id: u64,
}

impl Reply for BusParts {
    async fn part(&self, part: Value) {
        let _ = self.bus.stream(self.id, part).await;
    }
}

impl<P: Player + Microphone> Speechd<P> {
    pub fn new(voices: PathBuf, synth: Arc<dyn Synth>, listener: Arc<dyn Listener>, player: P) -> Speechd<P> {
        Speechd {
            voices,
            synth,
            listener,
            player,
            current: RefCell::new(None),
            count: Cell::new(0),
            source: Arc::new(install::Web::default()),
            archives: install::archives(),
            installing: RefCell::new(None),
        }
    }

    /// The same, installing `archives` from `source` (for tests).
    pub fn installing_from(
        mut self,
        source: Arc<dyn install::Source>,
        archives: Vec<install::Archive>,
    ) -> Self {
        self.source = source;
        self.archives = Some(archives);
        self
    }

    /// Answer `method` for request `request` from `app` (None for a tool or a
    /// service), sending any parts to `reply`.
    pub async fn handle(
        &self,
        request: u64,
        app: Option<String>,
        method: &str,
        params: Value,
        reply: &impl Reply,
    ) -> Result<Value, BusError> {
        match method {
            method::VOICES => {
                let voices = voices::VOICES.iter().map(|v| v.describe(&self.voices)).collect();
                Ok(to_value(VoicesResult { voices }))
            }
            method::STOP => {
                let finish = self.current.borrow_mut().as_mut().and_then(|c| c.finish.take());
                match finish {
                    Some(finish) => {
                        let _ = finish.send(());
                    }
                    None => self.stop(),
                }
                Ok(Value::Null)
            }
            method::SPEAK => self.speak(request, parse(params)?, reply).await,
            method::RECOGNIZERS => Ok(to_value(RecognizersResult {
                recognizers: listen::RECOGNIZERS.iter().map(|r| r.describe(&self.voices)).collect(),
                clips: listen::CLIPS.iter().map(|c| c.describe(&self.voices)).collect(),
            })),
            method::LISTEN => self.listen(request, app, parse(params)?, reply).await,
            method::INSTALL => self.install(request, reply).await,
            other => Err(error(bus_code::BAD_REQUEST, format!("speech has no method {other:?}"))),
        }
    }

    /// Stop the utterance under way, if any.
    pub fn stop(&self) {
        if let Some(c) = self.current.borrow_mut().take() {
            c.stop.store(true, Ordering::Relaxed);
            let _ = c.cancel.send(());
        }
    }

    /// Request `request` was cancelled: stop its utterance if it's the one under way.
    pub fn cancelled(&self, request: u64) {
        if self.current.borrow().as_ref().is_some_and(|c| c.request == request) {
            self.stop();
        }
        if let Some(i) = self.installing.borrow().as_ref().filter(|i| i.request == request) {
            i.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Fetch the voices, recognizers and runtime into the voices directory on
    /// a blocking thread, sending its progress as parts.
    async fn install(&self, request: u64, reply: &impl Reply) -> Result<Value, BusError> {
        let Some(archives) = self.archives.clone() else {
            return Err(error(code::FAILED, "sherpa-onnx makes no speech runtime for this machine"));
        };
        if self.installing.borrow().is_some() {
            return Err(error(code::BUSY, "the voices are already being installed"));
        }
        let stop = synth::stop_flag();
        *self.installing.borrow_mut() = Some(Installing { request, stop: stop.clone() });
        log::info!("speechd: installing the voices in {}", self.voices.display());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (source, voices) = (self.source.clone(), self.voices.clone());
        let work = tokio::task::spawn_blocking(move || {
            let mut reporter = protocol::progress::Reporter::new(|p| {
                let _ = tx.send(p);
            });
            let done =
                install::install(source.as_ref(), &archives, &voices, &stop, &mut |p| reporter.tell(p));
            reporter.finish();
            done
        });
        // The sender goes when the work ends, and with it this loop.
        while let Some(p) = rx.recv().await {
            reply.part(to_value(protocol::progress::Part { progress: p })).await;
        }
        let done = work.await;
        *self.installing.borrow_mut() = None;
        match done {
            Ok(Ok(())) => {
                // The one loaded is from the old directory.
                self.synth.rest(Duration::ZERO);
                log::info!("speechd: the voices are in {}", self.voices.display());
                Ok(Value::Null)
            }
            Ok(Err(install::Failed::Stopped)) => Err(stopped()),
            Ok(Err(install::Failed::Error(why))) => {
                log::warn!("speechd: installing the voices failed: {why}");
                Err(error(code::FAILED, why))
            }
            Err(e) => Err(error(code::FAILED, format!("installing stopped: {e}"))),
        }
    }

    /// The voice to say `text` with, once it's checked that it can.
    fn voice_for(&self, voice: &str, text: &str) -> Result<&'static voices::Known, BusError> {
        let voice =
            voices::find(voice).ok_or_else(|| error(bus_code::BAD_REQUEST, format!("no voice {voice:?}")))?;
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Err(error(
                bus_code::BAD_REQUEST,
                format!("the text is 1 to {MAX_TEXT} bytes, not all space"),
            ));
        }
        if !voice.installed(&self.voices) {
            return Err(not_installed(voice.name, &self.voices));
        }
        Ok(voice)
    }

    /// Start a new utterance for `request`, stopping the one before: its
    /// number, its stop flag, and what says it was cancelled.
    fn begin(&self, request: u64) -> (u64, Arc<AtomicBool>, oneshot::Receiver<()>) {
        self.stop();
        let n = self.count.get() + 1;
        self.count.set(n);
        let stop = synth::stop_flag();
        let (cancel, cancelled) = oneshot::channel();
        *self.current.borrow_mut() = Some(Current { n, request, stop: stop.clone(), cancel, finish: None });
        (n, stop, cancelled)
    }

    /// Utterance `n` is done: no longer the one under way (unless a newer one is).
    fn end(&self, n: u64) {
        let mut current = self.current.borrow_mut();
        if current.as_ref().is_some_and(|c| c.n == n) {
            *current = None;
        }
    }

    /// Make `text` in `voice` on a blocking thread.
    async fn make(
        &self,
        voice: &'static voices::Known,
        text: &str,
        stop: Arc<AtomicBool>,
    ) -> Result<(Made, Timing), BusError> {
        let synth = self.synth.clone();
        let text = text.to_string();
        let made = tokio::task::spawn_blocking(move || synth.make(voice, &text, &stop))
            .await
            .map_err(|e| error(code::FAILED, format!("making it stopped: {e}")))?
            .map_err(failed)?;
        let rtf = if made.audio > 0.0 { made.generate / made.audio } else { 0.0 };
        let timing = Timing { total: made.total, generate: made.generate, audio: made.audio, rtf };
        log::info!(
            "speechd: {} made {:.2} s of speech in {:.2} s ({:.2} s with loading; RTF {rtf:.2})",
            voice.id,
            made.audio,
            made.generate,
            made.total
        );
        Ok((made, timing))
    }

    async fn speak(&self, request: u64, p: SpeakParams, reply: &impl Reply) -> Result<Value, BusError> {
        let voice = self.voice_for(&p.voice, &p.text)?;
        let started = Instant::now();
        let (n, stop, mut cancelled) = self.begin(request);
        let answer = async {
            reply.part(to_value(SpeakPart::Synthesizing)).await;
            if p.stream {
                return self.speak_in_pieces(voice, &p.text, stop, started, reply).await;
            }
            let (made, timing) = self.make(voice, &p.text, stop).await?;
            let first_sound = started.elapsed().as_secs_f64();
            reply.part(to_value(SpeakPart::Speaking { timing: timing.clone(), piece: None })).await;
            self.player.play(made.wav).await.map_err(|e| error(code::FAILED, e))?;
            Ok(to_value(SpeakResult { timing, first_sound, pieces: 1 }))
        };
        // A stop or a cancel drops the playing (and the making, whose stop flag
        // is set too).
        let answer = tokio::select! {
            answer = answer => answer,
            _ = &mut cancelled => Err(stopped()),
        };
        self.end(n);
        answer
    }

    /// Say `text` a piece at a time: make the pieces one after another, and play
    /// them one after another, starting as soon as the rest can be expected to be
    /// made in time (see [`wait_to_start`]).
    async fn speak_in_pieces(
        &self,
        voice: &'static voices::Known,
        text: &str,
        stop: Arc<AtomicBool>,
        started: Instant,
        reply: &impl Reply,
    ) -> Result<Value, BusError> {
        let pieces = pieces::pieces(text);
        let count = pieces.len() as u32;
        // Unbounded: at most MAX_TEXT's worth of speech, a few megabytes.
        let (made_tx, mut made_rx) = tokio::sync::mpsc::unbounded_channel();
        let make_all = async {
            // Owned here, so the player hears that there are no more.
            let made_tx = made_tx;
            for piece in &pieces {
                let made = self.make(voice, piece, stop.clone()).await;
                let failed = made.is_err();
                let _ = made_tx.send(made);
                if failed {
                    break;
                }
            }
        };
        let play_all = async {
            let mut ready = VecDeque::new();
            // Wait for a head start.
            let mut pace = Vec::new();
            let mut latest = Instant::now();
            while ready.len() < pieces.len() && ready.back().is_none_or(Result::is_ok) {
                let made = match wait_to_start(&pieces, &pace) {
                    None => made_rx.recv().await,
                    Some(wait) => {
                        let until = latest + Duration::from_secs_f64(wait);
                        match tokio::time::timeout_at(until.into(), made_rx.recv()).await {
                            Ok(made) => made,
                            Err(_) => break,
                        }
                    }
                };
                let Some(made) = made else { break };
                latest = Instant::now();
                if let Ok((_, timing)) = &made {
                    pace.push((timing.generate, timing.audio));
                }
                ready.push_back(made);
            }
            let mut sum = Timing { total: 0.0, generate: 0.0, audio: 0.0, rtf: 0.0 };
            let mut first_sound = None;
            for index in 0..count {
                let made = match ready.pop_front() {
                    Some(made) => Some(made),
                    None => made_rx.recv().await,
                };
                let Some(made) = made else { break };
                let (made, timing) = made?;
                first_sound.get_or_insert_with(|| started.elapsed().as_secs_f64());
                sum.total += timing.total;
                sum.generate += timing.generate;
                sum.audio += timing.audio;
                let piece = Some(Piece { index, count });
                reply.part(to_value(SpeakPart::Speaking { timing, piece })).await;
                if let Err(e) = self.player.play(made.wav).await {
                    // Stop making the rest: nothing will play it.
                    stop.store(true, Ordering::Relaxed);
                    return Err(error(code::FAILED, e));
                }
            }
            sum.rtf = if sum.audio > 0.0 { sum.generate / sum.audio } else { 0.0 };
            let first_sound = first_sound.unwrap_or_default();
            log::info!(
                "speechd: {} spoke {:.2} s of speech in {count} pieces, the first heard after {first_sound:.2} s",
                voice.id,
                sum.audio,
            );
            Ok(to_value(SpeakResult { timing: sum, first_sound, pieces: count }))
        };
        let ((), answer) = tokio::join!(make_all, play_all);
        answer
    }

    async fn listen(
        &self,
        request: u64,
        app: Option<String>,
        p: ListenParams,
        reply: &impl Reply,
    ) -> Result<Value, BusError> {
        let recognizer = listen::find(&p.recognizer)
            .ok_or_else(|| error(bus_code::BAD_REQUEST, format!("no recognizer {:?}", p.recognizer)))?;
        if !recognizer.installed(&self.voices) {
            return Err(not_installed(recognizer.name, &self.voices));
        }
        // Check everything before stopping the utterance under way.
        enum Source {
            Clip(File),
            Speech(&'static voices::Known, String),
        }
        let source = match p.source {
            ListenSource::Clip { id } => {
                let clip = listen::find_clip(&id)
                    .ok_or_else(|| error(bus_code::BAD_REQUEST, format!("no clip {id:?}")))?;
                let path = clip.path(&self.voices);
                Source::Clip(File::open(&path).map_err(|_| not_installed(clip.name, &self.voices))?)
            }
            ListenSource::Speech { voice, text } => Source::Speech(self.voice_for(&voice, &text)?, text),
            // Not streamed, nobody would hear it, and it might never be stopped.
            ListenSource::Microphone if !reply.streamed() => {
                return Err(error(
                    bus_code::BAD_REQUEST,
                    "listening to the microphone must be sent as a streamed request",
                ));
            }
            ListenSource::Microphone => {
                return self.listen_to_microphone(request, app, recognizer, reply).await;
            }
        };
        let (n, stop, _cancelled) = self.begin(request);
        let answer = async {
            let (mut wav, speech) = match source {
                Source::Clip(f) => (f, None),
                Source::Speech(voice, text) => {
                    reply.part(to_value(ListenPart::Synthesizing)).await;
                    let (made, timing) = self.make(voice, &text, stop.clone()).await?;
                    (made.wav, Some(timing))
                }
            };
            reply.part(to_value(ListenPart::Recognizing { speech: speech.clone() })).await;
            let listener = self.listener.clone();
            let heard = tokio::task::spawn_blocking(move || listener.hear(recognizer, &mut wav, &stop))
                .await
                .map_err(|e| error(code::FAILED, format!("listening stopped: {e}")))?
                .map_err(failed)?;
            let timing = recognition(heard.total, heard.decode, heard.audio);
            log::info!(
                "speechd: {} heard {:.2} s of speech in {:.2} s ({:.2} s with loading; RTF {:.2})",
                recognizer.id,
                heard.audio,
                heard.decode,
                heard.total,
                timing.rtf
            );
            Ok(to_value(ListenResult { text: heard.text, timing, speech }))
        }
        .await;
        self.end(n);
        answer
    }

    /// Recognize what's said to the microphone for `app`, an utterance at a time,
    /// until it's stopped.
    async fn listen_to_microphone(
        &self,
        request: u64,
        app: Option<String>,
        recognizer: &'static listen::KnownRecognizer,
        reply: &impl Reply,
    ) -> Result<Value, BusError> {
        let (n, stop, mut cancelled) = self.begin(request);
        let (finish, finished) = oneshot::channel();
        if let Some(c) = self.current.borrow_mut().as_mut() {
            c.finish = Some(finish);
        }
        // Dropping it closes the microphone; the recognizer's stop flag is set too.
        let answer = tokio::select! {
            answer = self.hear_microphone(app, recognizer, stop, finished, reply) => answer,
            _ = &mut cancelled => Err(stopped()),
        };
        self.end(n);
        answer
    }

    async fn hear_microphone(
        &self,
        app: Option<String>,
        recognizer: &'static listen::KnownRecognizer,
        stop: Arc<AtomicBool>,
        mut finished: oneshot::Receiver<()>,
        reply: &impl Reply,
    ) -> Result<Value, BusError> {
        let started = Instant::now();
        reply.part(to_value(ListenPart::Loading)).await;
        let (read, write) =
            std::io::pipe().map_err(|e| error(code::FAILED, format!("can't make a pipe: {e}")))?;
        let (tell, mut hearing) = tokio::sync::mpsc::unbounded_channel();
        let (listener, flag) = (self.listener.clone(), stop.clone());
        let work = tokio::task::spawn_blocking(move || {
            listener.follow(recognizer, read.into(), &flag, &mut |h| {
                let _ = tell.send(h);
            })
        });
        // On while the recognizer loads, which takes seconds: what's said
        // meanwhile waits in the recognizer's process.
        let (opened, mut input) = oneshot::channel();
        let mut recording = Some(Box::pin(self.player.record(app, OwnedFd::from(write), opened)));
        let mut ready = false;
        let mut name: Option<String> = None;
        let mut closed = Ok(());
        let mut deadline = None;
        let mut texts: Vec<String> = Vec::new();
        let (mut decode, mut audio) = (0.0, 0.0);
        loop {
            tokio::select! {
                // Until the recognizer has ended, all told.
                heard = hearing.recv() => match heard {
                    None => break,
                    Some(Hearing::Ready) => {
                        ready = true;
                        if let Some(input) = name.clone() {
                            reply.part(to_value(ListenPart::Listening { input, speaking: false, ready })).await;
                        }
                    }
                    Some(Hearing::Speaking(speaking)) => {
                        let input = name.clone().unwrap_or_default();
                        reply.part(to_value(ListenPart::Listening { input, speaking, ready })).await;
                    }
                    Some(Hearing::Heard { text, decode: d, audio: a }) => {
                        decode += d;
                        audio += a;
                        let timing = recognition(d, d, a);
                        reply.part(to_value(ListenPart::Heard { text: text.clone(), timing })).await;
                        texts.push(text);
                    }
                },
                opened = &mut input, if name.is_none() && recording.is_some() => {
                    let input = opened.unwrap_or_default();
                    name = Some(input.clone());
                    reply.part(to_value(ListenPart::Listening { input, speaking: false, ready })).await;
                }
                // The microphone closed by itself. What it heard is still told; if
                // it never opened, nothing was, and the recognizer needn't load.
                ended = async { recording.as_mut().expect("checked").await }, if recording.is_some() => {
                    if let (Err(why), None) = (&ended, &name) {
                        stop.store(true, Ordering::Relaxed);
                        let _ = work.await;
                        return Err(why.clone());
                    }
                    closed = ended;
                    recording = None;
                    deadline = Some(tokio::time::Instant::now() + FINISH);
                }
                _ = &mut finished, if deadline.is_none() => {
                    recording = None;
                    deadline = Some(tokio::time::Instant::now() + FINISH);
                }
                _ = async { tokio::time::sleep_until(deadline.expect("checked")).await }, if deadline.is_some() => {
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }
        drop(recording);
        work.await.map_err(|e| error(code::FAILED, format!("listening stopped: {e}")))?.map_err(failed)?;
        closed?;
        log::info!(
            "speechd: {} heard {} utterances, {audio:.2} s of speech in {decode:.2} s",
            recognizer.id,
            texts.len()
        );
        let timing = recognition(started.elapsed().as_secs_f64(), decode, audio);
        Ok(to_value(ListenResult { text: texts.join(" "), timing, speech: None }))
    }
}

fn recognition(total: f64, decode: f64, audio: f64) -> RecognitionTiming {
    let rtf = if audio > 0.0 { decode / audio } else { 0.0 };
    RecognitionTiming { total, decode, audio, rtf }
}

/// How much longer than it's expected to take making a piece may take without
/// the speech pausing for it.
const MARGIN: f64 = 1.15;

/// How long to wait, in seconds from when the latest of them was made, before
/// playing `pieces`, so that each of the rest is made by the time the one before
/// has been heard. `made` is how long each made so far took to make and takes to
/// hear; the rest are expected to go as they did, by their length. None before
/// any is made.
///
/// A voice faster than it's spoken starts almost at once, unless a short piece
/// comes before a long one; a slower one waits until it can keep ahead to the end.
fn wait_to_start(pieces: &[String], made: &[(f64, f64)]) -> Option<f64> {
    let (done, rest) = pieces.split_at(made.len().min(pieces.len()));
    let bytes = done.iter().map(String::len).sum::<usize>() as f64;
    let (generate, audio) = made.iter().fold((0.0, 0.0), |(g, a), m| (g + m.0, a + m.1));
    if bytes == 0.0 {
        return None;
    }
    let (mut made_at, mut heard_at, mut wait) = (0.0, audio, 0.0_f64);
    for piece in rest {
        let share = piece.len() as f64 / bytes;
        made_at += generate * share * MARGIN;
        wait = wait.max(made_at - heard_at);
        heard_at += audio * share;
    }
    Some(wait)
}

fn not_installed(name: &str, voices: &std::path::Path) -> BusError {
    error(code::NOT_INSTALLED, format!("{name} isn't installed in {} (install the voices)", voices.display()))
}

fn failed(f: Failed) -> BusError {
    match f {
        Failed::Stopped => stopped(),
        Failed::Runtime(why) => error(code::FAILED, why),
    }
}

fn stopped() -> BusError {
    error(code::STOPPED, "stopped")
}

/// Serve on `bus`, which must already have claimed `speech`, until it closes.
/// Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, speechd: Speechd<AudiodPlayer>) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let speechd = Rc::new(speechd);
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    loop {
        let incoming = tokio::select! {
            incoming = requests.next() => incoming,
            _ = tick.tick() => {
                speechd.synth.rest(KEEP_VOICE);
                continue;
            }
        };
        let Some(incoming) = incoming else { break };
        match incoming {
            Incoming::Request { id, from, method, params, stream, .. } => {
                let app = match from {
                    Some(Sender::App { app, .. }) => Some(app),
                    _ => None,
                };
                let (s, bus) = (speechd.clone(), bus.clone());
                tokio::task::spawn_local(async move {
                    let answer = if stream {
                        s.handle(id, app, &method, params, &BusParts { bus: bus.clone(), id }).await
                    } else {
                        s.handle(id, app, &method, params, &NoParts).await
                    };
                    let _ = bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => speechd.cancelled(id),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays for `secs`, and counts what it played.
    struct Pretend {
        secs: f64,
        played: Rc<Cell<u32>>,
    }

    impl Player for Pretend {
        async fn play(&self, _wav: File) -> Result<(), String> {
            tokio::time::sleep(Duration::from_secs_f64(self.secs)).await;
            self.played.set(self.played.get() + 1);
            Ok(())
        }
    }

    /// The app it isn't allowed to listen for.
    const DENIED: &str = "org.example.denied";

    /// Someone speaks for a moment, and the microphone stays on.
    impl Microphone for Pretend {
        async fn record(
            &self,
            app: Option<String>,
            pipe: OwnedFd,
            opened: oneshot::Sender<String>,
        ) -> Result<(), BusError> {
            if app.as_deref() == Some(DENIED) {
                return Err(error(bus_code::PERMISSION_DENIED, "no"));
            }
            use std::io::Write;
            let mut pipe = File::from(pipe);
            let _ = opened.send("Pretend".into());
            pipe.write_all(&[0; 64]).unwrap();
            std::future::pending().await
        }
    }

    /// Keeps the parts sent.
    #[derive(Default)]
    struct Parts(RefCell<Vec<Value>>);

    impl Reply for Parts {
        async fn part(&self, part: Value) {
            self.0.borrow_mut().push(part);
        }
    }

    /// A voices directory with every voice and recognizer "installed" (empty
    /// files) and the clips, and a WAV.
    fn setup(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("speechd-{name}-{}", std::process::id()));
        let voices = dir.join("voices");
        let files = voices::VOICES
            .iter()
            .flat_map(|v| v.files(&voices))
            .chain(listen::RECOGNIZERS.iter().flat_map(|r| r.files(&voices)))
            .chain(listen::CLIPS.iter().map(|c| c.path(&voices)));
        for f in files {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b"").unwrap();
        }
        let wav = dir.join("a.wav");
        std::fs::write(&wav, b"RIFF").unwrap();
        (dir, wav)
    }

    fn speechd(
        voices: PathBuf,
        wav: PathBuf,
        delay_ms: u64,
        play_secs: f64,
    ) -> (Rc<Speechd<Pretend>>, Rc<Cell<u32>>) {
        let played = Rc::new(Cell::new(0));
        let synth = Arc::new(synth::Fake::new(wav, Duration::from_millis(delay_ms)));
        let listener = Arc::new(listen::FakeListener::new("heard it", Duration::from_millis(delay_ms)));
        let player = Pretend { secs: play_secs, played: played.clone() };
        (Rc::new(Speechd::new(voices, synth, listener, player)), played)
    }

    fn run<T>(f: impl Future<Output = T>) -> T {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, f)
    }

    fn say(voice: &str, text: &str) -> Value {
        serde_json::json!({ "voice": voice, "text": text })
    }

    #[test]
    fn lists_the_voices_and_whether_each_is_installed() {
        let (dir, wav) = setup("list");
        let (s, _) = speechd(dir.join("voices"), wav.clone(), 0, 0.0);
        let v = run(s.handle(1, None, "voices", Value::Null, &NoParts)).unwrap();
        assert_eq!(v["voices"][0]["id"], "piper-lessac-medium");
        assert_eq!(v["voices"][0]["installed"], true);
        assert_eq!(v["voices"][1]["sampleRate"], 24_000);
        let (s, _) = speechd(dir.join("elsewhere"), wav, 0, 0.0);
        let v = run(s.handle(1, None, "voices", Value::Null, &NoParts)).unwrap();
        assert_eq!(v["voices"][1]["installed"], false);
        let e = run(s.handle(2, None, "speak", say("kitten-nano", "hi"), &NoParts)).unwrap_err();
        assert_eq!(e.code, code::NOT_INSTALLED);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn speaks_saying_each_state_and_answers_once_heard() {
        let (dir, wav) = setup("speak");
        let (s, played) = speechd(dir.join("voices"), wav, 20, 0.05);
        let parts = Parts::default();
        let answer = run(s.handle(1, None, "speak", say("kitten-nano", "Hello there"), &parts)).unwrap();
        assert_eq!(played.get(), 1);
        let parts = parts.0.into_inner();
        assert_eq!(parts[0]["state"], "synthesizing");
        assert_eq!(parts[1]["state"], "speaking");
        assert_eq!(answer["timing"]["audio"], 1.0);
        assert!(s.current.borrow().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_what_it_cant_say() {
        let (dir, wav) = setup("refuse");
        let (s, _) = speechd(dir.join("voices"), wav, 0, 0.0);
        for params in
            [say("nope", "hi"), say("kitten-nano", "  \n"), say("kitten-nano", &"x".repeat(MAX_TEXT + 1))]
        {
            let e = run(s.handle(1, None, "speak", params, &NoParts)).unwrap_err();
            assert_eq!(e.code, bus_code::BAD_REQUEST);
        }
        assert_eq!(
            run(s.handle(1, None, "sing", Value::Null, &NoParts)).unwrap_err().code,
            bus_code::BAD_REQUEST
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_utterance_or_stop_or_a_cancel_stops_the_one_under_way() {
        let (dir, wav) = setup("stop");
        let (s, played) = speechd(dir.join("voices"), wav, 10, 10.0);
        run(async {
            // Stopped while playing, by a newer one.
            let first = tokio::task::spawn_local({
                let s = s.clone();
                async move { s.handle(1, None, "speak", say("kitten-nano", "one"), &NoParts).await }
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
            let second = tokio::task::spawn_local({
                let s = s.clone();
                async move { s.handle(2, None, "speak", say("piper-lessac-medium", "two"), &NoParts).await }
            });
            assert_eq!(first.await.unwrap().unwrap_err().code, code::STOPPED);
            // Stopped by `stop`.
            tokio::time::sleep(Duration::from_millis(100)).await;
            s.handle(3, None, "stop", Value::Null, &NoParts).await.unwrap();
            assert_eq!(second.await.unwrap().unwrap_err().code, code::STOPPED);
            // Stopped while being made, by its request's cancel; another request's
            // cancel doesn't touch it.
            let third = tokio::task::spawn_local({
                let s = s.clone();
                async move { s.handle(4, None, "speak", say("kitten-nano", "three"), &NoParts).await }
            });
            tokio::time::sleep(Duration::from_millis(2)).await;
            s.cancelled(99);
            assert!(s.current.borrow().is_some());
            s.cancelled(4);
            assert_eq!(third.await.unwrap().unwrap_err().code, code::STOPPED);
        });
        assert_eq!(played.get(), 0, "none was heard to its end");
        assert!(s.current.borrow().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn microphone() -> Value {
        serde_json::json!({ "recognizer": "moonshine-v2-tiny", "source": { "kind": "microphone" } })
    }

    #[test]
    fn hears_the_microphone_until_its_stopped_and_answers_with_all_of_it() {
        let (dir, wav) = setup("microphone");
        let (s, _) = speechd(dir.join("voices"), wav, 10, 0.0);
        let parts = Rc::new(Parts::default());
        let answer = run(async {
            let listening = tokio::task::spawn_local({
                let (s, parts) = (s.clone(), parts.clone());
                async move { s.handle(1, None, "listen", microphone(), parts.as_ref()).await }
            });
            while !parts.0.borrow().iter().any(|p| p["state"] == "heard") {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(!listening.is_finished(), "it goes on");
            s.handle(2, None, "stop", Value::Null, &NoParts).await.unwrap();
            listening.await.unwrap().unwrap()
        });
        assert_eq!(answer["text"], "heard it");
        let parts = parts.0.borrow();
        assert_eq!(parts[0]["state"], "loading");
        let listening: Vec<_> = parts.iter().filter(|p| p["state"] == "listening").collect();
        assert!(listening.iter().any(|p| p["speaking"] == true));
        assert!(listening.iter().any(|p| p["input"] == "Pretend"));
        assert!(s.current.borrow().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Loads until told it has, then hears every byte there was.
    #[derive(Default)]
    struct Loads(AtomicBool);

    impl Listener for Loads {
        fn hear(
            &self,
            _: &listen::KnownRecognizer,
            _: &mut File,
            _: &AtomicBool,
        ) -> Result<listen::Heard, Failed> {
            unreachable!("only the microphone")
        }

        fn follow(
            &self,
            _: &listen::KnownRecognizer,
            sound: OwnedFd,
            stop: &AtomicBool,
            tell: &mut dyn FnMut(Hearing),
        ) -> Result<(), Failed> {
            while !self.0.load(Ordering::Relaxed) {
                if stop.load(Ordering::Relaxed) {
                    return Err(Failed::Stopped);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            tell(Hearing::Ready);
            let mut heard = Vec::new();
            std::io::Read::read_to_end(&mut File::from(sound), &mut heard).unwrap();
            tell(Hearing::Heard { text: format!("{} bytes", heard.len()), decode: 0.1, audio: 1.0 });
            Ok(())
        }
    }

    #[test]
    fn the_microphone_is_on_while_the_recognizer_loads_and_nothing_said_is_lost() {
        let (dir, wav) = setup("microphone-loading");
        let listener = Arc::new(Loads::default());
        let player = Pretend { secs: 0.0, played: Rc::default() };
        let synth = Arc::new(synth::Fake::new(wav, Duration::ZERO));
        let s = Rc::new(Speechd::new(dir.join("voices"), synth, listener.clone(), player));
        run(async {
            let parts = Rc::new(Parts::default());
            let listening = tokio::task::spawn_local({
                let (s, parts) = (s.clone(), parts.clone());
                async move { s.handle(1, None, "listen", microphone(), parts.as_ref()).await }
            });
            let on = |ready: bool| {
                let parts = parts.0.borrow();
                parts
                    .iter()
                    .any(|p| p["state"] == "listening" && p["input"] == "Pretend" && p["ready"] == ready)
            };
            while !on(false) {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            // Stopped before it has loaded: what was said is still heard.
            s.handle(2, None, "stop", Value::Null, &NoParts).await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(!listening.is_finished() && !on(true));
            listener.0.store(true, Ordering::Relaxed);
            assert_eq!(listening.await.unwrap().unwrap()["text"], "64 bytes");
            assert!(on(true));

            // Refused the microphone, it doesn't wait for the recognizer.
            listener.0.store(false, Ordering::Relaxed);
            let refused = s.handle(3, Some(DENIED.into()), "listen", microphone(), parts.as_ref());
            let refused = tokio::time::timeout(Duration::from_secs(5), refused).await.expect("at once");
            assert_eq!(refused.unwrap_err().code, bus_code::PERMISSION_DENIED);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_microphone_closes_at_once_for_a_cancel_or_a_newer_utterance() {
        let (dir, wav) = setup("microphone-cancel");
        let (s, _) = speechd(dir.join("voices"), wav, 10, 0.0);
        run(async {
            for newer in [false, true] {
                let parts = Rc::new(Parts::default());
                let listening = tokio::task::spawn_local({
                    let (s, parts) = (s.clone(), parts.clone());
                    async move { s.handle(1, None, "listen", microphone(), parts.as_ref()).await }
                });
                while !parts.0.borrow().iter().any(|p| p["state"] == "listening") {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                if newer {
                    s.handle(2, None, "speak", say("kitten-nano", "hi"), &NoParts).await.unwrap();
                } else {
                    s.cancelled(1);
                }
                assert_eq!(listening.await.unwrap().unwrap_err().code, code::STOPPED);
            }
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_microphone_is_refused_as_audiod_says_and_must_be_streamed() {
        let (dir, wav) = setup("microphone-refused");
        let (s, _) = speechd(dir.join("voices"), wav, 10, 0.0);
        let e = run(s.handle(1, Some(DENIED.into()), "listen", microphone(), &Parts::default())).unwrap_err();
        assert_eq!(e.code, bus_code::PERMISSION_DENIED);
        let e = run(s.handle(1, None, "listen", microphone(), &NoParts)).unwrap_err();
        assert_eq!(e.code, bus_code::BAD_REQUEST);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What happened when, in a streamed speak: the maker's and player's events.
    #[derive(Default)]
    struct Events(std::sync::Mutex<Vec<(Instant, String)>>);

    impl Events {
        fn log(&self, what: String) {
            self.0.lock().unwrap().push((Instant::now(), what));
        }
        fn names(&self) -> Vec<String> {
            self.0.lock().unwrap().iter().map(|(_, w)| w.clone()).collect()
        }
    }

    /// Makes each piece after `delay`, logging it, and fails on the `fail_at`th.
    struct Logged {
        inner: synth::Fake,
        events: Arc<Events>,
        fail_at: Option<usize>,
        made: std::sync::atomic::AtomicUsize,
    }

    impl Synth for Logged {
        fn make(&self, voice: &voices::Known, text: &str, stop: &AtomicBool) -> Result<Made, Failed> {
            let i = self.made.fetch_add(1, Ordering::Relaxed);
            self.events.log(format!("make {text}"));
            if self.fail_at == Some(i) {
                return Err(Failed::Runtime("no lexicon".into()));
            }
            self.inner.make(voice, text, stop)
        }
    }

    /// Plays for `secs`, logging when each starts and ends.
    struct LoggedPlayer {
        secs: f64,
        events: Arc<Events>,
    }

    impl Microphone for LoggedPlayer {
        async fn record(
            &self,
            _: Option<String>,
            _: OwnedFd,
            _: oneshot::Sender<String>,
        ) -> Result<(), BusError> {
            unreachable!("nothing listens")
        }
    }

    impl Player for LoggedPlayer {
        async fn play(&self, _wav: File) -> Result<(), String> {
            self.events.log("play".into());
            tokio::time::sleep(Duration::from_secs_f64(self.secs)).await;
            self.events.log("played".into());
            Ok(())
        }
    }

    fn streaming(
        name: &str,
        make_ms: u64,
        play_secs: f64,
        fail_at: Option<usize>,
    ) -> (PathBuf, Rc<Speechd<LoggedPlayer>>, Arc<Events>) {
        let (dir, wav) = setup(name);
        let events = Arc::new(Events::default());
        let synth = Arc::new(Logged {
            inner: synth::Fake::new(wav, Duration::from_millis(make_ms)),
            events: events.clone(),
            fail_at,
            made: Default::default(),
        });
        let listener = Arc::new(listen::FakeListener::new("", Duration::ZERO));
        let player = LoggedPlayer { secs: play_secs, events: events.clone() };
        (dir.clone(), Rc::new(Speechd::new(dir.join("voices"), synth, listener, player)), events)
    }

    #[test]
    fn starts_once_the_rest_will_be_made_in_time() {
        let pieces: Vec<String> = [10, 10, 10].iter().map(|n| "x".repeat(*n)).collect();
        assert_eq!(wait_to_start(&pieces, &[]), None, "nothing to go by yet");
        // Twice as fast as it's spoken: at once.
        assert_eq!(wait_to_start(&pieces, &[(0.5, 1.0)]), Some(0.0));
        // Half as fast: the last is made 4 s (and the margin) on, and wanted after
        // the first two have been heard.
        let wait = wait_to_start(&pieces, &[(2.0, 1.0)]).unwrap();
        assert!((wait - (4.0 * MARGIN - 2.0)).abs() < 1e-9, "{wait}");
        // With two made, only the last is waited for.
        let wait = wait_to_start(&pieces, &[(2.0, 1.0), (2.0, 1.0)]).unwrap();
        assert!((wait - (2.0 * MARGIN - 2.0)).abs() < 1e-9, "{wait}");
        assert_eq!(wait_to_start(&pieces, &[(2.0, 1.0); 3]), Some(0.0));
        // A short piece before a long one waits, though it's made faster than spoken.
        let pieces = ["x".repeat(10), "x".repeat(60)];
        assert!(wait_to_start(&pieces, &[(0.6, 1.0)]).unwrap() > 2.0);
    }

    /// Three pieces: a short first sentence, then two long enough to stand alone.
    const THREE: &str = "Hello. This second sentence is long enough, at well over eighty bytes, to be a piece alone. \
        And this third one is long enough to be a piece of its own as well, being longer than the second.";

    fn stream_say(text: &str) -> Value {
        serde_json::json!({ "voice": "kitten-nano", "text": text, "stream": true })
    }

    #[test]
    fn a_streamed_speak_plays_each_piece_while_making_the_next() {
        assert_eq!(pieces::pieces(THREE).len(), 3);
        let (dir, s, events) = streaming("stream", 30, 0.2, None);
        let parts = Parts::default();
        let answer = run(s.handle(1, None, "speak", stream_say(THREE), &parts)).unwrap();
        let names = events.names();
        assert_eq!(names[0], "make Hello.");
        // Every piece is made before the first has been heard: the rest are
        // made while it plays, not after.
        let first_heard = names.iter().position(|e| e == "played").unwrap();
        assert_eq!(names[..first_heard].iter().filter(|e| e.starts_with("make")).count(), 3, "{names:?}");
        assert_eq!(names.iter().filter(|e| *e == "play").count(), 3);
        // And they play one after another, never over each other.
        let plays: Vec<&str> = names.iter().filter(|e| !e.starts_with("make")).map(String::as_str).collect();
        assert_eq!(plays, ["play", "played", "play", "played", "play", "played"]);
        let parts = parts.0.into_inner();
        assert_eq!(parts[0]["state"], "synthesizing");
        for i in 0..3 {
            assert_eq!(parts[1 + i]["state"], "speaking");
            assert_eq!(parts[1 + i]["piece"], serde_json::json!({"index": i, "count": 3}));
        }
        assert_eq!(answer["pieces"], 3);
        assert_eq!(answer["timing"]["audio"], 3.0, "the pieces' timings added up");
        let first = answer["firstSound"].as_f64().unwrap();
        assert!(first > 0.02 && first < 0.2, "heard after the first piece is made: {first}");
        assert!(s.current.borrow().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_stream_it_plays_once_all_is_made() {
        let (dir, s, events) = streaming("whole", 30, 0.01, None);
        let answer = run(s.handle(1, None, "speak", say("kitten-nano", THREE), &NoParts)).unwrap();
        assert_eq!(events.names().len(), 3, "one make, one play: {:?}", events.names());
        assert_eq!(answer["pieces"], 1);
        assert!(answer["firstSound"].as_f64().unwrap() >= 0.03);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stop_ends_a_streamed_speak_and_its_making() {
        // The first piece is made by 60 ms and plays; the second is being made
        // when the stop comes.
        let (dir, s, events) = streaming("stream-stop", 60, 10.0, None);
        run(async {
            let speaking = tokio::task::spawn_local({
                let s = s.clone();
                async move { s.handle(1, None, "speak", stream_say(THREE), &NoParts).await }
            });
            tokio::time::sleep(Duration::from_millis(90)).await;
            s.handle(2, None, "stop", Value::Null, &NoParts).await.unwrap();
            assert_eq!(speaking.await.unwrap().unwrap_err().code, code::STOPPED);
            // Long enough for a third piece to have been started, were it going to be.
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let names = events.names();
        assert_eq!(names.iter().filter(|e| *e == "play").count(), 1, "{names:?}");
        assert!(!names.contains(&"played".to_string()));
        assert_eq!(names.iter().filter(|e| e.starts_with("make")).count(), 2, "{names:?}");
        assert!(s.current.borrow().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_piece_that_fails_ends_it_after_the_ones_before_are_heard() {
        let (dir, s, events) = streaming("stream-fail", 5, 0.05, Some(1));
        let e = run(s.handle(1, None, "speak", stream_say(THREE), &NoParts)).unwrap_err();
        assert_eq!(e.code, code::FAILED);
        assert!(e.message.contains("no lexicon"), "{}", e.message);
        let names = events.names();
        assert_eq!(names.iter().filter(|e| *e == "play").count(), 1, "{names:?}");
        assert_eq!(
            names.iter().filter(|e| e.starts_with("make")).count(),
            2,
            "the third isn't made: {names:?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An archive that comes a byte every few milliseconds: a .tar.bz2 of a
    /// megabyte that doesn't compress, so it takes over an hour.
    struct Slow;

    impl install::Source for Slow {
        fn open(&self, _: &install::Archive) -> Result<Box<dyn std::io::Read + Send>, String> {
            struct Drip(std::io::Cursor<Vec<u8>>);
            impl std::io::Read for Drip {
                fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                    std::thread::sleep(Duration::from_millis(5));
                    self.0.read(&mut buf[..1])
                }
            }
            let mut x: u32 = 1;
            let noise: Vec<u8> = (0..1 << 20)
                .map(|_| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (x >> 24) as u8
                })
                .collect();
            let mut tar = tar::Builder::new(Vec::new());
            let mut h = tar::Header::new_gnu();
            h.set_size(noise.len() as u64);
            h.set_cksum();
            tar.append_data(&mut h, "top/noise", &noise[..]).unwrap();
            let raw = tar.into_inner().unwrap();
            let mut bz = Vec::new();
            std::io::Read::read_to_end(
                &mut bzip2::read::BzEncoder::new(&raw[..], bzip2::Compression::fast()),
                &mut bz,
            )
            .unwrap();
            Ok(Box::new(Drip(std::io::Cursor::new(bz))))
        }
    }

    #[test]
    fn installs_one_at_a_time_and_a_cancel_stops_it() {
        let (dir, wav) = setup("install");
        let (s, _) = speechd(dir.join("fresh"), wav, 0, 0.0);
        let archive = install::Archive { name: "slow", path: "slow", sha256: "", size: 1 << 30, keep: &[] };
        let s = Rc::new(Rc::into_inner(s).unwrap().installing_from(Arc::new(Slow), vec![archive]));
        run(async {
            let parts = Rc::new(Parts::default());
            let first = tokio::task::spawn_local({
                let (s, parts) = (s.clone(), parts.clone());
                async move { s.handle(1, None, "install", Value::Null, parts.as_ref()).await }
            });
            tokio::time::sleep(Duration::from_millis(50)).await;
            let e = s.handle(2, None, "install", Value::Null, &NoParts).await.unwrap_err();
            assert_eq!(e.code, code::BUSY);
            s.cancelled(1);
            assert_eq!(first.await.unwrap().unwrap_err().code, code::STOPPED);
            let parts = parts.0.borrow();
            assert_eq!(parts[0]["progress"]["step"], "Fetching slow");
            assert_eq!(parts[0]["progress"]["total"], 1u64 << 30);
        });
        assert!(s.installing.borrow().is_none());
        assert!(!dir.join("fresh").exists() && !dir.join("fresh.new").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn hear(recognizer: &str, source: Value) -> Value {
        serde_json::json!({ "recognizer": recognizer, "source": source })
    }

    #[test]
    fn lists_the_recognizers_and_clips() {
        let (dir, wav) = setup("recognizers");
        let (s, _) = speechd(dir.join("voices"), wav.clone(), 0, 0.0);
        let v = run(s.handle(1, None, "recognizers", Value::Null, &NoParts)).unwrap();
        assert_eq!(v["recognizers"][0]["id"], "moonshine-v2-tiny");
        assert_eq!(v["recognizers"][0]["installed"], true);
        assert_eq!(v["clips"][0]["id"], "jfk");
        assert_eq!(v["clips"][0]["installed"], true);
        let (s, _) = speechd(dir.join("elsewhere"), wav, 0, 0.0);
        let v = run(s.handle(1, None, "recognizers", Value::Null, &NoParts)).unwrap();
        assert_eq!(v["recognizers"][1]["installed"], false);
        let clip = serde_json::json!({"kind": "clip", "id": "jfk"});
        let e = run(s.handle(2, None, "listen", hear("moonshine-v2-tiny", clip), &NoParts)).unwrap_err();
        assert_eq!(e.code, code::NOT_INSTALLED);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listens_to_a_clip_or_to_speech_it_makes_without_playing_it() {
        let (dir, wav) = setup("listen");
        let (s, played) = speechd(dir.join("voices"), wav, 10, 0.05);
        let parts = Parts::default();
        let clip = serde_json::json!({"kind": "clip", "id": "jfk"});
        let answer = run(s.handle(1, None, "listen", hear("moonshine-v2-base", clip), &parts)).unwrap();
        assert_eq!(answer["text"], "heard it");
        assert_eq!(answer["timing"]["audio"], 1.0);
        assert!(answer.get("speech").is_none());
        assert_eq!(parts.0.take(), vec![serde_json::json!({"state": "recognizing"})]);
        let speech = serde_json::json!({"kind": "speech", "voice": "kitten-nano", "text": "Hello"});
        let answer = run(s.handle(2, None, "listen", hear("moonshine-v2-tiny", speech), &parts)).unwrap();
        assert_eq!(answer["speech"]["audio"], 1.0);
        let parts = parts.0.into_inner();
        assert_eq!(parts[0]["state"], "synthesizing");
        assert_eq!(parts[1]["state"], "recognizing");
        assert_eq!(parts[1]["speech"]["audio"], 1.0);
        assert_eq!(played.get(), 0, "a round trip isn't played");
        assert!(s.current.borrow().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_what_it_cant_listen_to_and_a_stop_stops_it() {
        let (dir, wav) = setup("listen-refuse");
        let (s, _) = speechd(dir.join("voices"), wav, 2_000, 0.0);
        let clip = serde_json::json!({"kind": "clip", "id": "jfk"});
        for params in [
            hear("nope", clip.clone()),
            hear("moonshine-v2-tiny", serde_json::json!({"kind": "clip", "id": "nope"})),
            hear(
                "moonshine-v2-tiny",
                serde_json::json!({"kind": "speech", "voice": "kitten-nano", "text": " "}),
            ),
            hear("moonshine-v2-tiny", serde_json::json!({"kind": "microphone"})),
        ] {
            let e = run(s.handle(1, None, "listen", params, &NoParts)).unwrap_err();
            assert_eq!(e.code, bus_code::BAD_REQUEST);
        }
        run(async {
            let listening = tokio::task::spawn_local({
                let s = s.clone();
                async move { s.handle(1, None, "listen", hear("moonshine-v2-tiny", clip), &NoParts).await }
            });
            tokio::time::sleep(Duration::from_millis(50)).await;
            s.handle(2, None, "stop", Value::Null, &NoParts).await.unwrap();
            assert_eq!(listening.await.unwrap().unwrap_err().code, code::STOPPED);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
