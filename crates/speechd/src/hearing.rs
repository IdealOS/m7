//! Hearing speech as it's said: a process that listens to sound from a pipe.
//!
//! speechd runs itself again as `speechd --hear RECOGNIZER VOICES VAD`
//! ([`serve`]), which reads sound from its input (mono `f32` at [`RATE`], as
//! audiod's `record` writes it) until that closes. It keeps what comes while it
//! opens sherpa-onnx's C library and loads the recognizer, once, so the microphone
//! can be on from the start. Silero VAD splits the sound into utterances,
//! and each is recognized as soon as it has been said. [`follow`] is speechd's
//! end: the pipe goes from audiod to this process, so speechd never has the sound
//! itself, and nothing writes it anywhere.
//!
//! It's sandboxed as the speech engine is (see [`crate::engine`]): no network,
//! nowhere to write, and it reads only the system's libraries, the voices and
//! the VAD's model. It prints a line of JSON, a [`Said`], for each thing that happens.

use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_void};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::engine::{Library, cstring, output_aside, stand_back};
use crate::listen::{Hearing, KnownRecognizer, THREADS};
use crate::synth::{Failed, RUNTIME_MEMORY, RUNTIME_TIME, RUNTIME_USER, last_lines, spawn};

/// The argument that makes speechd this process.
pub const FLAG: &str = "--hear";

/// The samples a second it listens to.
pub const RATE: u32 = 16_000;

/// Silero VAD's model, and its name in the directory it's put in to be read.
const VAD: &[u8] = include_bytes!("../../../third_party/silero-vad/silero_vad.onnx");
const VAD_FILE: &str = "silero_vad.onnx";

/// The samples the VAD takes at a time.
const WINDOW: usize = 512;
/// How long a pause ends an utterance, in seconds.
const PAUSE: f32 = 0.5;
/// The shortest sound taken for speech.
const SHORTEST: f32 = 0.25;
/// An utterance longer than this is cut at the next slight pause: Moonshine is
/// trained on utterances of up to half a minute.
const LONGEST: f32 = 20.0;
/// The most sound kept, in bytes, while the recognizer loads or is busy with an
/// utterance: a minute. Past it audiod drops what doesn't fit in the pipe.
const MOST_KEPT: usize = 60 * RATE as usize * 4;

/// The longest line it says: an utterance is at most a few hundred words.
const MAX_LINE: u64 = 64 * 1024;
/// The most of its errors kept, the newest.
const MAX_LOG: usize = 16 * 1024;

/// What a line it prints says. None for anything odd: a library ran on
/// whatever was heard.
fn said(line: &str) -> Option<Hearing> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v["said"].as_str()? {
        "ready" => Some(Hearing::Ready),
        "speaking" => Some(Hearing::Speaking(v["speaking"].as_bool()?)),
        "heard" => {
            let secs = |k: &str| v[k].as_f64().filter(|s| s.is_finite() && *s >= 0.0);
            let text = v["text"].as_str()?.to_string();
            Some(Hearing::Heard { text, decode: secs("decode")?, audio: secs("audio")? })
        }
        _ => None,
    }
}

/// Put the VAD's model in `dir`, where the sandboxed process may read it.
fn put_vad(dir: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join(VAD_FILE);
    std::fs::create_dir_all(dir)?;
    std::fs::write(&file, VAD)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644))?;
    Ok(file)
}

/// The process, killed if it's dropped before it has ended.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// How to start the process.
pub struct Start<'a> {
    /// speechd itself.
    pub program: &'a Path,
    pub voices: &'a Path,
    /// Where to put the VAD's model.
    pub vad: &'a Path,
    pub sandboxed: bool,
}

