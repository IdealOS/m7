//! The sound output: a mixer the output pulls frames from, and where it plays.
//!
//! Decoder threads push stereo frames into lock-free rings, one for music and
//! one for a video's sound; the output's callback (or, with no sound device, a
//! thread keeping time) asks the [`Mixer`] for frames. The mixer never blocks or
//! allocates: it reads each ring, sums them at the volume, and counts each one's
//! frames played, which is how audiod knows what's audible. Each callback it
//! also notes when it ran and the output's latency ([`Clock`]), so what's heard
//! at a given moment can be told to the frame.
//!
//! Pausing and volume changes ramp over [`RAMP`], so they don't click. The volume
//! comes last, so that a recording of what's playing ([`crate::tap`]) has it all at
//! full volume, whatever the speakers are turned to.
//!
//! synthd's sound comes as effects and alarms side by side ([`SynthVoice`]).
//! While alarms are heard, and for [`DUCK_HOLD`] after (alarms beep with
//! gaps), the music and a video's sound play at [`DUCKED`] of their gain.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use protocol::audio::{OutputDevice, OutputKind};

use crate::tap;

/// Seconds of audio the ring holds.
pub const RING_SECONDS: f64 = 2.0;
/// How long a change of gain takes.
const RAMP: f64 = 0.01;
/// How loud the music and a video's sound are while an alarm plays, as a
/// share of their gain (about -14 dB).
pub const DUCKED: f32 = 0.2;
/// How long the music stays ducked after an alarm was last heard, in seconds.
pub const DUCK_HOLD: f64 = 1.0;
/// The rate used when there's no device to ask.
pub const DEFAULT_RATE: u32 = 48_000;

/// What one voice's decoder thread, the mixer and the service share. The
/// volume, `fills` and the latency are the output's, kept on the music's.
#[derive(Default)]
pub struct Shared {
    /// Frames taken from the ring and played, ever.
    pub played: AtomicU64,
    /// Set to drop everything in the ring; the mixer clears it once done.
    pub flush: AtomicBool,
    /// `played` when the last flush was done.
    pub flushed_at: AtomicU64,
    pub paused: AtomicBool,
    /// The volume, 0 to 1, as `f32` bits.
    volume: AtomicU32,
    /// Whether alarms are heard at volume 0 (at `protocol::audio::ALARM_FLOOR`):
    /// the `audio.alarms_at_zero` setting. Kept on the music's.
    pub alarms_at_zero: AtomicBool,
    /// Times the ring ran dry while playing.
    pub underruns: AtomicU64,
    /// Times the output asked the mixer for frames, playing or not: a device
    /// that stops asking has gone (see [`Watchdog`]).
    pub fills: AtomicU64,
    /// When the last callback ran, and what was played then: see [`Clock`].
    clock: ClockCell,
}

/// What a voice had played when the output last asked for frames, when that
/// was, and how long the output takes to play a frame it's given.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Clock {
    /// `played` before that callback's frames.
    pub played: u64,
    /// [`protocol::audio::monotonic_ns`] when it ran.
    pub at: u64,
    /// Nanoseconds from a frame being handed to the output to its being heard.
    pub latency: u64,
}

/// A [`Clock`] the mixer writes and the service reads without either waiting: a
/// sequence count, odd while it's being written.
#[derive(Default)]
struct ClockCell {
    seq: AtomicU64,
    played: AtomicU64,
    at: AtomicU64,
    latency: AtomicU64,
}

impl ClockCell {
    fn write(&self, c: Clock) {
        self.seq.fetch_add(1, Ordering::Relaxed);
        fence(Ordering::Release);
        self.played.store(c.played, Ordering::Relaxed);
        self.at.store(c.at, Ordering::Relaxed);
        self.latency.store(c.latency, Ordering::Relaxed);
        self.seq.fetch_add(1, Ordering::Release);
    }

    fn read(&self) -> Clock {
        loop {
            let before = self.seq.load(Ordering::Acquire);
            let c = Clock {
                played: self.played.load(Ordering::Relaxed),
                at: self.at.load(Ordering::Relaxed),
                latency: self.latency.load(Ordering::Relaxed),
            };
            fence(Ordering::Acquire);
            if before.is_multiple_of(2) && self.seq.load(Ordering::Relaxed) == before {
                return c;
            }
            std::hint::spin_loop();
        }
    }
}

impl Shared {
    pub fn new(volume: f32) -> Arc<Shared> {
        let s = Shared::default();
        s.volume.store(volume.to_bits(), Ordering::Relaxed);
        Arc::new(s)
    }
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }
    pub fn set_volume(&self, v: f32) {
        self.volume.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
    /// Frames played since the last flush.
    pub fn since_flush(&self) -> u64 {
        let at = self.flushed_at.load(Ordering::Acquire);
        self.played.load(Ordering::Acquire).saturating_sub(at)
    }

    /// What was played when the output last asked for frames, and when.
    pub fn clock(&self) -> Clock {
        self.clock.read()
    }
}

/// One source the mixer plays: its ring, and its own pause ramp.
struct Voice {
    ring: rtrb::Consumer<f32>,
    shared: Arc<Shared>,
    gain: f32,
}

impl Voice {
    fn new(rate: u32, shared: Arc<Shared>) -> (rtrb::Producer<f32>, Voice) {
        let (producer, ring) = rtrb::RingBuffer::new(2 * (rate as f64 * RING_SECONDS) as usize);
        (producer, Voice { ring, shared, gain: 0.0 })
    }

    /// Get ready for a callback at `at`: drop the ring if asked, note the clock.
    fn begin(&mut self, at: u64, latency: u64) {
        let shared = &*self.shared;
        if shared.flush.load(Ordering::Acquire) {
            let n = self.ring.slots();
            if let Ok(chunk) = self.ring.read_chunk(n) {
                chunk.commit_all();
            }
            shared.flushed_at.store(shared.played.load(Ordering::Relaxed), Ordering::Release);
            shared.flush.store(false, Ordering::Release);
        }
        shared.clock.write(Clock { played: shared.played.load(Ordering::Relaxed), at, latency });
    }

