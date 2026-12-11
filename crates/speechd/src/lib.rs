//! The `speech` service (see `protocol::speech`): text to speech on the device.
//!
//! [`voices`] knows the voices and the runtime's arguments for each; [`synth`]
//! runs the runtime (sherpa-onnx), sandboxed, once per utterance; [`Speechd`]
//! answers the bus, one utterance at a time, and has a [`Player`] (audiod, in
//! [`AudiodPlayer`]) play what was made.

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
use protocol::speech::{MAX_TEXT, SpeakParams, SpeakPart, SpeakResult, Timing, VoicesResult, code, method};
use serde_json::Value;
use tokio::sync::oneshot;

use synth::{Failed, Synth};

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

pub struct Speechd<P: Player> {
    voices: PathBuf,
    synth: Arc<dyn Synth>,
    player: P,
    current: RefCell<Option<Current>>,
    count: Cell<u64>,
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
    pub fn new(voices: PathBuf, synth: Arc<dyn Synth>, player: P) -> Speechd<P> {
        Speechd { voices, synth, player, current: RefCell::new(None), count: Cell::new(0) }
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
    }

    async fn speak(&self, request: u64, p: SpeakParams, reply: &impl Reply) -> Result<Value, BusError> {
        let voice = voices::find(&p.voice)
            .ok_or_else(|| error(bus_code::BAD_REQUEST, format!("no voice {:?}", p.voice)))?;
        if p.text.trim().is_empty() || p.text.len() > MAX_TEXT {
            return Err(error(
                bus_code::BAD_REQUEST,
                format!("the text is 1 to {MAX_TEXT} bytes, not all space"),
            ));
        }
        if !voice.installed(&self.voices) {
            return Err(error(
                code::NOT_INSTALLED,
                format!("{} isn't installed in {} (tools/install-voices)", voice.name, self.voices.display()),
            ));
        }
        // A new utterance stops the one before.
        self.stop();
        let n = self.count.get() + 1;
        self.count.set(n);
        let stop = synth::stop_flag();
        let (cancel, mut cancelled) = oneshot::channel();
        *self.current.borrow_mut() = Some(Current { n, request, stop: stop.clone(), cancel });
        let answer = async {
            reply.part(to_value(SpeakPart::Synthesizing)).await;
            let synth = self.synth.clone();
            let text = p.text.clone();
            let made = tokio::task::spawn_blocking(move || synth.make(voice, &text, &stop))
                .await
                .map_err(|e| error(code::FAILED, format!("making it stopped: {e}")))?;
            let made = match made {
                Ok(m) => m,
                Err(Failed::Stopped) => return Err(stopped()),
                Err(Failed::Runtime(why)) => return Err(error(code::FAILED, why)),
            };
            let rtf = if made.audio > 0.0 { made.generate / made.audio } else { 0.0 };
            let timing = Timing { total: made.total, generate: made.generate, audio: made.audio, rtf };
            log::info!(
                "speechd: {} made {:.2} s of speech in {:.2} s ({:.2} s with loading; RTF {rtf:.2})",
                voice.id,
                made.audio,
                made.generate,
                made.total
            );
            reply.part(to_value(SpeakPart::Speaking { timing: timing.clone() })).await;
            tokio::select! {
                played = self.player.play(made.wav) => played.map_err(|e| error(code::FAILED, e))?,
                _ = &mut cancelled => return Err(stopped()),
            }
            Ok(to_value(SpeakResult { timing }))
        }
        .await;
        // It's done: no longer the one under way (unless a newer one is).
        let mut current = self.current.borrow_mut();
        if current.as_ref().is_some_and(|c| c.n == n) {
            *current = None;
        }
        answer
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

    /// A voices directory with every voice "installed" (empty files), and a WAV.
    fn setup(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("speechd-{name}-{}", std::process::id()));
        let voices = dir.join("voices");
        for v in voices::VOICES {
            for f in v.files(&voices) {
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(&f, b"").unwrap();
            }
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
        let player = Pretend { secs: play_secs, played: played.clone() };
        (Rc::new(Speechd::new(voices, synth, player)), played)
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
}