/// Listen to `sound` with `recognizer`, telling `tell` what it hears, until
/// `sound` closes and the last of it is recognized, or `stop` is set.
pub fn follow(
    start: &Start,
    recognizer: &KnownRecognizer,
    sound: OwnedFd,
    stop: &AtomicBool,
    tell: &mut dyn FnMut(Hearing),
) -> Result<(), Failed> {
    let Start { program, voices, vad: dir, sandboxed } = *start;
    let vad = put_vad(dir).map_err(|e| Failed::Runtime(format!("can't write {VAD_FILE}: {e}")))?;
    let mut cmd = Command::new(program);
    cmd.arg(FLAG).arg(recognizer.id).arg(voices).arg(vad);
    cmd.stdin(Stdio::from(sound)).stdout(Stdio::piped()).stderr(Stdio::piped());
    if sandboxed {
        use sandbox::{Limit, Sandbox, Spec};
        let limits = vec![
            (Limit::Memory, RUNTIME_MEMORY),
            (Limit::FileSize, 0),
            (Limit::OpenFiles, 64),
            (Limit::CoreSize, 0),
        ];
        let mut spec = Spec::for_helper(program, RUNTIME_USER, limits);
        spec.read_exec.push(voices.to_path_buf());
        spec.read_exec.push(dir.to_path_buf());
        let sb = Sandbox::prepare(&spec).map_err(|e| Failed::Runtime(format!("can't sandbox it: {e}")))?;
        use std::os::unix::process::CommandExt;
        // SAFETY: enter only makes system calls, between fork and exec.
        unsafe { cmd.pre_exec(move || sb.enter()) };
    }
    let started = Instant::now();
    let child =
        spawn(&mut cmd).map_err(|e| Failed::Runtime(format!("can't start {}: {e}", program.display())))?;
    // Its end of the pipe is its own now: with this one open, audiod wouldn't
    // notice it ending.
    drop(cmd);
    let mut child = Running(child);
    let output = child.0.stdout.take().expect("piped");
    let mut errors = child.0.stderr.take().expect("piped");
    let (tx, lines) = channel();
    std::thread::spawn(move || {
        let mut output = BufReader::new(output);
        loop {
            let mut line = String::new();
            match (&mut output).take(MAX_LINE).read_line(&mut line) {
                Ok(1..) if tx.send(line).is_ok() => {}
                _ => break,
            }
        }
    });
    let log = std::thread::spawn(move || {
        let (mut log, mut buf) = (VecDeque::new(), [0; 1024]);
        while let Ok(n @ 1..) = errors.read(&mut buf) {
            log.extend(&buf[..n]);
            let over = log.len().saturating_sub(MAX_LOG);
            log.drain(..over);
        }
        String::from_utf8_lossy(&Vec::from(log)).into_owned()
    });
    let mut ready = false;
    loop {
        match lines.recv_timeout(Duration::from_millis(10)) {
            Ok(line) => {
                let heard =
                    said(&line).ok_or_else(|| Failed::Runtime("the recognizer said something odd".into()))?;
                ready |= heard == Hearing::Ready;
                tell(heard);
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Relaxed) => return Err(Failed::Stopped),
            Err(RecvTimeoutError::Timeout) if !ready && started.elapsed() > RUNTIME_TIME => {
                let secs = RUNTIME_TIME.as_secs();
                return Err(Failed::Runtime(format!("loading the recognizer took over {secs} s")));
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    let status = child.0.wait().map_err(|e| Failed::Runtime(e.to_string()))?;
    if status.success() {
        return Ok(());
    }
    let words = last_lines(&log.join().unwrap_or_default(), 3);
    Err(Failed::Runtime(format!("the recognizer ended ({status}): {words}")))
}

/// Be the process: load `recognizer` and hear the input to its end.
pub fn serve(recognizer: &str, voices: &Path, vad: &Path) -> Result<(), String> {
    let known = crate::listen::find(recognizer).ok_or_else(|| format!("no recognizer {recognizer:?}"))?;
    let mut out = output_aside()?;
    stand_back();
    // Read on a thread of its own, so what's said while the recognizer loads, or
    // is busy with an utterance, is kept.
    let sound = Arc::new(Kept::default());
    let keep = sound.clone();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = input.read(&mut buf) {
            keep.add(&buf[..n]);
        }
        keep.end();
    });
    let library = Library::open(voices)?;
    let recognizer = Recognizer::load(&library, known, voices)?;
    let mut vad = Vad::load(&library, vad)?;
    let mut say = move |v: Value| writeln!(out, "{v}").map_err(|e| format!("can't say what was heard: {e}"));
    say(json!({ "said": "ready" }))?;

    let mut samples = Samples::default();
    let mut speaking = false;
    let hear = |samples: &[f32]| {
        let started = Instant::now();
        let text = recognizer.hear(samples)?;
        // A cough or a knock the VAD took for speech.
        if text.is_empty() {
            return Ok(None);
        }
        let (decode, audio) = (started.elapsed().as_secs_f64(), samples.len() as f64 / f64::from(RATE));
        Ok::<_, String>(Some(json!({ "said": "heard", "text": text, "decode": decode, "audio": audio })))
    };
    while let Some(bytes) = sound.take() {
        samples.add(&bytes);
        while let Some(window) = samples.window() {
            vad.accept(&window);
            let now = vad.speaking();
            if now != speaking {
                speaking = now;
                say(json!({ "said": "speaking", "speaking": speaking }))?;
            }
            while let Some(utterance) = vad.next() {
                if let Some(heard) = hear(&utterance)? {
                    say(heard)?;
                }
            }
        }
    }
    vad.flush();
    while let Some(utterance) = vad.next() {
        if let Some(heard) = hear(&utterance)? {
            say(heard)?;
        }
    }
    Ok(())
}

/// Sound that has come and hasn't been heard yet, up to [`MOST_KEPT`].
#[derive(Default)]
struct Kept {
    /// The sound, and whether there's no more to come.
    sound: Mutex<(Vec<u8>, bool)>,
    changed: Condvar,
}

impl Kept {
    /// Keep `bytes`, once there's room.
    fn add(&self, bytes: &[u8]) {
        let sound = self.sound.lock().unwrap();
        let mut sound = self.changed.wait_while(sound, |s| s.0.len() >= MOST_KEPT).unwrap();
        sound.0.extend_from_slice(bytes);
        self.changed.notify_all();
    }

    fn end(&self) {
        self.sound.lock().unwrap().1 = true;
        self.changed.notify_all();
    }

    /// All that's kept, once there's any: none when it has ended.
    fn take(&self) -> Option<Vec<u8>> {
        let sound = self.sound.lock().unwrap();
        let mut sound = self.changed.wait_while(sound, |s| s.0.is_empty() && !s.1).unwrap();
        self.changed.notify_all();
        Some(std::mem::take(&mut sound.0)).filter(|s| !s.is_empty())
    }
}

/// Bytes from the pipe, which may end in the middle of a sample, as windows of
/// samples.
#[derive(Default)]
struct Samples(VecDeque<u8>);

impl Samples {
    fn add(&mut self, bytes: &[u8]) {
        self.0.extend(bytes);
    }

    /// The next [`WINDOW`] samples, once there are as many.
    fn window(&mut self) -> Option<Vec<f32>> {
        if self.0.len() < WINDOW * 4 {
            return None;
        }
        let bytes: Vec<u8> = self.0.drain(..WINDOW * 4).collect();
        let sample = |b: &[u8; 4]| {
            let s = f32::from_le_bytes(*b);
            if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 }
        };
        Some(bytes.as_chunks::<4>().0.iter().map(sample).collect())
    }
}

