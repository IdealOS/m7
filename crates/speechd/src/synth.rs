//! Making speech, and running sherpa-onnx. [`Runtime`] has both halves: it makes
//! speech with an [`Engine`] it keeps running, so a voice's model is loaded once,
//! and [`Runtime::run`] runs one of sherpa-onnx's programs, sandboxed, in a
//! directory of its own (which `listen` hears speech with, in [`crate::listen`]).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::engine::{Engine, Speech};
use crate::voices::{self, Known};

/// The Unix user the runtime runs as, when speechd runs as root.
pub const RUNTIME_USER: u32 = 61_012;
/// Its address space. onnxruntime reserves far more than it touches (a Pi 4
/// run peaks at about 200 MB resident).
pub const RUNTIME_MEMORY: u64 = 3 * 1024 * 1024 * 1024;
/// The largest WAV made: over ten minutes of speech.
pub const MAX_WAV: u64 = 32 * 1024 * 1024;
/// How long one utterance may take to make.
pub const RUNTIME_TIME: Duration = Duration::from_secs(120);
/// The most of the runtime's output kept, to read its timings and errors from.
const MAX_LOG: u64 = 64 * 1024;

/// Speech made: the WAV and how long it took.
#[derive(Debug)]
pub struct Made {
    pub wav: std::fs::File,
    /// Seconds from asking for it to having it, loading the voice included if it
    /// wasn't loaded already.
    pub total: f64,
    /// Seconds making the speech, as the engine says.
    pub generate: f64,
    /// Seconds of speech.
    pub audio: f64,
}

/// Why no speech was made.
#[derive(Debug, PartialEq)]
pub enum Failed {
    /// `stop` was set.
    Stopped,
    /// The runtime failed, and why in words.
    Runtime(String),
}

/// Makes speech. A trait so tests can make it without the runtime.
pub trait Synth: Send + Sync {
    /// Say `text` in `voice`, giving up as soon as `stop` is set.
    fn make(&self, voice: &Known, text: &str, stop: &AtomicBool) -> Result<Made, Failed>;

    /// Let go of a voice kept loaded, if none has been used for `idle`.
    fn rest(&self, _idle: Duration) {}
}

/// The sherpa-onnx runtime in the voices directory.
pub struct Runtime {
    voices: PathBuf,
    /// Where each run's directory, and the WAVs made, go.
    scratch: PathBuf,
    sandboxed: bool,
    /// The program that is the engine when asked: this one.
    program: PathBuf,
    /// The engine running, with the voice last used. Held while it makes
    /// speech, so one utterance at a time is made.
    engine: Mutex<Option<Engine>>,
}

impl Runtime {
    /// The runtime in `voices`. This program must call
    /// [`crate::engine::serve_if_asked`] first in its `main`.
    pub fn new(voices: PathBuf, scratch: PathBuf, sandboxed: bool) -> Runtime {
        let program = std::env::current_exe().unwrap_or_else(|_| "speechd".into());
        Runtime::running(&program, voices, scratch, sandboxed)
    }

    /// The same, with `program` as its engine: speechd itself (for tests).
    pub fn running(program: &Path, voices: PathBuf, scratch: PathBuf, sandboxed: bool) -> Runtime {
        Runtime { voices, scratch, sandboxed, program: program.into(), engine: Mutex::new(None) }
    }

    /// Where the voices are.
    pub fn voices(&self) -> &Path {
        &self.voices
    }

    /// The program to run as a helper: this one.
    pub(crate) fn program(&self) -> &Path {
        &self.program
    }

    /// Whether what it runs is sandboxed.
    pub(crate) fn sandboxed(&self) -> bool {
        self.sandboxed
    }

    /// Where each run's directory goes.
    pub fn scratch(&self) -> &Path {
        &self.scratch
    }

    /// Say `text` with the engine running, if it has `voice` loaded, else with a
    /// new one. One that was running and turns out to have died is replaced.
    fn say(&self, voice: &Known, text: &str, stop: &AtomicBool) -> Result<Speech, Failed> {
        let mut kept = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut engine) = kept.take().filter(|e| e.voice() == voice.id) {
            match engine.say(text, stop) {
                Ok(speech) => {
                    *kept = Some(engine);
                    return Ok(speech);
                }
                Err(Failed::Runtime(why)) if engine.ended() => {
                    log::warn!("speechd: starting another engine: {why}");
                }
                Err(e) => return Err(e),
            }
        }
        if stop.load(Ordering::Relaxed) {
            return Err(Failed::Stopped);
        }
        let mut engine = Engine::start(&self.program, voice, &self.voices, self.sandboxed)?;
        let speech = engine.say(text, stop)?;
        *kept = Some(engine);
        Ok(speech)
    }
}

