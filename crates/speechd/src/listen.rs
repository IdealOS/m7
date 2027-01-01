//! Hearing speech: the recognizers speechd knows, the sample clips, and running
//! the runtime's recognizer on a WAV file.
//!
//! They live beside the voices, as `tools/install-voices` lays them out:
//!
//! ```text
//! VOICES/runtime/sherpa-onnx-offline       sherpa-onnx 1.13.8's recognizer, and
//!                                          the libraries beside it (see voices)
//! VOICES/moonshine-v2-tiny/                encoder_model.ort, decoder_model_merged.ort, tokens.txt
//! VOICES/moonshine-v2-base/                the same files
//! VOICES/clips/jfk.wav                     the sample clips
//! ```

use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use protocol::speech::{Clip, Recognizer};

use crate::synth::{Failed, Runtime, fresh_dir, last_lines};

/// Threads a recognizer hears with: two are enough to hear faster than it was said.
pub(crate) const THREADS: u32 = 2;

/// The recognizer, under the voices directory.
pub const RUNTIME: &str = "runtime/sherpa-onnx-offline";

/// The file a recognizer hears, in its own directory.
pub const INPUT: &str = "heard.wav";

/// The largest WAV `listen` hears: about five minutes at 24 kHz. Moonshine is
/// trained on utterances, not long recordings.
pub const MAX_INPUT: u64 = 16 * 1024 * 1024;

/// A recognizer speechd can listen with, and where its files are.
#[derive(Debug, Clone, PartialEq)]
pub struct KnownRecognizer {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub license: &'static str,
}

/// The recognizers, the default first. Measured on a Pi 4 (2026-12-11) with the
/// desktop running, on 40 LibriSpeech clips (word errors) and 94 s of them
/// (speed); see the spike's REPORT.md.
pub const RECOGNIZERS: &[KnownRecognizer] = &[
    KnownRecognizer {
        id: "moonshine-v2-tiny",
        name: "Moonshine v2 tiny",
        description: "Moonshine v2 tiny, 43 MB. About 5x faster than it's spoken on a Pi 4, in 150 MB; 7% of words wrong on audiobook speech.",
        license: "MIT",
    },
    KnownRecognizer {
        id: "moonshine-v2-base",
        name: "Moonshine v2 base",
        description: "Moonshine v2 base, 141 MB. About 3x faster than it's spoken on a Pi 4, in 380 MB; 4.6% of words wrong.",
        license: "MIT",
    },
];

/// The model files each recognizer needs, in its directory.
const MODEL_FILES: [&str; 3] = ["encoder_model.ort", "decoder_model_merged.ort", "tokens.txt"];

/// A sample recording to listen to.
#[derive(Debug, Clone, PartialEq)]
pub struct KnownClip {
    pub id: &'static str,
    pub name: &'static str,
    pub text: &'static str,
}

/// The sample clips.
pub const CLIPS: &[KnownClip] = &[KnownClip {
    id: "jfk",
    name: "John F. Kennedy, 1961 (4 s)",
    text: "Ask not what your country can do for you, ask what you can do for your country.",
}];

/// The recognizer called `id`.
pub fn find(id: &str) -> Option<&'static KnownRecognizer> {
    RECOGNIZERS.iter().find(|r| r.id == id)
}

/// The clip called `id`.
pub fn find_clip(id: &str) -> Option<&'static KnownClip> {
    CLIPS.iter().find(|c| c.id == id)
}

impl KnownRecognizer {
    /// The files it needs, under `voices`.
    pub fn files(&self, voices: &Path) -> Vec<PathBuf> {
        let mut files = vec![
            voices.join(RUNTIME),
            voices.join(crate::voices::LIBRARY),
            voices.join(crate::voices::ONNX_LIBRARY),
        ];
        files.extend(self.model_files(voices));
        files
    }

    /// Its [`MODEL_FILES`], under `voices`.
    pub(crate) fn model_files(&self, voices: &Path) -> [PathBuf; 3] {
        MODEL_FILES.map(|f| voices.join(self.id).join(f))
    }

    /// Whether everything it needs is under `voices`.
    pub fn installed(&self, voices: &Path) -> bool {
        self.files(voices).iter().all(|f| f.exists())
    }

    /// What `recognizers` says of it.
    pub fn describe(&self, voices: &Path) -> Recognizer {
        Recognizer {
            id: self.id.into(),
            name: self.name.into(),
            description: self.description.into(),
            license: self.license.into(),
            installed: self.installed(voices),
        }
    }

    /// The runtime's arguments to hear [`INPUT`] in its working directory.
    pub fn args(&self, voices: &Path) -> Vec<String> {
        let at = |f: &str| voices.join(self.id).join(f).to_string_lossy().into_owned();
        vec![
            format!("--moonshine-encoder={}", at("encoder_model.ort")),
            format!("--moonshine-merged-decoder={}", at("decoder_model_merged.ort")),
            format!("--tokens={}", at("tokens.txt")),
            format!("--num-threads={THREADS}"),
            INPUT.into(),
        ]
    }
}