    /// Add the next `out.len() / 2` frames (stereo) into `out` at `gain`, ramping
    /// by `step`.
    fn add(&mut self, out: &mut [f32], gain: f32, step: f32) {
        let shared = &*self.shared;
        let paused = shared.paused.load(Ordering::Relaxed);
        let target = if paused { 0.0 } else { gain };
        let mut played = 0u64;
        let mut dry = false;
        for frame in out.as_chunks_mut::<2>().0 {
            // Paused and faded out: hold the ring where it is.
            if paused && self.gain <= 0.0 {
                continue;
            }
            let (l, r) = if self.ring.slots() >= 2 {
                played += 1;
                (self.ring.pop().unwrap_or(0.0), self.ring.pop().unwrap_or(0.0))
            } else {
                dry = true;
                (0.0, 0.0)
            };
            if self.gain < target {
                self.gain = (self.gain + step).min(target);
            } else if self.gain > target {
                self.gain = (self.gain - step).max(target);
            }
            frame[0] += l * self.gain;
            frame[1] += r * self.gain;
        }
        if dry && !paused {
            shared.underruns.fetch_add(1, Ordering::Relaxed);
        }
        shared.played.fetch_add(played, Ordering::Release);
    }
}

/// synthd's sound: frames of four, the effects' stereo then the alarms'.
struct SynthVoice {
    ring: rtrb::Consumer<f32>,
}

impl SynthVoice {
    /// Add what's queued, up to `out.len() / 2` frames: the effects into `out` and
    /// the alarms into `alarms`, as long. Returns whether an alarm was heard.
    fn add(&mut self, out: &mut [f32], alarms: &mut [f32]) -> bool {
        let mut heard = false;
        for (out, alarm) in out.as_chunks_mut::<2>().0.iter_mut().zip(alarms.as_chunks_mut::<2>().0) {
            let Ok(chunk) = self.ring.read_chunk(4) else { break };
            let (a, b) = chunk.as_slices();
            let mut s = [0.0f32; 4];
            for (slot, v) in s.iter_mut().zip(a.iter().chain(b)) {
                *slot = *v;
            }
            chunk.commit_all();
            out[0] += s[0];
            out[1] += s[1];
            alarm[0] += s[2];
            alarm[1] += s[3];
            heard |= s[2] != 0.0 || s[3] != 0.0;
        }
        heard
    }
}

/// The sound an app makes: stereo frames, with a gain ramp.
struct AppVoice {
    ring: rtrb::Consumer<f32>,
    gain: f32,
}

impl AppVoice {
    /// Add what's queued, up to `out.len() / 2` frames, into `out` at `gain`.
    fn add(&mut self, out: &mut [f32], gain: f32, step: f32) {
        for frame in out.as_chunks_mut::<2>().0 {
            let Ok(chunk) = self.ring.read_chunk(2) else { break };
            self.gain = towards(self.gain, gain, step);
            for (out, s) in frame.iter_mut().zip(chunk) {
                // An app's numbers can be anything: one that isn't a number would
                // spoil the rest of the mix.
                *out += if s.is_finite() { s.clamp(-1.0, 1.0) * self.gain } else { 0.0 };
            }
        }
    }
}

/// `gain` a `step` nearer `target`.
fn towards(gain: f32, target: f32, step: f32) -> f32 {
    if gain < target { (gain + step).min(target) } else { (gain - step).max(target) }
}

pub struct Mixer {
    music: Voice,
    sound: Voice,
    /// Short sounds of audiod's own, such as the chime (see [`crate::chime`]).
    chime: Voice,
    /// What synthd plays (see [`crate::pipe`]).
    synth: SynthVoice,
    /// The sound apps make, a ring for each (see [`crate::pipe`]).
    apps: Vec<AppVoice>,
    step: f32,
    /// Frames until the music comes back up: [`DUCK_HOLD`] from when an
    /// alarm was last heard.
    ducking: u64,
    /// [`DUCK_HOLD`] in frames.
    hold: u64,
    /// The voices summed in stereo, before the volume: all but the alarms, which have
    /// one of their own, and those.
    stereo: Vec<f32>,
    alarms: Vec<f32>,
    /// The volume (squared) and the alarms' as they ramp, once there's been a callback.
    volumes: Option<(f32, f32)>,
    /// Where a recording's copy goes.
    tap: tap::Writer,
}

/// The writing ends of the mixer's rings: the music decoder's, the video sound
/// decoder's, the chime's, synthd's and the apps'. And where its copy is read.
pub struct Producers {
    pub music: rtrb::Producer<f32>,
    pub sound: rtrb::Producer<f32>,
    pub chime: rtrb::Producer<f32>,
    pub synth: rtrb::Producer<f32>,
    pub apps: Vec<rtrb::Producer<f32>>,
    pub tap: tap::Reader,
}

/// The rings for `rate` Hz output, and the mixer that plays them all.
pub fn rings(rate: u32, music: Arc<Shared>, sound: Arc<Shared>) -> (Producers, Mixer) {
    let (music_in, music) = Voice::new(rate, music);
    let (sound_in, sound) = Voice::new(rate, sound);
    let (chime_in, chime) = Voice::new(rate, Shared::new(0.0));
    let (synth_in, ring) = rtrb::RingBuffer::new(4 * (rate as f64 * RING_SECONDS) as usize);
    let synth = SynthVoice { ring };
    let (apps_in, apps) = (0..protocol::audio::MAX_SAMPLES)
        .map(|_| {
            let (p, ring) = rtrb::RingBuffer::new(2 * (rate as f64 * RING_SECONDS) as usize);
            (p, AppVoice { ring, gain: 0.0 })
        })
        .unzip();
    let step = 1.0 / (rate as f64 * RAMP) as f32;
    let hold = (rate as f64 * DUCK_HOLD) as u64;
    let (tap, tapped) = tap::ring(rate);
    let mixer = Mixer {
        music,
        sound,
        chime,
        synth,
        apps,
        step,
        ducking: 0,
        hold,
        stereo: Vec::with_capacity(2 * 32_768),
        alarms: Vec::with_capacity(2 * 32_768),
        volumes: None,
        tap,
    };
    let producers = Producers {
        music: music_in,
        sound: sound_in,
        chime: chime_in,
        synth: synth_in,
        apps: apps_in,
        tap: tapped,
    };
    (producers, mixer)
}

/// A ring for `rate` Hz output with only music: the decoder's end, and the mixer.
pub fn ring(rate: u32, shared: Arc<Shared>) -> (rtrb::Producer<f32>, Mixer) {
    let (p, mixer) = rings(rate, shared, Shared::new(0.0));
    (p.music, mixer)
}

impl Mixer {
    /// Fill `out`, interleaved in `channels`, with what's next.
    pub fn fill(&mut self, out: &mut [f32], channels: usize) {
        self.fill_with_latency(out, channels, 0);
    }