impl Synth for Runtime {
    fn make(&self, voice: &Known, text: &str, stop: &AtomicBool) -> Result<Made, Failed> {
        let started = Instant::now();
        let speech = self.say(voice, &voices::one_line(text), stop)?;
        let audio = speech.pcm.len() as f64 / 2.0 / f64::from(speech.rate);
        let wav = unnamed(&self.scratch, &wav(speech.rate, &speech.pcm))
            .map_err(|e| Failed::Runtime(format!("can't write the speech: {e}")))?;
        Ok(Made { wav, total: started.elapsed().as_secs_f64(), generate: speech.generate, audio })
    }

    fn rest(&self, idle: Duration) {
        // Locked while it's making speech: not idle.
        if let Ok(mut kept) = self.engine.try_lock()
            && kept.as_ref().is_some_and(|e| e.used.elapsed() >= idle)
        {
            *kept = None;
            log::info!("speechd: let go of the voice");
        }
    }
}

/// A file holding `bytes`, read from its start, with no name left in `dir`.
fn unnamed(dir: &Path, bytes: &[u8]) -> std::io::Result<std::fs::File> {
    use std::io::{Seek, Write};
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("speech-{}.wav", COUNT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_file(&path);
    let mut file = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(&path)?;
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file)
}

/// What a run of a runtime printed, and how long it took.
#[derive(Debug)]
pub struct Ran {
    /// Its standard output.
    pub out: String,
    /// Its standard error.
    pub err: String,
    /// Seconds from starting it to its end.
    pub total: f64,
}

/// Empty `dir` of what an earlier run left (a stopped one's half-written
/// file), and make it.
pub fn fresh_dir(dir: &Path) -> Result<(), Failed> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| Failed::Runtime(format!("can't make {}: {e}", dir.display())))
}

impl Runtime {
    /// Run `program` with `args` in `dir`, sandboxed if [`Runtime::sandboxed`]:
    /// it may read the voices directory and write only `dir`. Gives up as soon
    /// as `stop` is set, or after [`RUNTIME_TIME`].
    pub fn run(&self, program: &Path, args: &[String], dir: &Path, stop: &AtomicBool) -> Result<Ran, Failed> {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if self.sandboxed {
            use sandbox::{Limit, SYSTEM_PATHS, Sandbox, Spec};
            let mut read_exec: Vec<PathBuf> = SYSTEM_PATHS.iter().map(PathBuf::from).collect();
            read_exec.push(self.voices.clone());
            let spec = Spec {
                network: false,
                runtime_dir: Some(dir.to_path_buf()),
                read_exec,
                user: Some(RUNTIME_USER),
                limits: vec![
                    (Limit::Memory, RUNTIME_MEMORY),
                    (Limit::FileSize, MAX_WAV),
                    (Limit::OpenFiles, 64),
                    (Limit::CoreSize, 0),
                ],
                connect_ports: Vec::new(),
            };
            let sb =
                Sandbox::prepare(&spec).map_err(|e| Failed::Runtime(format!("can't sandbox it: {e}")))?;
            use std::os::unix::process::CommandExt;
            // SAFETY: enter only makes system calls, between fork and exec.
            unsafe { cmd.pre_exec(move || sb.enter()) };
        }
        let started = Instant::now();
        let mut child = spawn(&mut cmd)
            .map_err(|e| Failed::Runtime(format!("can't start {}: {e}", program.display())))?;
        // It prints its timings on one stream and its errors on the other: keep both.
        let mut out = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        let out = std::thread::spawn(move || read_some(&mut out));
        let err = std::thread::spawn(move || read_some(&mut err));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if stop.load(Ordering::Relaxed) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Failed::Stopped);
                }
                Ok(None) if started.elapsed() > RUNTIME_TIME => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Failed::Runtime(format!("it took over {} s", RUNTIME_TIME.as_secs())));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => return Err(Failed::Runtime(e.to_string())),
            }
        };
        let total = started.elapsed().as_secs_f64();
        let ran = Ran { out: out.join().unwrap_or_default(), err: err.join().unwrap_or_default(), total };
        if !status.success() {
            let log = format!("{}\n{}", ran.out, ran.err);
            return Err(Failed::Runtime(format!("the runtime failed ({status}): {}", last_lines(&log, 3))));
        }
        Ok(ran)
    }
}

