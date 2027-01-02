//! The speech engine: a process that keeps a voice's model loaded.
//!
//! Loading a voice takes seconds on a Pi 4 (more than making a sentence does), so
//! speechd doesn't start a program for every utterance. It runs itself again as
//! `speechd --engine VOICE VOICES` ([`serve_if_asked`]), which opens sherpa-onnx's
//! C library from the voices directory (or, for the voice built in, [`Heart`]), loads the voice once, and then makes
//! speech for each line of text it reads, until its input closes. speechd's end
//! of it is [`Engine`].
//!
//! The engine runs sandboxed ([`Engine::start`]): it may read the system's
//! libraries and the voices directory, and write nowhere; the speech comes back
//! on its output, and speechd writes the WAV. A crash in the library is the end
//! of the engine, not of speechd, which starts another.
//!
//! For each line it answers a line of JSON, a [`Reply`], then `samples` 16-bit
//! little-endian mono samples.

use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::hearing;
use crate::heart::{self, Heart};
use crate::synth::{Failed, MAX_WAV, RUNTIME_MEMORY, RUNTIME_TIME, RUNTIME_USER, last_lines, spawn};
use crate::voices::{self, Known, Model, NICE, THREADS};

/// The argument that makes speechd the engine.
const FLAG: &str = "--engine";
/// The most of the engine's errors kept, the newest.
const MAX_LOG: usize = 16 * 1024;

/// What the engine says before an utterance's samples.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Reply {
    /// Samples per second.
    rate: u32,
    /// How many samples follow.
    samples: u64,
    /// Seconds it took to make them.
    generate: f64,
}

impl Reply {
    fn parse(line: &str) -> Option<Reply> {
        let v: Value = serde_json::from_str(line).ok()?;
        let reply = Reply {
            rate: u32::try_from(v["rate"].as_u64()?).ok()?,
            samples: v["samples"].as_u64()?,
            generate: v["generate"].as_f64()?,
        };
        // The engine runs a library on whatever text it's given: hold what it
        // says to what speech can be.
        let sane = (8_000..=48_000).contains(&reply.rate)
            && reply.samples.checked_mul(2).is_some_and(|b| b <= MAX_WAV)
            && reply.generate.is_finite()
            && reply.generate >= 0.0;
        sane.then_some(reply)
    }
}

/// Speech the engine made.
#[derive(Debug, PartialEq)]
pub struct Speech {
    /// Samples per second.
    pub rate: u32,
    /// 16-bit little-endian mono samples.
    pub pcm: Vec<u8>,
    /// Seconds it took to make, the model already loaded.
    pub generate: f64,
}

/// An engine running, with one voice loaded (or loading). Dropping it ends it.
pub struct Engine {
    voice: &'static str,
    child: Child,
    input: ChildStdin,
    made: Receiver<Result<Speech, String>>,
    errors: Arc<Mutex<VecDeque<u8>>>,
    /// When it last finished an utterance (or started).
    pub used: Instant,
}