    /// The same, from an output that plays a frame `latency` ns after it's given.
    pub fn fill_with_latency(&mut self, out: &mut [f32], channels: usize, latency: u64) {
        let channels = channels.max(1);
        self.music.shared.fills.fetch_add(1, Ordering::Relaxed);
        let now = protocol::audio::monotonic_ns();
        self.music.begin(now, latency);
        self.sound.begin(now, latency);
        self.chime.begin(now, latency);
        let v = self.music.shared.volume();
        // Loudness follows the square of the setting more closely than the setting.
        let volume = v * v;
        let a = if self.music.shared.alarms_at_zero.load(Ordering::Relaxed) {
            v.max(protocol::audio::ALARM_FLOOR)
        } else {
            v
        };
        let alarms = a * a;
        let frames = out.len() / channels;
        // Never more than the capacity reserved up front, so the callback doesn't
        // allocate (outputs ask for a period, far less).
        let frames = frames.min(self.stereo.capacity() / 2);
        for bus in [&mut self.stereo, &mut self.alarms] {
            bus.clear();
            bus.resize(frames * 2, 0.0);
        }
        // synthd's sound first, to know whether alarms are heard: its ring is
        // empty while nothing plays.
        let heard = self.synth.ring.slots() >= 4 && self.synth.add(&mut self.stereo, &mut self.alarms);
        self.ducking = if heard { self.hold } else { self.ducking.saturating_sub(frames as u64) };
        // Under an alarm the music ducks, over the usual ramp.
        let under = if self.ducking > 0 { DUCKED } else { 1.0 };
        self.music.add(&mut self.stereo, under, self.step);
        self.sound.add(&mut self.stereo, under, self.step);
        for app in &mut self.apps {
            app.add(&mut self.stereo, under, self.step);
        }
        // The chime only plays now and then: its ring is empty, not starved, between.
        if self.chime.ring.slots() > 0 {
            self.chime.add(&mut self.stereo, 1.0, self.step);
        }
        if self.tap.on() {
            let whole = self.stereo.iter().zip(&self.alarms).map(|(s, a)| s + a);
            self.tap.push(now.saturating_add(latency), whole);
        }
        let (mut main, mut over) = self.volumes.unwrap_or((volume, alarms));
        let frames = self.stereo.as_chunks_mut::<2>().0.iter_mut().zip(self.alarms.as_chunks::<2>().0);
        for (frame, alarm) in frames {
            main = towards(main, volume, self.step);
            over = towards(over, alarms, self.step);
            for (s, a) in frame.iter_mut().zip(alarm) {
                *s = *s * main + a * over;
            }
        }
        self.volumes = Some((main, over));
        let mixed = self.stereo.as_chunks::<2>().0.iter().chain(std::iter::repeat(&[0.0, 0.0]));
        for (frame, [l, r]) in out.chunks_exact_mut(channels).zip(mixed) {
            match channels {
                1 => frame[0] = (l + r) * 0.5,
                _ => {
                    frame[0] = *l;
                    frame[1] = *r;
                    frame[2..].fill(0.0);
                }
            }
        }
    }
}

/// How long an output may go without asking for frames before it counts as gone.
/// Outputs ask every period (tens of milliseconds), playing or paused.
pub const LOST_AFTER: Duration = Duration::from_secs(2);

/// Notices an output that has gone: one whose device was unplugged, switched
/// off or went out of range (Bluetooth), so its stream stopped. cpal reports
/// that once to the error callback, or not at all, and then simply stops asking
/// the mixer for frames; a dry ring (a track still loading) doesn't count, as
/// the output still asks.
pub struct Watchdog {
    seen: u64,
    since: Instant,
}

impl Watchdog {
    pub fn new(now: Instant) -> Watchdog {
        Watchdog { seen: 0, since: now }
    }

    /// Given [`Shared::fills`] now: has it stood still for [`LOST_AFTER`]?
    pub fn gone(&mut self, fills: u64, now: Instant) -> bool {
        if fills != self.seen {
            self.seen = fills;
            self.since = now;
            return false;
        }
        now.saturating_duration_since(self.since) >= LOST_AFTER
    }
}

/// Where sound goes.
pub struct Output {
    /// The device's name, or none when playing to nowhere.
    pub name: Option<String>,
    /// Its id, as [`outputs`] gives it.
    pub id: Option<String>,
    pub rate: u32,
    /// Set when the device reports it's no longer there.
    failed: Arc<AtomicBool>,
    /// Set to make the null output stop asking for frames, as a device that has
    /// gone does (for tests).
    unplugged: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

impl Output {
    /// Whether the device has reported that it's gone.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    /// Set to make this (null) output stop asking for frames, as if its device
    /// had been unplugged. For tests.
    pub fn unplug_switch(&self) -> Arc<AtomicBool> {
        self.unplugged.clone()
    }

