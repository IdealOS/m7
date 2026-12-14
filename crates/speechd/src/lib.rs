//! The `speech` service (see `protocol::speech`): text to speech on the device,
//! and speech to text.
//!
//! [`voices`] knows the voices and the runtime's arguments for each; [`synth`]
//! runs the runtime (sherpa-onnx), sandboxed, once per utterance; [`listen`]
//! knows the recognizers and sample clips, and hears speech with the runtime's
//! recognizer; [`Speechd`] answers the bus, one utterance at a time, and has a
//! [`Player`] (audiod, in [`AudiodPlayer`]) play what was made. [`install`]
//! fetches the runtime, voices and recognizers into the voices directory.

pub mod install;
pub mod listen;
pub mod synth;
pub mod voices;

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bus_client::service::{error, parse, to_value};
use bus_client::{Client, Incoming};
use protocol::BusError;
use protocol::audio::{self, SoundEvent, SoundSetParams};
use protocol::bus::code as bus_code;
use protocol::speech::{
    ListenParams, ListenPart, ListenResult, ListenSource, MAX_TEXT, RecognitionTiming, RecognizersResult,
    SpeakParams, SpeakPart, SpeakResult, Timing, VoicesResult, code, method,
};
use serde_json::Value;
use tokio::sync::oneshot;

use listen::Listener;
use synth::{Failed, Made, Synth};

/// Plays speech. A trait so tests can play it without audiod.
pub trait Player {
    /// Play `wav` to its end. Dropping the future stops it.
    fn play(&self, wav: File) -> impl Future<Output = Result<(), String>>;
}

/// Plays through audiod, as its sound (a video's sound is played the same way).
pub struct AudiodPlayer {
    pub bus: Client,
}

impl Player for AudiodPlayer {
    async fn play(&self, wav: File) -> Result<(), String> {
        let fds = vec![std::os::fd::OwnedFd::from(wav)];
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
}

/// No parts: a request that wasn't streamed.
pub struct NoParts;

impl Reply for NoParts {
    async fn part(&self, _: Value) {}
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

impl<P: Player> Speechd<P> {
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

    /// Answer `method` for request `request`, sending any parts to `reply`.
    pub async fn handle(
        &self,
        request: u64,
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
                self.stop();
                Ok(Value::Null)
            }
            method::SPEAK => self.speak(request, parse(params)?, reply).await,
            method::RECOGNIZERS => Ok(to_value(RecognizersResult {
                recognizers: listen::RECOGNIZERS.iter().map(|r| r.describe(&self.voices)).collect(),
                clips: listen::CLIPS.iter().map(|c| c.describe(&self.voices)).collect(),
            })),
            method::LISTEN => self.listen(request, parse(params)?, reply).await,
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
        *self.current.borrow_mut() = Some(Current { n, request, stop: stop.clone(), cancel });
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
        let (n, stop, mut cancelled) = self.begin(request);
        let answer = async {
            reply.part(to_value(SpeakPart::Synthesizing)).await;
            let (made, timing) = self.make(voice, &p.text, stop).await?;
            reply.part(to_value(SpeakPart::Speaking { timing: timing.clone() })).await;
            tokio::select! {
                played = self.player.play(made.wav) => played.map_err(|e| error(code::FAILED, e))?,
                _ = &mut cancelled => return Err(stopped()),
            }
            Ok(to_value(SpeakResult { timing }))
        }
        .await;
        self.end(n);
        answer
    }