impl Engine {
    /// Start `program` as the engine for `voice` in `voices`. It answers once the
    /// voice is loaded, so the first [`Engine::say`] takes that much longer.
    pub fn start(program: &Path, voice: &Known, voices: &Path, sandboxed: bool) -> Result<Engine, Failed> {
        let mut cmd = Command::new(program);
        cmd.arg(FLAG).arg(voice.id).arg(voices);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if sandboxed {
            use sandbox::{Limit, Sandbox, Spec};
            let limits = vec![
                (
                    Limit::Memory,
                    if voice.model == Model::Heart { heart::ADDRESS_SPACE } else { RUNTIME_MEMORY },
                ),
                (Limit::FileSize, 0),
                (Limit::OpenFiles, 64),
                (Limit::CoreSize, 0),
            ];
            let mut spec = Spec::for_helper(program, RUNTIME_USER, limits);
            // One built in needs none of them, and they may not be there.
            if voice.model != Model::Heart {
                spec.read_exec.push(voices.to_path_buf());
            }
            let sb =
                Sandbox::prepare(&spec).map_err(|e| Failed::Runtime(format!("can't sandbox it: {e}")))?;
            use std::os::unix::process::CommandExt;
            // SAFETY: enter only makes system calls, between fork and exec.
            unsafe { cmd.pre_exec(move || sb.enter()) };
        }
        let mut child = spawn(&mut cmd)
            .map_err(|e| Failed::Runtime(format!("can't start {}: {e}", program.display())))?;
        let input = child.stdin.take().expect("piped");
        let output = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        // Both threads end when the engine does, and its pipes close.
        let (tx, made) = channel();
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            while let Some(speech) = read_speech(&mut output) {
                let bad = speech.is_err();
                if tx.send(speech).is_err() || bad {
                    break;
                }
            }
        });
        let errors = Arc::new(Mutex::new(VecDeque::new()));
        let log = errors.clone();
        std::thread::spawn(move || {
            let mut buf = [0; 1024];
            while let Ok(n @ 1..) = err.read(&mut buf) {
                let mut log = log.lock().unwrap();
                log.extend(&buf[..n]);
                let over = log.len().saturating_sub(MAX_LOG);
                log.drain(..over);
            }
        });
        Ok(Engine { voice: voice.id, child, input, made, errors, used: Instant::now() })
    }

    /// The id of the voice it speaks with.
    pub fn voice(&self) -> &'static str {
        self.voice
    }

    /// Whether it has ended by itself (or been ended).
    pub fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Make `text` (one line), giving up as soon as `stop` is set, or after
    /// [`RUNTIME_TIME`]. After an error the engine is of no more use: it may be
    /// in the middle of an utterance.
    pub fn say(&mut self, text: &str, stop: &AtomicBool) -> Result<Speech, Failed> {
        let started = Instant::now();
        // A failed write is a dead engine, which the receive below reports.
        let _ = writeln!(self.input, "{text}").and_then(|()| self.input.flush());
        loop {
            match self.made.recv_timeout(Duration::from_millis(10)) {
                Ok(Ok(speech)) => {
                    self.used = Instant::now();
                    return Ok(speech);
                }
                Ok(Err(why)) => return Err(Failed::Runtime(why)),
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = self.child.kill();
                    let status = self.child.wait().map(|s| s.to_string()).unwrap_or_default();
                    // Its last words may still be on their way from the pipe.
                    std::thread::sleep(Duration::from_millis(50));
                    let log: Vec<u8> = self.errors.lock().unwrap().iter().copied().collect();
                    let words = last_lines(&String::from_utf8_lossy(&log), 3);
                    return Err(Failed::Runtime(format!("the speech engine ended ({status}): {words}")));
                }
                Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Relaxed) => {
                    return Err(Failed::Stopped);
                }
                Err(RecvTimeoutError::Timeout) if started.elapsed() > RUNTIME_TIME => {
                    return Err(Failed::Runtime(format!("it took over {} s", RUNTIME_TIME.as_secs())));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The next utterance from an engine's output: none once it has closed.
fn read_speech(r: &mut impl BufRead) -> Option<Result<Speech, String>> {
    let mut line = String::new();
    match r.take(1024).read_line(&mut line) {
        Ok(0) | Err(_) => return None,
        Ok(_) => {}
    }
    let Some(reply) = Reply::parse(&line) else {
        return Some(Err("the speech engine said something odd".into()));
    };
    let mut pcm = vec![0; reply.samples as usize * 2];
    r.read_exact(&mut pcm).ok()?;
    Some(Ok(Speech { rate: reply.rate, pcm, generate: reply.generate }))
}

/// If this process was started as the engine, or to hear speech ([`hearing`]), be
/// that, and never return. A program
/// that makes speech with a [`crate::synth::Runtime`] calls this first in `main`.
pub fn serve_if_asked() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let Some(flag) = args.first().filter(|a| *a == FLAG || *a == hearing::FLAG) else { return };
    let done = match &args[1..] {
        [voice, dir] if flag == FLAG => serve(&voice.to_string_lossy(), Path::new(dir)),
        [recognizer, dir, vad] if flag == hearing::FLAG => {
            hearing::serve(&recognizer.to_string_lossy(), Path::new(dir), Path::new(vad))
        }
        _ => {
            eprintln!("usage: speechd {FLAG} VOICE VOICES | {} RECOGNIZER VOICES VAD", hearing::FLAG);
            std::process::exit(2);
        }
    };
    match done {
        Ok(()) => std::process::exit(0),
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    }
}

/// This process's output, kept for what it says alone: whatever the library
/// prints goes with the errors from here on.
pub(crate) fn output_aside() -> Result<std::fs::File, String> {
    // SAFETY: dup and dup2 on this process's own standard descriptors, and the
    // new one is owned by nothing else.
    unsafe {
        use std::os::fd::FromRawFd;
        let out = libc::dup(1);
        if out < 0 || libc::dup2(2, 1) < 0 {
            return Err(format!("can't set the output aside: {}", std::io::Error::last_os_error()));
        }
        Ok(std::fs::File::from_raw_fd(out))
    }
}

/// Run at [`NICE`]. Called before a model is loaded: the library's threads start
/// then, and take it on.
pub(crate) fn stand_back() {
    // SAFETY: setpriority(2) on this process takes only numbers.
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE) } < 0 {
        eprintln!("can't stand back for other programs: {}", std::io::Error::last_os_error());
    }
}