/// A recognizer loaded by sherpa-onnx's C library. Never let go: the process's
/// end is.
struct Recognizer {
    recognizer: c::Thing,
    stream: c::CreateStream,
    accept: c::StreamAccept,
    decode: c::Decode,
    result: c::GetResult,
    free_result: c::FreeResult,
    free_stream: c::Act,
}

impl Recognizer {
    fn load(library: &Library, known: &KnownRecognizer, voices: &Path) -> Result<Recognizer, String> {
        // Kept until the configuration has been read.
        let [encoder, decoder, tokens] = known.model_files(voices).map(|f| cstring(&f.to_string_lossy()));
        let (encoder, decoder, tokens) = (encoder?, decoder?, tokens?);
        // SAFETY: all its fields are numbers and pointers, for which zero is the
        // library's "not given".
        let mut config: c::RecognizerConfig = unsafe { std::mem::zeroed() };
        (config.sample_rate, config.feature_dim) = (RATE as i32, 80);
        config.model.tokens = tokens.as_ptr();
        config.model.num_threads = THREADS as i32;
        config.model.provider = c"cpu".as_ptr();
        config.model.moonshine.encoder = encoder.as_ptr();
        config.model.moonshine.merged_decoder = decoder.as_ptr();
        config.decoding_method = c"greedy_search".as_ptr();
        // SAFETY: the signatures are those of sherpa-onnx 1.13.8's c-api.h, the
        // release `install` fetches, as is the configuration's layout; `create`
        // copies what it needs from it, and null is checked.
        unsafe {
            use std::mem::transmute as of;
            let create =
                of::<*mut c_void, c::CreateRecognizer>(library.symbol(c"SherpaOnnxCreateOfflineRecognizer")?);
            let loaded = Recognizer {
                stream: of::<*mut c_void, c::CreateStream>(library.symbol(c"SherpaOnnxCreateOfflineStream")?),
                accept: of::<*mut c_void, c::StreamAccept>(
                    library.symbol(c"SherpaOnnxAcceptWaveformOffline")?,
                ),
                decode: of::<*mut c_void, c::Decode>(library.symbol(c"SherpaOnnxDecodeOfflineStream")?),
                result: of::<*mut c_void, c::GetResult>(library.symbol(c"SherpaOnnxGetOfflineStreamResult")?),
                free_result: of::<*mut c_void, c::FreeResult>(
                    library.symbol(c"SherpaOnnxDestroyOfflineRecognizerResult")?,
                ),
                free_stream: of::<*mut c_void, c::Act>(library.symbol(c"SherpaOnnxDestroyOfflineStream")?),
                recognizer: create(&config),
            };
            if loaded.recognizer.is_null() {
                return Err(format!("the speech library couldn't load {}", known.name));
            }
            Ok(loaded)
        }
    }