fn read_some(r: &mut impl Read) -> String {
    let mut buf = Vec::new();
    let _ = r.take(MAX_LOG).read_to_end(&mut buf);
    // Drain the rest, so the runtime never blocks on a full pipe.
    let _ = std::io::copy(r, &mut std::io::sink());
    String::from_utf8_lossy(&buf).into_owned()
}

/// The last `n` lines of `log` that say something, on one line.
pub fn last_lines(log: &str, n: usize) -> String {
    let lines: Vec<&str> = log.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let text = lines[lines.len().saturating_sub(n)..].join(" / ");
    let mut cut: String = text.chars().take(300).collect();
    if cut.len() < text.len() {
        cut.push('…');
    }
    cut
}

/// A [`Synth`] that hands back a WAV file after a pause, saying it took
/// `generate` seconds (and `total` with loading) to make `audio` seconds of
/// speech: for tests, app screenshots, and running speechd where there's no
/// runtime (`speechd --fake WAV`).
pub struct Fake {
    pub wav: PathBuf,
    pub delay: Duration,
    pub total: f64,
    pub generate: f64,
    pub audio: f64,
}

impl Fake {
    /// Hands back `wav` after `delay`, saying it took that long to make a second.
    pub fn new(wav: PathBuf, delay: Duration) -> Fake {
        let secs = delay.as_secs_f64();
        Fake { wav, delay, total: secs, generate: secs, audio: 1.0 }
    }
}