/// Load `voice` and answer each line of the input.
fn serve(voice: &str, dir: &Path) -> Result<(), String> {
    let voice = voices::find(voice).ok_or_else(|| format!("no voice {voice:?}"))?;
    let mut out = output_aside()?;
    stand_back();
    let mut speaker = if voice.model == Model::Heart {
        Speaker::Heart(Heart::load()?)
    } else {
        Speaker::Sherpa(Tts::load(voice, dir)?)
    };
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let started = Instant::now();
        let (rate, pcm) = speaker.generate(&line)?;
        let generate = started.elapsed().as_secs_f64();
        let reply = json!({ "rate": rate, "samples": pcm.len() / 2, "generate": generate });
        let sent = writeln!(out, "{reply}").and_then(|()| out.write_all(&pcm));
        sent.map_err(|e| format!("can't hand over the speech: {e}"))?;
    }
    Ok(())
}

/// A voice loaded.
enum Speaker {
    Sherpa(Tts),
    Heart(Heart),
}

impl Speaker {
    /// Say `text`: the samples per second, and the 16-bit samples.
    fn generate(&mut self, text: &str) -> Result<(u32, Vec<u8>), String> {
        match self {
            Speaker::Sherpa(tts) => tts.generate(text),
            Speaker::Heart(heart) => Ok((heart::RATE, pcm16(&heart.generate(text)?))),
        }
    }
}

/// sherpa-onnx's C library, open. Never closed: the process's end is.
pub(crate) struct Library(*mut c_void);