    /// Play to nowhere, keeping time: `speed` times real time (1 for real use;
    /// tests go faster).
    pub fn null(rate: u32, speed: f64, make: impl FnOnce(u32) -> Mixer) -> Output {
        let mut mixer = make(rate);
        let stop = Arc::new(AtomicBool::new(false));
        let unplugged = Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = stop.clone();
            let unplugged = unplugged.clone();
            std::thread::Builder::new()
                .name("audiod-null".into())
                .spawn(move || {
                    let start = Instant::now();
                    let mut done = 0u64;
                    let mut buf = vec![0.0f32; 2 * 4096];
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(5));
                        if unplugged.load(Ordering::Relaxed) {
                            continue;
                        }
                        let due = (start.elapsed().as_secs_f64() * rate as f64 * speed) as u64;
                        while done < due {
                            let n = ((due - done) as usize).min(4096);
                            mixer.fill(&mut buf[..2 * n], 2);
                            done += n as u64;
                        }
                    }
                })
                .expect("spawn the null output")
        };
        let failed = Arc::new(AtomicBool::new(false));
        Output { name: None, id: None, rate, failed, unplugged, stop, thread: Some(thread) }
    }

    /// Play to the sound device `device`: the one with that id (as [`outputs`]
    /// gives it), or failing that any whose name contains it; or the default
    /// one. Errors if there's none.
    pub fn device(
        device: Option<&str>,
        make: impl FnOnce(u32) -> Mixer + Send + 'static,
    ) -> Result<Output, String> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let want = device.map(str::to_owned);
        let stop = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel::<Result<(String, Option<String>, u32), String>>();
        let thread = {
            let stop = stop.clone();
            let failed = failed.clone();
            std::thread::Builder::new()
                .name("audiod-output".into())
                .spawn(move || {
                    let host = cpal::default_host();
                    let found = match &want {
                        None => host.default_output_device(),
                        Some(w) => {
                            let all: Vec<cpal::Device> =
                                host.output_devices().map(Iterator::collect).unwrap_or_default();
                            let by_id = all.iter().position(|d| d.id().is_ok_and(|i| i.id() == w.as_str()));
                            let by_name = || {
                                all.iter().position(|d| {
                                    d.description().is_ok_and(|n| n.name().contains(w.as_str()))
                                })
                            };
                            by_id.or_else(by_name).map(|i| all[i].clone())
                        }
                    };
                    let Some(dev) = found else {
                        let _ = tx.send(Err(match &want {
                            Some(w) => format!("no sound output named {w:?}"),
                            None => "no sound output".into(),
                        }));
                        return;
                    };
                    let described = describe(&dev);
                    let id = described.as_ref().map(|o| o.id.clone());
                    let name = described.map_or_else(|| "sound output".into(), |o| o.name);
                    let config = match dev.default_output_config() {
                        Ok(c) => c,
                        Err(e) => {
                            let _ = tx.send(Err(format!("{name}: {e}")));
                            return;
                        }
                    };
                    let format = config.sample_format();
                    let buffer_size = buffer_size(config.sample_rate(), config.buffer_size());
                    let config: cpal::StreamConfig = config.into();
                    let (rate, channels) = (config.sample_rate, config.channels as usize);
                    log::info!("audiod: {name}: {channels} ch, {format}, period {buffer_size:?}");
                    let mixer = Arc::new(Mutex::new(Some(make(rate))));
                    // The mixer counts underruns itself; CoreAudio reports one as a
                    // stream starts. A device that's gone is the service's to deal
                    // with (others that end the stream, it notices by the mixer no
                    // longer being asked for frames: see `Watchdog`).
                    // A device that goes (a headset dropping) fails every wake-up
                    // until the stream is closed: thousands of the same line a
                    // second, which once pushed everything else out of the log.
                    let err = |failed: Arc<AtomicBool>| {
                        let mut said = Repeats::default();
                        move |e: cpal::Error| {
                            let gone = matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable);
                            if gone {
                                failed.store(true, Ordering::Relaxed);
                            }
                            if matches!(e.kind(), cpal::ErrorKind::Xrun) {
                                log::debug!("audiod: sound output: {e}");
                            } else if let Some(more) = said.say(&e.to_string(), Instant::now()) {
                                log::warn!("audiod: sound output: {e}{more}");
                            }
                        }
                    };
                    let open = |buffer_size: cpal::BufferSize| {
                        let config = cpal::StreamConfig { buffer_size, ..config };
                        let (mut mixer, err) = (Waiting::new(&mixer), err(failed.clone()));
                        match format {
                            cpal::SampleFormat::F32 => {
                                let mut promoted = false;
                                let fill = move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                                    promote_once(&mut promoted);
                                    mixer.get().fill_with_latency(data, channels, latency(info))
                                };
                                dev.build_output_stream(config, fill, err, None)
                            }
                            cpal::SampleFormat::I16 => {
                                let sample = |v: f32| (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                                dev.build_output_stream(
                                    config,
                                    converting(mixer, channels, sample),
                                    err,
                                    None,
                                )
                            }
                            cpal::SampleFormat::I32 => {
                                let sample = |v: f32| (v.clamp(-1.0, 1.0) as f64 * i32::MAX as f64) as i32;
                                dev.build_output_stream(
                                    config,
                                    converting(mixer, channels, sample),
                                    err,
                                    None,
                                )
                            }
                            other => Err(cpal::Error::with_message(
                                cpal::ErrorKind::UnsupportedConfig,
                                format!("can't play {other} samples"),
                            )),
                        }
                    };
                    let stream = or_its_own_period(buffer_size, open);
                    let stream = match stream.and_then(|s| s.play().map(|()| s)) {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = tx.send(Err(format!("{name}: {e}")));
                            return;
                        }
                    };
                    let _ = tx.send(Ok((name, id, rate)));
                    // The stream plays while this thread holds it.
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::park();
                    }
                    drop(stream);
                })
                .map_err(|e| e.to_string())?
        };
        match rx.recv() {
            Ok(Ok((name, id, rate))) => Ok(Output {
                name: Some(name),
                id,
                rate,
                failed,
                unplugged: Arc::new(AtomicBool::new(false)),
                stop,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err("the sound output thread stopped".into())
            }
        }
    }
}

/// How long each period (one callback's worth of frames) should be.
const PERIOD: f64 = 0.05;

/// The period to ask a device for: about [`PERIOD`] of audio, clamped to the
/// sizes it supports, or the device's own choice when it doesn't say.
///
/// Left to choose, some devices pick a shape the output can't keep fed: over
/// Bluetooth (bluez-alsa's `bluealsa` PCM) the device's choice played about 2 s
/// of a track every 10 s, which skips; a fixed 50 or 100 ms period plays in real
/// time. cpal makes the buffer two periods, so the output holds about 100 ms.
pub(crate) fn buffer_size(rate: u32, supported: &cpal::SupportedBufferSize) -> cpal::BufferSize {
    match *supported {
        cpal::SupportedBufferSize::Range { min, max } if min <= max => {
            let want = (rate as f64 * PERIOD).round() as u32;
            cpal::BufferSize::Fixed(want.clamp(min, max))
        }
        _ => cpal::BufferSize::Default,
    }
}

/// Open an output with the period `want`, or with the device's own if it refuses that
/// one. The sizes a device says it takes can be wider than those it does: ALSA's
/// `dmix`, the default output of a PC's sound chip, takes only 1024 frames.
pub(crate) fn or_its_own_period<T>(
    want: cpal::BufferSize,
    mut open: impl FnMut(cpal::BufferSize) -> Result<T, cpal::Error>,
) -> Result<T, cpal::Error> {
    match open(want) {
        Err(e) if e.kind() == cpal::ErrorKind::UnsupportedConfig && want != cpal::BufferSize::Default => {
            log::info!("audiod: {e}; using the device's own");
            open(cpal::BufferSize::Default)
        }
        result => result,
    }
}

/// The mixer, which a stream takes when it first asks for sound: one that couldn't be
/// opened leaves it for the next try.
struct Waiting {
    left: Arc<Mutex<Option<Mixer>>>,
    taken: Option<Mixer>,
}