    /// What's said in `samples`.
    fn hear(&self, samples: &[f32]) -> Result<String, String> {
        let n = i32::try_from(samples.len()).map_err(|_| "the utterance is too long")?;
        // SAFETY: the recognizer is loaded; the stream and the result are checked
        // for null, the text copied, and each freed once.
        unsafe {
            let stream = (self.stream)(self.recognizer);
            if stream.is_null() {
                return Err("the speech library couldn't listen".into());
            }
            (self.accept)(stream, RATE as i32, samples.as_ptr(), n);
            (self.decode)(self.recognizer, stream);
            let result = (self.result)(stream);
            let text = match result.as_ref() {
                Some(r) if !r.text.is_null() => CStr::from_ptr(r.text).to_string_lossy().trim().to_string(),
                _ => String::new(),
            };
            if !result.is_null() {
                (self.free_result)(result);
            }
            (self.free_stream)(stream);
            Ok(text)
        }
    }
}

/// Silero VAD, loaded by sherpa-onnx's C library. Never let go either.
struct Vad {
    vad: *const c_void,
    accept: c::VadAccept,
    detected: c::Ask,
    empty: c::Ask,
    front: c::Front,
    pop: c::Act,
    flush: c::Act,
    free: c::FreeSegment,
}

impl Vad {
    fn load(library: &Library, model: &Path) -> Result<Vad, String> {
        let model: CString = cstring(&model.to_string_lossy())?;
        // SAFETY: as for the recognizer's.
        let mut config: c::VadConfig = unsafe { std::mem::zeroed() };
        config.silero = c::Silero {
            model: model.as_ptr(),
            threshold: 0.5,
            min_silence: PAUSE,
            min_speech: SHORTEST,
            window: WINDOW as i32,
            max_speech: LONGEST,
        };
        (config.sample_rate, config.num_threads) = (RATE as i32, 1);
        config.provider = c"cpu".as_ptr();
        // SAFETY: as for the recognizer's.
        unsafe {
            use std::mem::transmute as of;
            let create =
                of::<*mut c_void, c::CreateVad>(library.symbol(c"SherpaOnnxCreateVoiceActivityDetector")?);
            let loaded = Vad {
                accept: of::<*mut c_void, c::VadAccept>(
                    library.symbol(c"SherpaOnnxVoiceActivityDetectorAcceptWaveform")?,
                ),
                detected: of::<*mut c_void, c::Ask>(
                    library.symbol(c"SherpaOnnxVoiceActivityDetectorDetected")?,
                ),
                empty: of::<*mut c_void, c::Ask>(library.symbol(c"SherpaOnnxVoiceActivityDetectorEmpty")?),
                front: of::<*mut c_void, c::Front>(library.symbol(c"SherpaOnnxVoiceActivityDetectorFront")?),
                pop: of::<*mut c_void, c::Act>(library.symbol(c"SherpaOnnxVoiceActivityDetectorPop")?),
                flush: of::<*mut c_void, c::Act>(library.symbol(c"SherpaOnnxVoiceActivityDetectorFlush")?),
                free: of::<*mut c_void, c::FreeSegment>(library.symbol(c"SherpaOnnxDestroySpeechSegment")?),
                // Room for the longest utterance and the one after it.
                vad: create(&config, LONGEST * 3.0),
            };
            if loaded.vad.is_null() {
                return Err("the speech library couldn't load Silero VAD".into());
            }
            Ok(loaded)
        }
    }