impl Library {
    /// Open the one in `dir`, the voices directory.
    pub(crate) fn open(dir: &Path) -> Result<Library, String> {
        let library = cstring(&dir.join(voices::LIBRARY).to_string_lossy())?;
        // SAFETY: the path is a NUL-terminated string; a null handle is checked.
        let handle = unsafe { libc::dlopen(library.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return Err(format!("can't open the speech library: {}", dl_error()));
        }
        Ok(Library(handle))
    }

    /// Where its function `name` is: never null.
    pub(crate) fn symbol(&self, name: &CStr) -> Result<*mut c_void, String> {
        // SAFETY: the handle is open, and the name NUL-terminated.
        let s = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        if s.is_null() { Err(format!("the speech library has no {name:?}")) } else { Ok(s) }
    }
}

/// A voice loaded by sherpa-onnx's C library.
struct Tts {
    tts: *const c_void,
    generate: unsafe extern "C" fn(*const c_void, *const c_char, i32, f32) -> *const c::GeneratedAudio,
    free: unsafe extern "C" fn(*const c::GeneratedAudio),
}

impl Tts {
    /// Open the library in `dir` and load `voice`. Neither is ever let go: the
    /// engine's end is.
    fn load(voice: &Known, dir: &Path) -> Result<Tts, String> {
        let library = Library::open(dir)?;
        // The strings the configuration points into, kept until it's been read.
        let files: Vec<CString> =
            voice.model_files(dir).iter().map(|f| cstring(&f.to_string_lossy())).collect::<Result<_, _>>()?;
        let provider = c"cpu";
        // SAFETY: all its fields are numbers and pointers, for which zero is the
        // library's "not given".
        let mut config: c::TtsConfig = unsafe { std::mem::zeroed() };
        config.model.num_threads = THREADS as c_int;
        config.model.provider = provider.as_ptr();
        config.max_num_sentences = 1;
        let file = |i: usize| files[i].as_ptr();
        match voice.model {
            Model::Vits { .. } => {
                let v = &mut config.model.vits;
                (v.tokens, v.data_dir, v.model) = (file(0), file(1), file(2));
                // sherpa-onnx's own defaults, as its program has them.
                (v.noise_scale, v.noise_scale_w, v.length_scale) = (0.667, 0.8, 1.0);
            }
            Model::Kitten { .. } => {
                let k = &mut config.model.kitten;
                (k.tokens, k.data_dir, k.model, k.voices) = (file(0), file(1), file(2), file(3));
                k.length_scale = 1.0;
            }
            Model::Heart => return Err("Heart isn't one of the speech library's voices".into()),
        }
        // SAFETY: the signatures are those of sherpa-onnx 1.13.8's c-api.h, the
        // release `install` fetches, as is the configuration's layout; `create`
        // copies what it needs from it, and null is checked.
        unsafe {
            let create: unsafe extern "C" fn(*const c::TtsConfig) -> *const c_void =
                std::mem::transmute(library.symbol(c"SherpaOnnxCreateOfflineTts")?);
            let generate = std::mem::transmute::<
                *mut c_void,
                unsafe extern "C" fn(*const c_void, *const c_char, i32, f32) -> *const c::GeneratedAudio,
            >(library.symbol(c"SherpaOnnxOfflineTtsGenerate")?);
            let free = std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*const c::GeneratedAudio)>(
                library.symbol(c"SherpaOnnxDestroyOfflineTtsGeneratedAudio")?,
            );
            let tts = create(&config);
            if tts.is_null() {
                return Err(format!("the speech library couldn't load {}", voice.name));
            }
            Ok(Tts { tts, generate, free })
        }
    }

    /// Say `text`: the samples per second, and the 16-bit samples.
    fn generate(&self, text: &str) -> Result<(u32, Vec<u8>), String> {
        let text = cstring(text)?;
        // SAFETY: `tts` is loaded, the text NUL-terminated; the audio is checked
        // for null, read within the length it gives, and freed once.
        unsafe {
            let audio = (self.generate)(self.tts, text.as_ptr(), 0, 1.0);
            let Some(a) = audio.as_ref() else { return Err("the speech library made nothing".into()) };
            let samples: &[f32] = match usize::try_from(a.n) {
                Ok(n @ 1..) if !a.samples.is_null() => std::slice::from_raw_parts(a.samples, n),
                _ => &[],
            };
            let pcm = pcm16(samples);
            let rate = u32::try_from(a.sample_rate).unwrap_or(0);
            (self.free)(audio);
            Ok((rate, pcm))
        }
    }
}

/// Samples from -1 to 1 as 16-bit little-endian ones.
fn pcm16(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes()).collect()
}