impl Synth for Fake {
    fn make(&self, _voice: &Known, _text: &str, stop: &AtomicBool) -> Result<Made, Failed> {
        let until = Instant::now() + self.delay;
        while Instant::now() < until {
            if stop.load(Ordering::Relaxed) {
                return Err(Failed::Stopped);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let wav = std::fs::File::open(&self.wav).map_err(|e| Failed::Runtime(e.to_string()))?;
        Ok(Made { wav, total: self.total, generate: self.generate, audio: self.audio })
    }
}

/// Write `secs` of silence at `rate` Hz to `path`, as a 16-bit mono WAV: what
/// a [`Fake`] hands back where there's nothing to say it with.
pub fn write_silence(path: &Path, rate: u32, secs: f64) -> std::io::Result<()> {
    std::fs::write(path, wav(rate, &vec![0; (rate as f64 * secs) as usize * 2]))
}

/// 16-bit little-endian mono samples at `rate` Hz, as a WAV file.
fn wav(rate: u32, pcm: &[u8]) -> Vec<u8> {
    let data = pcm.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

/// A stop flag to share with the thread making the speech.
pub fn stop_flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// Whether `path` is a file the runtime could run.
pub fn runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Starts `cmd`, trying again for a moment while its program is "Text file
/// busy" (ETXTBSY). Linux refuses to run a file that something has open for
/// writing, and another thread's fork, between fork and exec, briefly holds a
/// copy of every descriptor this process has open, including one a moment ago
/// writing the program (as the tests do with their pretend runtimes).
pub(crate) fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    const ETXTBSY: i32 = 26;
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) && tries < 50 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_lines_that_say_something() {
        assert_eq!(last_lines("a\n\nb\n  c  \n\n", 2), "b / c");
        assert_eq!(last_lines("", 3), "");
        assert!(last_lines(&"x".repeat(400), 1).ends_with('…'));
    }

    #[test]
    fn a_runtime_that_isnt_there_fails_in_words() {
        let dir = std::env::temp_dir().join(format!("speechd-synth-{}", std::process::id()));
        let mut r = Runtime::new(dir.join("voices"), dir.join("scratch"), false);
        r.program = dir.join("nothing");
        let voice = crate::voices::find("piper-lessac-medium").unwrap();
        match r.make(voice, "hi", &AtomicBool::new(false)) {
            Err(Failed::Runtime(why)) => assert!(why.contains("can't start"), "{why}"),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pretend engine: a shell script that adds a line to `started` as it
    /// starts, then runs `script`.
    fn pretend(dir: &Path, script: &str) -> Runtime {
        std::fs::create_dir_all(dir).unwrap();
        let program = dir.join("engine");
        let started = dir.join("started");
        std::fs::write(&program, format!("#!/bin/sh\necho \"$2\" >> '{}'\n{script}\n", started.display()))
            .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(runnable(&program));
        let mut r = Runtime::new(dir.join("voices"), dir.join("scratch"), false);
        r.program = program;
        r
    }

    /// The voices engines were started for, in order.
    fn started(dir: &Path) -> Vec<String> {
        let log = std::fs::read_to_string(dir.join("started")).unwrap_or_default();
        log.lines().map(String::from).collect()
    }

    /// Answers each line with two samples at 8 kHz.
    const ANSWER: &str = r#"printf '{"rate":8000,"samples":2,"generate":0.5}\nabcd'"#;

    #[test]
    fn keeps_the_engine_for_the_next_utterance() {
        let dir = std::env::temp_dir().join(format!("speechd-made-{}", std::process::id()));
        let r = pretend(&dir, &format!("while read -r line; do {ANSWER}; done"));
        let (piper, kitten) = (&crate::voices::VOICES[0], &crate::voices::VOICES[1]);
        let stop = AtomicBool::new(false);
        let made = r.make(kitten, "hi", &stop).unwrap();
        assert_eq!((made.generate, made.audio), (0.5, 2.0 / 8_000.0));
        let mut body = Vec::new();
        (&made.wav).read_to_end(&mut body).unwrap();
        assert_eq!((&body[..4], &body[40..]), (&b"RIFF"[..], &b"\x04\0\0\0abcd"[..]));
        assert_eq!(std::fs::read_dir(dir.join("scratch")).unwrap().count(), 0, "nothing is left behind");
        r.make(kitten, "again", &stop).unwrap();
        assert_eq!(started(&dir), ["kitten-nano"], "loaded once");
        // Another voice takes its place.
        r.make(piper, "hi", &stop).unwrap();
        r.rest(Duration::from_secs(60));
        r.make(piper, "used lately, so kept", &stop).unwrap();
        assert_eq!(started(&dir), ["kitten-nano", "piper-lessac-medium"]);
        r.rest(Duration::ZERO);
        assert!(r.engine.lock().unwrap().is_none());
        r.make(piper, "loaded again", &stop).unwrap();
        assert_eq!(started(&dir).len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_engine_that_died_is_replaced() {
        let dir = std::env::temp_dir().join(format!("speechd-died-{}", std::process::id()));
        // Each answers once, then ends.
        let r = pretend(&dir, &format!("read -r line; {ANSWER}"));
        let stop = AtomicBool::new(false);
        for n in 1..=3 {
            r.make(&crate::voices::VOICES[0], "hi", &stop).unwrap();
            assert_eq!(started(&dir).len(), n);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn starts_a_program_that_was_still_open_for_writing_a_moment_ago() {
        // On Linux, running a file open for writing fails with "Text file busy":
        // keep it open for a moment, as another thread's fork can, and start it.
        let dir = std::env::temp_dir().join(format!("speechd-text-busy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("busy");
        let mut file = std::fs::File::create(&program).unwrap();
        use std::io::Write;
        file.write_all(b"#!/bin/sh\necho started\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let held = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(file);
        });
        let out = spawn(Command::new(&program).stdout(Stdio::piped())).unwrap().wait_with_output().unwrap();
        held.join().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "started\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failure_says_the_runtimes_last_words_and_a_stop_kills_it() {
        let dir = std::env::temp_dir().join(format!("speechd-fail-{}", std::process::id()));
        let r = pretend(&dir, "echo 'No lexicon available' >&2\nexit 1");
        match r.make(crate::voices::find("kitten-nano").unwrap(), "hi", &AtomicBool::new(false)) {
            Err(Failed::Runtime(why)) => assert!(why.contains("No lexicon available"), "{why}"),
            other => panic!("{other:?}"),
        }
        let r = pretend(&dir, "exec sleep 30");
        let stop = stop_flag();
        let s = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            s.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert_eq!(
            r.make(crate::voices::find("kitten-nano").unwrap(), "hi", &stop).unwrap_err(),
            Failed::Stopped
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