    async fn listen(&self, request: u64, p: ListenParams, reply: &impl Reply) -> Result<Value, BusError> {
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
            let rtf = if heard.audio > 0.0 { heard.decode / heard.audio } else { 0.0 };
            log::info!(
                "speechd: {} heard {:.2} s of speech in {:.2} s ({:.2} s with loading; RTF {rtf:.2})",
                recognizer.id,
                heard.audio,
                heard.decode,
                heard.total
            );
            let timing =
                RecognitionTiming { total: heard.total, decode: heard.decode, audio: heard.audio, rtf };
            Ok(to_value(ListenResult { text: heard.text, timing, speech }))
        }
        .await;
        self.end(n);
        answer
    }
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
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, params, stream, .. } => {
                let (s, bus) = (speechd.clone(), bus.clone());
                tokio::task::spawn_local(async move {
                    let answer = if stream {
                        s.handle(id, &method, params, &BusParts { bus: bus.clone(), id }).await
                    } else {
                        s.handle(id, &method, params, &NoParts).await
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
    use std::time::Duration;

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
        let v = run(s.handle(1, "voices", Value::Null, &NoParts)).unwrap();
        assert_eq!(v["voices"][0]["id"], "piper-lessac-medium");
        assert_eq!(v["voices"][0]["installed"], true);
        assert_eq!(v["voices"][1]["sampleRate"], 24_000);
        let (s, _) = speechd(dir.join("elsewhere"), wav, 0, 0.0);
        let v = run(s.handle(1, "voices", Value::Null, &NoParts)).unwrap();
        assert_eq!(v["voices"][1]["installed"], false);
        let e = run(s.handle(2, "speak", say("kitten-nano", "hi"), &NoParts)).unwrap_err();
        assert_eq!(e.code, code::NOT_INSTALLED);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn speaks_saying_each_state_and_answers_once_heard() {
        let (dir, wav) = setup("speak");
        let (s, played) = speechd(dir.join("voices"), wav, 20, 0.05);
        let parts = Parts::default();
        let answer = run(s.handle(1, "speak", say("kitten-nano", "Hello there"), &parts)).unwrap();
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
            let e = run(s.handle(1, "speak", params, &NoParts)).unwrap_err();
            assert_eq!(e.code, bus_code::BAD_REQUEST);
        }
        assert_eq!(run(s.handle(1, "sing", Value::Null, &NoParts)).unwrap_err().code, bus_code::BAD_REQUEST);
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
                async move { s.handle(1, "speak", say("kitten-nano", "one"), &NoParts).await }
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
            let second = tokio::task::spawn_local({
                let s = s.clone();
                async move { s.handle(2, "speak", say("piper-lessac-medium", "two"), &NoParts).await }
            });
            assert_eq!(first.await.unwrap().unwrap_err().code, code::STOPPED);
            // Stopped by `stop`.
            tokio::time::sleep(Duration::from_millis(100)).await;
            s.handle(3, "stop", Value::Null, &NoParts).await.unwrap();
            assert_eq!(second.await.unwrap().unwrap_err().code, code::STOPPED);
            // Stopped while being made, by its request's cancel; another request's
            // cancel doesn't touch it.
            let third = tokio::task::spawn_local({
                let s = s.clone();
                async move { s.handle(4, "speak", say("kitten-nano", "three"), &NoParts).await }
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
                async move { s.handle(1, "install", Value::Null, parts.as_ref()).await }
            });
            tokio::time::sleep(Duration::from_millis(50)).await;
            let e = s.handle(2, "install", Value::Null, &NoParts).await.unwrap_err();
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
        let v = run(s.handle(1, "recognizers", Value::Null, &NoParts)).unwrap();
        assert_eq!(v["recognizers"][0]["id"], "moonshine-v2-tiny");
        assert_eq!(v["recognizers"][0]["installed"], true);
        assert_eq!(v["clips"][0]["id"], "jfk");
        assert_eq!(v["clips"][0]["installed"], true);
        let (s, _) = speechd(dir.join("elsewhere"), wav, 0, 0.0);
        let v = run(s.handle(1, "recognizers", Value::Null, &NoParts)).unwrap();
        assert_eq!(v["recognizers"][1]["installed"], false);
        let clip = serde_json::json!({"kind": "clip", "id": "jfk"});
        let e = run(s.handle(2, "listen", hear("moonshine-v2-tiny", clip), &NoParts)).unwrap_err();
        assert_eq!(e.code, code::NOT_INSTALLED);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listens_to_a_clip_or_to_speech_it_makes_without_playing_it() {
        let (dir, wav) = setup("listen");
        let (s, played) = speechd(dir.join("voices"), wav, 10, 0.05);
        let parts = Parts::default();
        let clip = serde_json::json!({"kind": "clip", "id": "jfk"});
        let answer = run(s.handle(1, "listen", hear("moonshine-v2-base", clip), &parts)).unwrap();
        assert_eq!(answer["text"], "heard it");
        assert_eq!(answer["timing"]["audio"], 1.0);
        assert!(answer.get("speech").is_none());
        assert_eq!(parts.0.take(), vec![serde_json::json!({"state": "recognizing"})]);
        let speech = serde_json::json!({"kind": "speech", "voice": "kitten-nano", "text": "Hello"});
        let answer = run(s.handle(2, "listen", hear("moonshine-v2-tiny", speech), &parts)).unwrap();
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
            let e = run(s.handle(1, "listen", params, &NoParts)).unwrap_err();
            assert_eq!(e.code, bus_code::BAD_REQUEST);
        }
        run(async {
            let listening = tokio::task::spawn_local({
                let s = s.clone();
                async move { s.handle(1, "listen", hear("moonshine-v2-tiny", clip), &NoParts).await }
            });
            tokio::time::sleep(Duration::from_millis(50)).await;
            s.handle(2, "stop", Value::Null, &NoParts).await.unwrap();
            assert_eq!(listening.await.unwrap().unwrap_err().code, code::STOPPED);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