pub(crate) fn cstring(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| "a NUL character can't be in it".into())
}

/// Why the last `dlopen` failed.
fn dl_error() -> String {
    // SAFETY: dlerror gives null or a NUL-terminated string, copied at once.
    unsafe {
        let e = libc::dlerror();
        if e.is_null() { "unknown".into() } else { CStr::from_ptr(e).to_string_lossy().into_owned() }
    }
}

/// The parts of sherpa-onnx 1.13.8's `c-api.h` the engine uses. The
/// configuration is passed whole, so every model's part is here, in order, though
/// only two are filled in.
mod c {
    use std::ffi::{c_char, c_int};

    type Str = *const c_char;

    #[repr(C)]
    pub struct Vits {
        pub model: Str,
        pub lexicon: Str,
        pub tokens: Str,
        pub data_dir: Str,
        pub noise_scale: f32,
        pub noise_scale_w: f32,
        pub length_scale: f32,
        pub dict_dir: Str,
    }

    #[repr(C)]
    pub struct Matcha {
        pub acoustic_model: Str,
        pub vocoder: Str,
        pub lexicon: Str,
        pub tokens: Str,
        pub data_dir: Str,
        pub noise_scale: f32,
        pub length_scale: f32,
        pub dict_dir: Str,
    }

    #[repr(C)]
    pub struct Kokoro {
        pub model: Str,
        pub voices: Str,
        pub tokens: Str,
        pub data_dir: Str,
        pub length_scale: f32,
        pub dict_dir: Str,
        pub lexicon: Str,
        pub lang: Str,
    }

    #[repr(C)]
    pub struct Kitten {
        pub model: Str,
        pub voices: Str,
        pub tokens: Str,
        pub data_dir: Str,
        pub length_scale: f32,
    }

    #[repr(C)]
    pub struct Zipvoice {
        pub tokens: Str,
        pub encoder: Str,
        pub decoder: Str,
        pub vocoder: Str,
        pub data_dir: Str,
        pub lexicon: Str,
        pub feat_scale: f32,
        pub t_shift: f32,
        pub target_rms: f32,
        pub guidance_scale: f32,
    }

    #[repr(C)]
    pub struct Pocket {
        pub lm_flow: Str,
        pub lm_main: Str,
        pub encoder: Str,
        pub decoder: Str,
        pub text_conditioner: Str,
        pub vocab_json: Str,
        pub token_scores_json: Str,
        pub voice_embedding_cache_capacity: i32,
    }

    #[repr(C)]
    pub struct Supertonic {
        pub duration_predictor: Str,
        pub text_encoder: Str,
        pub vector_estimator: Str,
        pub vocoder: Str,
        pub tts_json: Str,
        pub unicode_indexer: Str,
        pub voice_style: Str,
    }

    #[repr(C)]
    pub struct ModelConfig {
        pub vits: Vits,
        pub num_threads: c_int,
        pub debug: c_int,
        pub provider: Str,
        pub matcha: Matcha,
        pub kokoro: Kokoro,
        pub kitten: Kitten,
        pub zipvoice: Zipvoice,
        pub pocket: Pocket,
        pub supertonic: Supertonic,
    }

    #[repr(C)]
    pub struct TtsConfig {
        pub model: ModelConfig,
        pub rule_fsts: Str,
        pub max_num_sentences: i32,
        pub rule_fars: Str,
        pub silence_scale: f32,
    }

    #[repr(C)]
    pub struct GeneratedAudio {
        pub samples: *const f32,
        pub n: i32,
        pub sample_rate: i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::stop_flag;
    use std::mem::{offset_of, size_of};
    use std::path::PathBuf;