    fn accept(&mut self, window: &[f32]) {
        // SAFETY: the VAD is loaded, and the samples are read within their length.
        unsafe { (self.accept)(self.vad, window.as_ptr(), window.len() as i32) }
    }

    /// Whether someone is speaking now.
    fn speaking(&self) -> bool {
        // SAFETY: the VAD is loaded.
        unsafe { (self.detected)(self.vad) != 0 }
    }

    /// The sound has ended: so has the utterance under way.
    fn flush(&mut self) {
        // SAFETY: the VAD is loaded.
        unsafe { (self.flush)(self.vad) }
    }

    /// The next utterance that has ended.
    fn next(&mut self) -> Option<Vec<f32>> {
        // SAFETY: the VAD is loaded; the segment is checked for null, copied
        // within the length it gives, and freed once.
        unsafe {
            if (self.empty)(self.vad) != 0 {
                return None;
            }
            let segment = (self.front)(self.vad);
            let samples = match segment.as_ref() {
                Some(s) if s.n > 0 && !s.samples.is_null() => {
                    std::slice::from_raw_parts(s.samples, s.n as usize).to_vec()
                }
                _ => Vec::new(),
            };
            if !segment.is_null() {
                (self.free)(segment);
            }
            (self.pop)(self.vad);
            Some(samples)
        }
    }
}

/// The parts of sherpa-onnx 1.13.8's `c-api.h` used here. What's left empty is
/// kept only for its size.
mod c {
    use super::{c_char, c_void};

    type Str = *const c_char;
    /// A recognizer, a stream or a VAD: only the library sees inside.
    pub type Thing = *const c_void;

    pub type CreateRecognizer = unsafe extern "C" fn(*const RecognizerConfig) -> Thing;
    pub type CreateVad = unsafe extern "C" fn(*const VadConfig, f32) -> Thing;
    pub type CreateStream = unsafe extern "C" fn(Thing) -> Thing;
    pub type StreamAccept = unsafe extern "C" fn(Thing, i32, *const f32, i32);
    pub type Decode = unsafe extern "C" fn(Thing, Thing);
    pub type GetResult = unsafe extern "C" fn(Thing) -> *const Heard;
    pub type FreeResult = unsafe extern "C" fn(*const Heard);
    pub type VadAccept = unsafe extern "C" fn(Thing, *const f32, i32);
    pub type Ask = unsafe extern "C" fn(Thing) -> i32;
    pub type Front = unsafe extern "C" fn(Thing) -> *const Segment;
    pub type FreeSegment = unsafe extern "C" fn(*const Segment);
    /// What only does something: pop, flush, or destroy.
    pub type Act = unsafe extern "C" fn(Thing);