impl KnownClip {
    /// Its file, under `voices`.
    pub fn path(&self, voices: &Path) -> PathBuf {
        voices.join("clips").join(format!("{}.wav", self.id))
    }

    /// What `recognizers` says of it.
    pub fn describe(&self, voices: &Path) -> Clip {
        Clip {
            id: self.id.into(),
            name: self.name.into(),
            text: self.text.into(),
            installed: self.path(voices).is_file(),
        }
    }
}

/// What a recognizer heard, and how long it took.
#[derive(Debug, PartialEq)]
pub struct Heard {
    pub text: String,
    /// Seconds from starting the runtime to its end.
    pub total: f64,
    /// Seconds recognizing, as the runtime says.
    pub decode: f64,
    /// Seconds of speech heard.
    pub audio: f64,
}

/// What happens while sound is followed.
#[derive(Debug, Clone, PartialEq)]
pub enum Hearing {
    /// The recognizer is loaded: sound sent from now on is heard.
    Ready,
    /// Someone started, or stopped, speaking.
    Speaking(bool),
    /// An utterance, `audio` seconds of speech recognized in `decode`.
    Heard { text: String, decode: f64, audio: f64 },
}

/// Hears speech. A trait so tests can hear it without the runtime.
pub trait Listener: Send + Sync {
    /// What `recognizer` hears in the WAV `input`, giving up as soon as `stop`
    /// is set.
    fn hear(
        &self,
        recognizer: &KnownRecognizer,
        input: &mut File,
        stop: &AtomicBool,
    ) -> Result<Heard, Failed>;

    /// Hear `sound` (mono `f32` at [`crate::hearing::RATE`]) as it comes, telling
    /// `tell` each utterance soon after it's said, until `sound` closes and the
    /// last is told, or `stop` is set.
    fn follow(
        &self,
        recognizer: &KnownRecognizer,
        sound: OwnedFd,
        stop: &AtomicBool,
        tell: &mut dyn FnMut(Hearing),
    ) -> Result<(), Failed>;
}

impl Listener for Runtime {
    fn hear(
        &self,
        recognizer: &KnownRecognizer,
        input: &mut File,
        stop: &AtomicBool,
    ) -> Result<Heard, Failed> {
        let dir = self.scratch().join("listening");
        fresh_dir(&dir)?;
        // A copy in its own directory: the sandbox lets it read only that and
        // the voices directory.
        let copy = (|| {
            use std::io::Read;
            let mut to = File::create(dir.join(INPUT))?;
            let n = std::io::copy(&mut input.take(MAX_INPUT + 1), &mut to)?;
            Ok::<u64, std::io::Error>(n)
        })()
        .map_err(|e| Failed::Runtime(format!("can't copy the speech to hear: {e}")))?;
        if copy > MAX_INPUT {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(Failed::Runtime(format!("the speech is over {} MB", MAX_INPUT / 1024 / 1024)));
        }
        let ran = self.run(&self.voices().join(RUNTIME), &recognizer.args(self.voices()), &dir, stop);
        let _ = std::fs::remove_dir_all(&dir);
        let ran = ran?;
        let (decode, audio) = timings(&ran.err).ok_or_else(|| {
            Failed::Runtime(format!("the runtime didn't say how long: {}", last_lines(&ran.err, 3)))
        })?;
        let text = text(&ran.out).ok_or_else(|| {
            Failed::Runtime(format!("the runtime heard nothing: {}", last_lines(&ran.err, 3)))
        })?;
        Ok(Heard { text, total: ran.total, decode, audio })
    }

    fn follow(
        &self,
        recognizer: &KnownRecognizer,
        sound: OwnedFd,
        stop: &AtomicBool,
        tell: &mut dyn FnMut(Hearing),
    ) -> Result<(), Failed> {
        let vad = self.scratch().join("vad");
        let start = crate::hearing::Start {
            program: self.program(),
            voices: self.voices(),
            vad: &vad,
            sandboxed: self.sandboxed(),
        };
        crate::hearing::follow(&start, recognizer, sound, stop, tell)
    }
}

/// The text the runtime heard: the `text` of the JSON line it prints.
pub fn text(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let v: serde_json::Value = serde_json::from_str(l.trim()).ok()?;
        Some(v.get("text")?.as_str()?.trim().to_string())
    })
}

/// The runtime's timings, from `Real time factor (RTF): 0.810 / 3.845 = 0.211`:
/// seconds recognizing and seconds of speech.
pub fn timings(err: &str) -> Option<(f64, f64)> {
    let line = err.lines().find_map(|l| l.trim().strip_prefix("Real time factor (RTF):"))?;
    let (decode, rest) = line.split_once('/')?;
    let audio = rest.split_once('=').map_or(rest, |(a, _)| a);
    let num = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
    Some((num(decode)?, num(audio)?))
}

/// A [`Listener`] that hears `text` after a pause, saying it took `decode`
/// seconds (and `total` with loading) to hear `audio` seconds of speech: for
/// tests, app screenshots, and `speechd --fake`.
pub struct FakeListener {
    pub text: String,
    pub delay: Duration,
    pub total: f64,
    pub decode: f64,
    pub audio: f64,
}