    #[test]
    fn the_c_layouts_are_the_headers() {
        // As a C compiler lays out c-api.h's structs on a 64-bit machine.
        assert_eq!(size_of::<c::TtsConfig>(), 448);
        assert_eq!(offset_of!(c::TtsConfig, rule_fsts), 416);
        assert_eq!(offset_of!(c::TtsConfig, max_num_sentences), 424);
        assert_eq!(offset_of!(c::TtsConfig, rule_fars), 432);
        assert_eq!(offset_of!(c::TtsConfig, silence_scale), 440);
        assert_eq!(offset_of!(c::ModelConfig, num_threads), 56);
        assert_eq!(offset_of!(c::ModelConfig, provider), 64);
        assert_eq!(offset_of!(c::ModelConfig, matcha), 72);
        assert_eq!(offset_of!(c::ModelConfig, kokoro), 128);
        assert_eq!(offset_of!(c::ModelConfig, kitten), 192);
        assert_eq!(offset_of!(c::ModelConfig, zipvoice), 232);
        assert_eq!(offset_of!(c::ModelConfig, pocket), 296);
        assert_eq!(offset_of!(c::ModelConfig, supertonic), 360);
        assert_eq!(offset_of!(c::Vits, length_scale), 40);
        assert_eq!(offset_of!(c::Kitten, length_scale), 32);
        assert_eq!(offset_of!(c::GeneratedAudio, sample_rate), 12);
    }

    /// A pretend engine: a shell script in `dir`.
    fn pretend(name: &str, script: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("speechd-engine-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("engine");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, program)
    }

    fn start(dir: &Path, program: &Path) -> Engine {
        Engine::start(program, voices::find("kitten-nano").unwrap(), dir, false).unwrap()
    }

    #[test]
    fn one_engine_says_line_after_line() {
        let (dir, program) = pretend(
            "lines",
            r#"n=0
while read -r line; do
  n=$((n + 1))
  printf '{"rate":8000,"samples":2,"generate":0.5}\n%s' "$n$line"
done"#,
        );
        let mut e = start(&dir, &program);
        assert_eq!(e.voice(), "kitten-nano");
        let stop = stop_flag();
        let first = e.say("abc", &stop).unwrap();
        assert_eq!(first, Speech { rate: 8_000, pcm: b"1abc".to_vec(), generate: 0.5 });
        assert_eq!(e.say("xyz", &stop).unwrap().pcm, b"2xyz", "the same process");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_engine_that_ends_says_its_last_words() {
        let (dir, program) = pretend("ends", "echo 'no such model' >&2\nexit 3");
        match start(&dir, &program).say("hi", &stop_flag()) {
            Err(Failed::Runtime(why)) => assert!(why.contains("no such model"), "{why}"),
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stop_gives_up_at_once() {
        let (dir, program) = pretend("stop", "exec sleep 30");
        let stop = stop_flag();
        stop.store(true, Ordering::Relaxed);
        let started = Instant::now();
        let mut e = start(&dir, &program);
        assert_eq!(e.say("hi", &stop).unwrap_err(), Failed::Stopped);
        drop(e);
        assert!(started.elapsed() < Duration::from_secs(5), "dropping it ends it");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_what_speech_cant_be() {
        assert!(Reply::parse(r#"{"rate":22050,"samples":100,"generate":0.1}"#).is_some());
        for odd in [
            "",
            "loading",
            r#"{"rate":22050}"#,
            r#"{"rate":1,"samples":100,"generate":0.1}"#,
            r#"{"rate":22050,"samples":99999999999,"generate":0.1}"#,
            r#"{"rate":22050,"samples":-1,"generate":0.1}"#,
            r#"{"rate":22050,"samples":1,"generate":-0.1}"#,
        ] {
            assert_eq!(Reply::parse(odd), None, "{odd}");
        }
    }

    #[test]
    fn samples_are_clamped_to_16_bits() {
        let pcm = pcm16(&[0.0, 1.0, -1.0, 7.0]);
        let back: Vec<i16> = pcm.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(back, [0, 32_767, -32_767, 32_767]);
    }
}