    #[repr(C)]
    pub struct Moonshine {
        pub preprocessor: Str,
        pub encoder: Str,
        pub uncached_decoder: Str,
        pub cached_decoder: Str,
        pub merged_decoder: Str,
    }

    #[repr(C)]
    pub struct ModelConfig {
        /// Transducer, Paraformer, NeMo CTC, Whisper and TDNN models.
        pub others: [Str; 12],
        pub tokens: Str,
        pub num_threads: i32,
        pub debug: i32,
        pub provider: Str,
        /// The model type, modeling unit, BPE vocabulary, TeleSpeech and SenseVoice.
        pub more: [Str; 7],
        pub moonshine: Moonshine,
        /// FireRedAsr to Cohere Transcribe.
        pub rest: [Str; 36],
    }

    #[repr(C)]
    pub struct RecognizerConfig {
        pub sample_rate: i32,
        pub feature_dim: i32,
        pub model: ModelConfig,
        pub language_model: [Str; 2],
        pub decoding_method: Str,
        pub max_active_paths: i32,
        /// Hotwords, rules, the blank penalty and homophones.
        pub rest: [Str; 8],
    }

    /// The start of a recognizer's result: the library makes it, so the rest of
    /// it needn't be here.
    #[repr(C)]
    pub struct Heard {
        pub text: Str,
    }

    #[repr(C)]
    pub struct Silero {
        pub model: Str,
        pub threshold: f32,
        pub min_silence: f32,
        pub min_speech: f32,
        pub window: i32,
        pub max_speech: f32,
    }

    #[repr(C)]
    pub struct VadConfig {
        pub silero: Silero,
        pub sample_rate: i32,
        pub num_threads: i32,
        pub provider: Str,
        pub debug: i32,
        /// Another VAD's.
        pub ten: Silero,
    }

    #[repr(C)]
    pub struct Segment {
        pub start: i32,
        pub samples: *const f32,
        pub n: i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn the_c_layouts_are_the_headers() {
        // As a C compiler lays out c-api.h's structs on a 64-bit machine.
        assert_eq!(size_of::<c::RecognizerConfig>(), 608);
        assert_eq!(offset_of!(c::RecognizerConfig, model), 8);
        assert_eq!(offset_of!(c::RecognizerConfig, language_model), 512);
        assert_eq!(offset_of!(c::RecognizerConfig, decoding_method), 528);
        assert_eq!(offset_of!(c::RecognizerConfig, max_active_paths), 536);
        assert_eq!(size_of::<c::ModelConfig>(), 504);
        assert_eq!(offset_of!(c::ModelConfig, tokens), 96);
        assert_eq!(offset_of!(c::ModelConfig, num_threads), 104);
        assert_eq!(offset_of!(c::ModelConfig, provider), 112);
        assert_eq!(offset_of!(c::ModelConfig, moonshine), 176);
        assert_eq!(offset_of!(c::ModelConfig, rest), 216);
        assert_eq!(offset_of!(c::Moonshine, merged_decoder), 32);
        assert_eq!(size_of::<c::Silero>(), 32);
        assert_eq!(offset_of!(c::Silero, max_speech), 24);
        assert_eq!(size_of::<c::VadConfig>(), 88);
        assert_eq!(offset_of!(c::VadConfig, sample_rate), 32);
        assert_eq!(offset_of!(c::VadConfig, provider), 40);
        assert_eq!(offset_of!(c::VadConfig, ten), 56);
        assert_eq!(size_of::<c::Segment>(), 24);
    }