impl Waiting {
    fn new(left: &Arc<Mutex<Option<Mixer>>>) -> Waiting {
        Waiting { left: left.clone(), taken: None }
    }

    fn get(&mut self) -> &mut Mixer {
        self.taken.get_or_insert_with(|| {
            let mut left = self.left.lock().unwrap_or_else(|e| e.into_inner());
            left.take().expect("only one stream plays")
        })
    }
}

/// The sound outputs there are now, to choose from, by name. ALSA lists each
/// card many ways (`hw:`, `plughw:`, `dmix:`, `front:`...); of those, one per
/// card is offered: `hdmi:` for an HDMI port, else `sysdefault:`, else
/// `plughw:`, which convert what they're given. Elsewhere, every output device.
pub fn outputs() -> Vec<OutputDevice> {
    use cpal::traits::HostTrait;
    let host = cpal::default_host();
    let all: Vec<OutputDevice> =
        host.output_devices().map(|ds| ds.filter_map(|d| describe(&d)).collect()).unwrap_or_default();
    let mut picked = per_card(&all, card_id);
    if picked.is_empty() {
        picked = all;
    } else {
        // Connected Bluetooth headsets, which aren't cards: see crate::bluetooth.
        picked.extend(all.iter().filter(|o| crate::bluetooth::is_headset(&o.id)).cloned());
    }
    picked.sort_by(|a, b| a.name.cmp(&b.name));
    picked.dedup_by(|a, b| a.id == b.id);
    picked
}

/// A device's id and the name to show for it.
pub(crate) fn describe(dev: &cpal::Device) -> Option<OutputDevice> {
    use cpal::traits::DeviceTrait;
    let id = dev.id().ok()?.id().to_owned();
    let desc = dev.description().ok()?;
    Some(OutputDevice { name: friendly(&id, desc.name()), kind: kind_of(&id, usb_card), id })
}

/// Whether ALSA card `card` is a USB device (ALSA gives those a `usbid`).
pub(crate) fn usb_card(card: &str) -> bool {
    std::path::Path::new("/proc/asound").join(card).join("usbid").exists()
}

/// What sort of thing output `id` plays through, asking `is_usb` about an ALSA card.
pub(crate) fn kind_of(id: &str, is_usb: impl Fn(&str) -> bool) -> OutputKind {
    if crate::bluetooth::is_headset(id) {
        return OutputKind::Bluetooth;
    }
    let Some((kind, card)) = alsa_card(id) else { return OutputKind::Other };
    if kind == "hdmi" || card.starts_with("vc4hdmi") {
        OutputKind::Hdmi
    } else if card == "Headphones" {
        OutputKind::Headphones
    } else if is_usb(&card) {
        OutputKind::Usb
    } else {
        OutputKind::Other
    }
}

/// Of ALSA's many names for each card, the one to offer: see [`outputs`].
fn per_card(all: &[OutputDevice], card_id: impl Fn(&str) -> Option<String>) -> Vec<OutputDevice> {
    let mut best: Vec<(String, usize, &OutputDevice)> = Vec::new();
    for o in all {
        let Some((kind, card)) = alsa_card(&o.id) else { continue };
        let rank = match kind {
            "hdmi" => 0,
            "sysdefault" => 1,
            "plughw" => 2,
            _ => continue,
        };
        match best.iter_mut().find(|(c, ..)| *c == card) {
            Some(b) if rank < b.1 => *b = (card, rank, o),
            Some(_) => {}
            None => best.push((card, rank, o)),
        }
    }
    // cpal also lists each card by number (`plughw:CARD=0,DEV=0`): drop those
    // that are a card already offered by its id.
    let ids: Vec<String> = best.iter().map(|(c, ..)| c.clone()).filter(|c| !is_number(c)).collect();
    best.into_iter()
        .filter(|(c, ..)| !is_number(c) || !card_id(c).is_some_and(|id| ids.contains(&id)))
        .map(|(.., o)| o.clone())
        .collect()
}

/// The id of ALSA card number `n`: `Headphones` for `0`.
pub(crate) fn card_id(n: &str) -> Option<String> {
    let id = std::fs::read_to_string(format!("/proc/asound/card{n}/id")).ok()?;
    Some(id.trim().to_owned())
}

pub(crate) fn is_number(card: &str) -> bool {
    !card.is_empty() && card.bytes().all(|b| b.is_ascii_digit())
}

/// An ALSA device id's kind and card: `("hdmi", "vc4hdmi0")` for
/// `hdmi:CARD=vc4hdmi0,DEV=0`.
pub(crate) fn alsa_card(id: &str) -> Option<(&str, String)> {
    let (kind, rest) = id.split_once(':')?;
    let card = rest.split(',').find_map(|p| p.strip_prefix("CARD="))?;
    Some((kind, card.to_owned()))
}

/// The name to show for output `id`, which its system calls `name`. ALSA
/// describes a card as "Card, Device" (often the same twice): the card, with the
/// Pi's own outputs named for what they are.
fn friendly(id: &str, name: &str) -> String {
    if let Some((_, card)) = alsa_card(id) {
        if let Some(n) = card.strip_prefix("vc4hdmi").and_then(|n| n.parse::<u32>().ok()) {
            return format!("HDMI {}", n + 1);
        }
        if card == "Headphones" {
            return "Headphones".into();
        }
        let first = name.split(", ").next().unwrap_or(name).trim();
        if !first.is_empty() {
            return first.to_owned();
        }
        return card;
    }
    name.to_owned()
}

/// How long the output takes to play what a callback gives it, in nanoseconds.
fn latency(info: &cpal::OutputCallbackInfo) -> u64 {
    let t = info.timestamp();
    t.playback.duration_since(t.callback).as_nanos().min(u128::from(u64::MAX)) as u64
}

/// On the output's first callback, on the thread cpal calls it from, raise that
/// thread above everything ordinary, so a busy CPU can't starve the device: see
/// [`crate::priority`]. Once, as a callback's thread doesn't change.
fn promote_once(done: &mut bool) {
    if *done {
        return;
    }
    *done = true;
    match crate::priority::promote_output_thread() {
        Ok(how) => log::info!("audiod: sound output thread runs {how}"),
        Err(e) => log::warn!("audiod: sound output thread keeps its priority: {e}"),
    }
}