impl FakeListener {
    /// Hears `text` after `delay`, saying it took that long to hear a second.
    pub fn new(text: &str, delay: Duration) -> FakeListener {
        let secs = delay.as_secs_f64();
        FakeListener { text: text.into(), delay, total: secs, decode: secs, audio: 1.0 }
    }
}

impl Listener for FakeListener {
    fn hear(&self, _: &KnownRecognizer, _: &mut File, stop: &AtomicBool) -> Result<Heard, Failed> {
        let until = Instant::now() + self.delay;
        while Instant::now() < until {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(Failed::Stopped);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(Heard { text: self.text.clone(), total: self.total, decode: self.decode, audio: self.audio })
    }

    /// Hears `text` once, as soon as there's any sound.
    fn follow(
        &self,
        recognizer: &KnownRecognizer,
        sound: OwnedFd,
        stop: &AtomicBool,
        tell: &mut dyn FnMut(Hearing),
    ) -> Result<(), Failed> {
        use std::io::Read;
        tell(Hearing::Ready);
        let mut sound = File::from(sound);
        let mut buf = [0; 4096];
        let mut heard = false;
        while sound.read(&mut buf).is_ok_and(|n| n > 0) {
            if !heard {
                tell(Hearing::Speaking(true));
                let h = self.hear(recognizer, &mut sound, stop)?;
                tell(Hearing::Speaking(false));
                tell(Hearing::Heard { text: h.text, decode: h.decode, audio: h.audio });
                heard = true;
            }
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(Failed::Stopped);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizers_and_clips_have_their_own_ids_and_the_default_is_first() {
        assert_eq!(RECOGNIZERS[0].id, "moonshine-v2-tiny");
        for (i, r) in RECOGNIZERS.iter().enumerate() {
            assert_eq!(find(r.id), Some(r));
            assert!(RECOGNIZERS[i + 1..].iter().all(|o| o.id != r.id));
            assert!(crate::voices::find(r.id).is_none(), "a recognizer's directory isn't a voice's");
        }
        assert_eq!(find_clip("jfk"), Some(&CLIPS[0]));
        assert_eq!(find("nope"), None);
    }

    #[test]
    fn the_runtime_hears_the_input_in_its_own_directory() {
        let args = find("moonshine-v2-tiny").unwrap().args(Path::new("/data/voices"));
        assert_eq!(args[0], "--moonshine-encoder=/data/voices/moonshine-v2-tiny/encoder_model.ort");
        assert!(args.contains(&"--num-threads=2".to_string()));
        assert_eq!(args.last().unwrap(), INPUT);
    }

    #[test]
    fn reads_what_the_runtime_heard_and_how_long_it_took() {
        let out =
            "{\"lang\": \"\", \"text\": \" Ask not what your country can do for you.\", \"tokens\": []}\n";
        assert_eq!(text(out).as_deref(), Some("Ask not what your country can do for you."));
        assert_eq!(text("nothing\n"), None);
        let err = "Elapsed seconds: 0.810 s\nReal time factor (RTF): 0.810 / 3.845 = 0.211\n";
        assert_eq!(timings(err), Some((0.81, 3.845)));
        assert_eq!(timings("Elapsed seconds: 1 s"), None);
        assert_eq!(timings("Real time factor (RTF): x / 1 = 1"), None);
    }

    #[test]
    fn a_recognizer_is_installed_when_all_its_files_are_there() {
        let dir = std::env::temp_dir().join(format!("speechd-recognizer-files-{}", std::process::id()));
        let r = find("moonshine-v2-tiny").unwrap();
        assert!(!r.installed(&dir));
        for f in r.files(&dir) {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b"").unwrap();
        }
        assert!(r.describe(&dir).installed);
        assert!(!find("moonshine-v2-base").unwrap().installed(&dir));
        assert!(!CLIPS[0].describe(&dir).installed);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A pretend recognizer: a shell script that checks it was handed the
    /// input, and prints what the real one does.
    #[test]
    fn hears_with_the_runtime_and_clears_its_directory() {
        let dir = std::env::temp_dir().join(format!("speechd-hear-{}", std::process::id()));
        let voices = dir.join("voices");
        let program = voices.join(RUNTIME);
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(
            &program,
            "#!/bin/sh\n[ \"$(cat heard.wav)\" = RIFF ] || exit 3\n\
             echo '{\"text\": \"hello there\"}'\necho 'Real time factor (RTF): 0.5 / 2 = 0.25' >&2\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let wav = dir.join("in.wav");
        std::fs::write(&wav, b"RIFF").unwrap();
        let r = Runtime::new(voices, dir.join("scratch"), false);
        let heard = r
            .hear(find("moonshine-v2-tiny").unwrap(), &mut File::open(&wav).unwrap(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!((heard.text.as_str(), heard.decode, heard.audio), ("hello there", 0.5, 2.0));
        assert!(!dir.join("scratch/listening").exists(), "its directory is cleared");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