    #[test]
    fn reads_what_it_says_and_refuses_the_odd() {
        assert_eq!(said(r#"{"said":"ready"}"#), Some(Hearing::Ready));
        assert_eq!(said(r#"{"said":"speaking","speaking":true}"#), Some(Hearing::Speaking(true)));
        assert_eq!(
            said(r#"{"said":"heard","text":"hi","decode":0.5,"audio":2}"#),
            Some(Hearing::Heard { text: "hi".into(), decode: 0.5, audio: 2.0 })
        );
        for odd in ["", "loading", r#"{"said":"heard","text":"hi","decode":-1,"audio":2}"#] {
            assert_eq!(said(odd), None, "{odd}");
        }
    }

    #[test]
    fn samples_are_kept_whole_however_the_pipe_cuts_them() {
        let sound: Vec<f32> = (0..WINDOW).map(|i| i as f32 / WINDOW as f32).collect();
        let bytes: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut samples = Samples::default();
        samples.add(&bytes[..1_001]);
        assert_eq!(samples.window(), None);
        samples.add(&bytes[1_001..]);
        assert_eq!(samples.window(), Some(sound));
        samples.add(&f32::NAN.to_le_bytes().repeat(WINDOW));
        assert_eq!(samples.window(), Some(vec![0.0; WINDOW]));
    }

    #[test]
    fn a_minute_of_sound_is_kept_however_small_its_pieces() {
        let kept = Arc::new(Kept::default());
        let piece = [7; 640];
        for _ in 0..MOST_KEPT / piece.len() {
            kept.add(&piece);
        }
        // Full: the next waits until there's room.
        let more = std::thread::spawn({
            let kept = kept.clone();
            move || {
                kept.add(&[8; 4]);
                kept.end();
            }
        });
        std::thread::sleep(Duration::from_millis(20));
        assert!(!more.is_finished());
        assert_eq!(kept.take().map(|s| s.len()), Some(MOST_KEPT));
        assert_eq!(kept.take(), Some(vec![8; 4]));
        assert_eq!(kept.take(), None);
        more.join().unwrap();
    }

    /// A pretend listener: a shell script in `dir`.
    fn pretend(name: &str, script: &str) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("speechd-hearing-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("hear");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, program)
    }

    fn run(
        dir: &Path,
        program: &Path,
        sound: OwnedFd,
        stop: &AtomicBool,
    ) -> (Result<(), Failed>, Vec<Hearing>) {
        let mut heard = Vec::new();
        let known = crate::listen::find("moonshine-v2-tiny").unwrap();
        let vad = dir.join("vad");
        let start = Start { program, voices: dir, vad: &vad, sandboxed: false };
        let done = follow(&start, known, sound, stop, &mut |h| heard.push(h));
        (done, heard)
    }

    #[test]
    fn tells_what_was_heard_until_the_sound_closes() {
        let (dir, program) = pretend(
            "until",
            r#"[ -s "$4" ] || exit 4
echo '{"said":"ready"}'
echo "{\"said\":\"heard\",\"text\":\"$(cat)\",\"decode\":0.5,\"audio\":2}""#,
        );
        let (read, mut write) = std::io::pipe().unwrap();
        write.write_all(b"hello").unwrap();
        drop(write);
        let (done, heard) = run(&dir, &program, read.into(), &AtomicBool::new(false));
        assert_eq!(done, Ok(()));
        assert_eq!(heard, [Hearing::Ready, Hearing::Heard { text: "hello".into(), decode: 0.5, audio: 2.0 }]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failure_says_its_last_words_and_a_stop_ends_it() {
        let (dir, program) = pretend("fails", "echo 'no such model' >&2\nexit 3");
        let (read, _write) = std::io::pipe().unwrap();
        match run(&dir, &program, read.into(), &AtomicBool::new(false)).0 {
            Err(Failed::Runtime(why)) => assert!(why.contains("no such model"), "{why}"),
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir_all(&dir).unwrap();

        let (dir, program) = pretend("stops", "exec sleep 30");
        let (read, _write) = std::io::pipe().unwrap();
        let started = Instant::now();
        assert_eq!(run(&dir, &program, read.into(), &AtomicBool::new(true)).0, Err(Failed::Stopped));
        assert!(started.elapsed() < Duration::from_secs(5));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