/// A callback for devices that take integer samples: mix as `f32`, then convert.
fn converting<T: Copy + Default>(
    mut mixer: Waiting,
    channels: usize,
    convert: impl Fn(f32) -> T + Send + 'static,
) -> impl FnMut(&mut [T], &cpal::OutputCallbackInfo) + Send + 'static {
    let mut scratch: Vec<f32> = Vec::with_capacity(16_384);
    let mut promoted = false;
    move |data: &mut [T], info| {
        promote_once(&mut promoted);
        scratch.resize(data.len(), 0.0);
        mixer.get().fill_with_latency(&mut scratch, channels, latency(info));
        for (d, s) in data.iter_mut().zip(&scratch) {
            *d = convert(*s);
        }
    }
}

/// Keeps a repeated message from filling the log: the first is said, then the
/// same one at most once a [`Repeats::EVERY`], with how many went unsaid.
#[derive(Default)]
struct Repeats {
    last: Option<(String, Instant)>,
    unsaid: u32,
}

impl Repeats {
    const EVERY: Duration = Duration::from_secs(5);

    /// Whether to say `message` now, and what to add to it: nothing, or how
    /// many times it came since it was last said.
    fn say(&mut self, message: &str, now: Instant) -> Option<String> {
        if let Some((last, at)) = &self.last
            && last == message
            && now.saturating_duration_since(*at) < Self::EVERY
        {
            self.unsaid += 1;
            return None;
        }
        let more = match std::mem::take(&mut self.unsaid) {
            0 => String::new(),
            n => format!(" ({n} more like the last)"),
        };
        self.last = Some((message.to_owned(), now));
        Some(more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_repeated_thousands_of_times_is_said_twice() {
        let (mut said, start) = (Repeats::default(), Instant::now());
        let gone = "failed with error 'Unknown errno (-19)'";
        assert_eq!(said.say(gone, start), Some(String::new()));
        // A headset dropping: 8,591 of these in a second, once.
        for i in 1..=8591 {
            assert_eq!(said.say(gone, start + Duration::from_micros(i * 100)), None);
        }
        let later = start + Repeats::EVERY;
        assert_eq!(said.say(gone, later), Some(" (8591 more like the last)".into()));
        // Another message is said at once, and starts the count again.
        assert_eq!(said.say("something else", later), Some(String::new()));
        assert_eq!(said.say(gone, later), Some(String::new()));
    }

    fn dev(id: &str, name: &str) -> OutputDevice {
        OutputDevice { id: id.into(), name: name.into(), kind: OutputKind::Other }
    }

    #[test]
    fn asks_for_a_fixed_period_of_about_50_ms() {
        use cpal::{BufferSize, SupportedBufferSize};
        // bluez-alsa's `bluealsa` PCM: periods from 40 frames up, nearly unbounded.
        let bluealsa = SupportedBufferSize::Range { min: 40, max: u32::MAX - 1 };
        assert_eq!(buffer_size(48_000, &bluealsa), BufferSize::Fixed(2400));
        assert_eq!(buffer_size(44_100, &bluealsa), BufferSize::Fixed(2205));
    }

    #[test]
    fn keeps_the_period_within_what_the_device_supports() {
        use cpal::{BufferSize, SupportedBufferSize};
        let small = SupportedBufferSize::Range { min: 64, max: 1024 };
        assert_eq!(buffer_size(48_000, &small), BufferSize::Fixed(1024));
        let large = SupportedBufferSize::Range { min: 4096, max: 8192 };
        assert_eq!(buffer_size(48_000, &large), BufferSize::Fixed(4096));
    }

    #[test]
    fn leaves_the_period_to_the_device_when_it_doesnt_say() {
        use cpal::{BufferSize, SupportedBufferSize};
        assert_eq!(buffer_size(48_000, &SupportedBufferSize::Unknown), BufferSize::Default);
        // A nonsensical range is no better than none.
        let backwards = SupportedBufferSize::Range { min: 4096, max: 64 };
        assert_eq!(buffer_size(48_000, &backwards), BufferSize::Default);
    }

    #[test]
    fn a_refused_period_gives_way_to_the_devices_own() {
        use cpal::{BufferSize, Error, ErrorKind};
        let refuse = |kind| move |_| Err::<(), _>(Error::with_message(kind, "no"));
        // `dmix`: 1024 frames or nothing.
        let mut asked = Vec::new();
        let opened = or_its_own_period(BufferSize::Fixed(2400), |size| {
            asked.push(size);
            match size {
                BufferSize::Fixed(n) if n != 1024 => refuse(ErrorKind::UnsupportedConfig)(size),
                _ => Ok(()),
            }
        });
        assert!(opened.is_ok());
        assert_eq!(asked, [BufferSize::Fixed(2400), BufferSize::Default]);
        // Any other failure isn't about the period, and is reported.
        let mut tries = 0;
        let gone = or_its_own_period(BufferSize::Fixed(2400), |size| {
            tries += 1;
            refuse(ErrorKind::DeviceNotAvailable)(size)
        });
        assert_eq!(gone.unwrap_err().kind(), ErrorKind::DeviceNotAvailable);
        assert_eq!(tries, 1);
    }

    #[test]
    fn an_output_still_asking_for_frames_is_there() {
        let t0 = Instant::now();
        let mut dog = Watchdog::new(t0);
        // Asked every period, however long it runs.
        for n in 1..=100u64 {
            assert!(!dog.gone(n, t0 + Duration::from_millis(50 * n)));
        }
    }

    #[test]
    fn an_output_that_stops_asking_has_gone() {
        let t0 = Instant::now();
        let mut dog = Watchdog::new(t0);
        assert!(!dog.gone(10, t0 + Duration::from_millis(100)));
        // Stood still, but not for long: a slow wakeup, not a lost device.
        assert!(!dog.gone(10, t0 + Duration::from_millis(1500)));
        assert!(dog.gone(10, t0 + Duration::from_millis(100) + LOST_AFTER));
        // Asking again, it's back.
        assert!(!dog.gone(11, t0 + Duration::from_secs(5)));
    }

    #[test]
    fn an_output_that_never_asks_has_gone() {
        let t0 = Instant::now();
        let mut dog = Watchdog::new(t0);
        assert!(!dog.gone(0, t0 + Duration::from_millis(500)));
        assert!(dog.gone(0, t0 + LOST_AFTER));
    }

    #[test]
    fn the_mixer_counts_each_time_its_asked_paused_or_dry() {
        let shared = Shared::new(1.0);
        let (_producer, mut mixer) = ring(48_000, shared.clone());
        let mut out = [0.0f32; 64];
        mixer.fill(&mut out, 2);
        shared.paused.store(true, Ordering::Relaxed);
        mixer.fill(&mut out, 2);
        assert_eq!(shared.fills.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn each_output_is_known_for_what_it_plays_through() {
        let usb = |card: &str| card == "DAC";
        assert_eq!(kind_of("hdmi:CARD=vc4hdmi0,DEV=0", usb), OutputKind::Hdmi);
        assert_eq!(kind_of("sysdefault:CARD=vc4hdmi1", usb), OutputKind::Hdmi);
        assert_eq!(kind_of("sysdefault:CARD=Headphones", usb), OutputKind::Headphones);
        assert_eq!(kind_of("plughw:CARD=DAC,DEV=0", usb), OutputKind::Usb);
        assert_eq!(kind_of("plughw:CARD=4,DEV=0", usb), OutputKind::Other);
        assert_eq!(kind_of("default", usb), OutputKind::Other);
        let headset = format!("{}AA_BB_CC_DD_EE_FF", crate::bluetooth::PREFIX);
        assert_eq!(kind_of(&headset, usb), OutputKind::Bluetooth);
    }

    #[test]
    fn alsa_offers_one_output_per_card_named_plainly() {
        // As `aplay -L` lists a Pi 4 with a USB DAC, with the names `describe` gives them.
        let dev = |id: &str, name: &str| dev(id, &friendly(id, name));
        let all = [
            dev("default", "Playback/recording through the PulseAudio sound server"),
            dev("hw:CARD=Headphones,DEV=0", "bcm2835 Headphones, bcm2835 Headphones"),
            dev("plughw:CARD=Headphones,DEV=0", "bcm2835 Headphones, bcm2835 Headphones"),
            dev("sysdefault:CARD=Headphones", "bcm2835 Headphones, bcm2835 Headphones"),
            dev("dmix:CARD=Headphones,DEV=0", "bcm2835 Headphones, bcm2835 Headphones"),
            dev("hdmi:CARD=vc4hdmi0,DEV=0", "vc4-hdmi-0, MAI PCM i2s-hifi-0"),
            dev("sysdefault:CARD=vc4hdmi0", "vc4-hdmi-0, MAI PCM i2s-hifi-0"),
            dev("hdmi:CARD=vc4hdmi1,DEV=0", "vc4-hdmi-1, MAI PCM i2s-hifi-0"),
            dev("plughw:CARD=DAC,DEV=0", "USB Audio DAC, USB Audio"),
            dev("front:CARD=DAC,DEV=0", "USB Audio DAC, USB Audio"),
            // cpal's own entries for the cards, by number: the same cards again.
            dev("plughw:CARD=0,DEV=0", "bcm2835 Headphones, bcm2835 Headphones"),
            dev("plughw:CARD=1,DEV=0", "vc4-hdmi-0, MAI PCM i2s-hifi-0"),
            dev("plughw:CARD=3,DEV=0", "USB Audio DAC, USB Audio"),
            // A card only listed by number stays.
            dev("plughw:CARD=4,DEV=0", "Other Card, Other Card"),
        ];
        let named: Vec<(String, String)> = per_card(&all, |n| {
            ["Headphones", "vc4hdmi0", "vc4hdmi1", "DAC"].get(n.parse::<usize>().ok()?).map(|s| s.to_string())
        })
        .into_iter()
        .map(|o| (o.name, o.id))
        .collect();
        assert_eq!(
            named,
            [
                ("Headphones".to_owned(), "sysdefault:CARD=Headphones".to_owned()),
                ("HDMI 1".to_owned(), "hdmi:CARD=vc4hdmi0,DEV=0".to_owned()),
                ("HDMI 2".to_owned(), "hdmi:CARD=vc4hdmi1,DEV=0".to_owned()),
                ("USB Audio DAC".to_owned(), "plughw:CARD=DAC,DEV=0".to_owned()),
                ("Other Card".to_owned(), "plughw:CARD=4,DEV=0".to_owned()),
            ]
        );
        assert_eq!(friendly("BuiltInSpeakerDevice", "MacBook Air Speakers"), "MacBook Air Speakers");
    }

    fn filled(n: usize) -> (rtrb::Producer<f32>, Mixer, Arc<Shared>) {
        let shared = Shared::new(1.0);
        let (mut p, m) = ring(1000, shared.clone());
        for i in 0..n {
            p.push(i as f32).unwrap();
            p.push(-(i as f32)).unwrap();
        }
        (p, m, shared)
    }

    #[test]
    fn plays_frames_in_order_and_counts_them() {
        let (_p, mut m, shared) = filled(100);
        let mut out = vec![0.0; 2 * 50];
        m.fill(&mut out, 2);
        assert_eq!(shared.played.load(Ordering::Relaxed), 50);
        // The gain ramps up over the first 10 frames (10 ms at 1 kHz), then it's unity.
        assert_eq!(out[2 * 20], 20.0);
        assert_eq!(out[2 * 20 + 1], -20.0);
        assert!(out[2] < 1.0);
    }

    #[test]
    fn a_dry_ring_plays_silence_and_counts_only_real_frames() {
        let (_p, mut m, shared) = filled(5);
        let mut out = vec![1.0; 2 * 20];
        m.fill(&mut out, 2);
        assert_eq!(shared.played.load(Ordering::Relaxed), 5);
        assert!(out[10..].iter().all(|&v| v == 0.0));
        assert_eq!(shared.underruns.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn pausing_fades_out_then_holds_the_ring() {
        let (_p, mut m, shared) = filled(500);
        let mut out = vec![0.0; 2 * 100];
        m.fill(&mut out, 2);
        shared.paused.store(true, Ordering::Relaxed);
        m.fill(&mut out, 2);
        // It played on while fading (10 frames), then stopped taking frames.
        assert_eq!(shared.played.load(Ordering::Relaxed), 110);
        assert!(out[2 * 20..].iter().all(|&v| v == 0.0));
        assert_eq!(shared.underruns.load(Ordering::Relaxed), 0, "pausing isn't running dry");
        shared.paused.store(false, Ordering::Relaxed);
        m.fill(&mut out, 2);
        assert_eq!(shared.played.load(Ordering::Relaxed), 210);
    }

    #[test]
    fn a_flush_drops_whats_queued() {
        let (_p, mut m, shared) = filled(500);
        let mut out = vec![0.0; 2 * 100];
        m.fill(&mut out, 2);
        shared.flush.store(true, Ordering::Release);
        m.fill(&mut out, 2);
        assert!(!shared.flush.load(Ordering::Acquire));
        assert_eq!(shared.flushed_at.load(Ordering::Acquire), 100);
        assert_eq!(shared.since_flush(), 0);
        assert!(out.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn volume_scales_and_extra_channels_are_silent() {
        let (_p, mut m, shared) = filled(100);
        shared.set_volume(0.5);
        let mut out = vec![9.0; 4 * 50];
        m.fill(&mut out, 4);
        // 0.5 on the dial is a quarter of the amplitude.
        assert_eq!(out[4 * 40], 40.0 * 0.25);
        assert_eq!(out[4 * 40 + 2], 0.0);
        assert_eq!(out[4 * 40 + 3], 0.0);
        shared.set_volume(7.0);
        assert_eq!(shared.volume(), 1.0);
    }

    /// Music of constant 1.0 for `n` frames, a mixer at 1 kHz, and the synth ring.
    fn with_synth(n: usize) -> (rtrb::Producer<f32>, rtrb::Producer<f32>, Mixer, Arc<Shared>) {
        let shared = Shared::new(1.0);
        let (p, m) = rings(1000, shared.clone(), Shared::new(0.0));
        let mut music = p.music;
        for _ in 0..n {
            music.push(1.0).unwrap();
            music.push(1.0).unwrap();
        }
        (music, p.synth, m, shared)
    }

    /// `n` synth frames: effects of `effect`, alarms of `alarm`, both channels.
    fn synth_frames(p: &mut rtrb::Producer<f32>, n: usize, effect: f32, alarm: f32) {
        for _ in 0..n {
            for s in [effect, effect, alarm, alarm] {
                p.push(s).unwrap();
            }
        }
    }

    #[test]
    fn music_ducks_under_an_alarm_and_comes_back() {
        let (_music, mut synth, mut m, _shared) = with_synth(1900);
        let mut out = vec![0.0; 2 * 100];
        m.fill(&mut out, 2);
        assert_eq!(out[2 * 99], 1.0, "music at full");
        // An effect doesn't duck the music.
        synth_frames(&mut synth, 100, 0.5, 0.0);
        m.fill(&mut out, 2);
        assert_eq!(out[2 * 99], 1.5);
        // An alarm does, over the 10 ms ramp, and is heard over it.
        synth_frames(&mut synth, 100, 0.0, 0.5);
        m.fill(&mut out, 2);
        assert!(out[2 * 5] > DUCKED + 0.5, "ramping down: {}", out[2 * 5]);
        assert!((out[2 * 99] - (DUCKED + 0.5)).abs() < 1e-6, "{}", out[2 * 99]);
        // It stays down for DUCK_HOLD (1000 frames here) after the alarm.
        for _ in 0..9 {
            m.fill(&mut out, 2);
            assert!((out[2 * 99] - DUCKED).abs() < 1e-6, "{}", out[2 * 99]);
        }
        m.fill(&mut out, 2);
        m.fill(&mut out, 2);
        assert_eq!(out[2 * 99], 1.0, "back up");
    }

    #[test]
    fn a_recording_has_what_plays_at_full_volume_and_when_its_heard() {
        let shared = Shared::new(0.0);
        let (mut p, mut m) = rings(tap::tests::RATE, shared, Shared::new(0.0));
        let (_tap, mut read) = tap::tests::listen(p.tap, &m.tap);
        synth_frames(&mut p.synth, 480, 0.25, 0.5);
        let before = protocol::audio::monotonic_ns();
        let mut out = vec![1.0; 2 * 480];
        m.fill_with_latency(&mut out, 2, 1_000_000_000);
        assert!(out.iter().all(|&s| s == 0.0), "the speakers are silent");
        let block = protocol::audio::TapBlock::read(&mut read).unwrap().unwrap();
        assert!((1_000_000_000..2_000_000_000).contains(&(block.at - before)));
        assert_eq!(block.samples, vec![0.75; 2 * 480]);
    }

    #[test]
    fn apps_sounds_mix_over_the_music_and_duck_with_it() {
        let shared = Shared::new(1.0);
        let (mut p, mut m) = rings(1000, shared, Shared::new(0.0));
        let mut out = vec![0.0; 2 * 100];
        let mut play = |app: usize, left: f32, right: f32| {
            for _ in 0..100 {
                p.apps[app].push(left).unwrap();
                p.apps[app].push(right).unwrap();
            }
        };
        play(0, 0.25, -0.25);
        play(3, 0.5, 0.0);
        m.fill(&mut out, 2);
        assert_eq!(out[2 * 99..], [0.75, -0.25]);
        // Too loud, and not a number.
        play(0, 9.0, f32::NAN);
        m.fill(&mut out, 2);
        assert_eq!(out[2 * 99..], [1.0, 0.0]);
        play(0, 0.5, 0.5);
        synth_frames(&mut p.synth, 100, 0.0, 0.25);
        m.fill(&mut out, 2);
        assert!((out[2 * 99] - (0.5 * DUCKED + 0.25)).abs() < 1e-6, "{}", out[2 * 99]);
        // None in time is silence.
        m.fill(&mut out, 2);
        assert_eq!(out[2 * 99], 0.0);
    }

    #[test]
    fn alarms_at_volume_zero_only_with_the_setting() {
        let (_music, mut synth, mut m, shared) = with_synth(1900);
        shared.set_volume(0.0);
        let mut out = vec![0.0; 2 * 100];
        synth_frames(&mut synth, 100, 0.5, 0.5);
        m.fill(&mut out, 2);
        assert!(out.iter().all(|&s| s == 0.0), "silent at volume 0");
        shared.alarms_at_zero.store(true, Ordering::Relaxed);
        synth_frames(&mut synth, 100, 0.5, 0.5);
        m.fill(&mut out, 2);
        let floor = protocol::audio::ALARM_FLOOR * protocol::audio::ALARM_FLOOR;
        // The alarm at the floor; the music and the effect still silent.
        assert!((out[2 * 99] - 0.5 * floor).abs() < 1e-6, "{}", out[2 * 99]);
        // Above the floor, alarms follow the volume.
        shared.set_volume(0.9);
        synth_frames(&mut synth, 100, 0.0, 0.5);
        m.fill(&mut out, 2);
        let v = 0.9f32 * 0.9;
        assert!((out[2 * 99] - (0.5 * v + v * DUCKED)).abs() < 1e-5, "{}", out[2 * 99]);
    }
}
