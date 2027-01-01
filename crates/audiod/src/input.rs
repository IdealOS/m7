//! Recording from a microphone (see `protocol::audio::RecordOpened`).
//!
//! The device's callback pushes what it hears into a lock-free ring, as
//! stereo frames at the device's own rate. A thread of its own takes them from
//! there, converts them to mono at the rate asked for with audiod's resampler
//! (ALSA's own conversion is a crude one), and writes them to the caller's pipe.
//! It never waits for the reader: sound that doesn't fit in the pipe is dropped,
//! so a reader that stalls misses some rather than hearing it late.
//!
//! The device is open only while something records.

use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use protocol::audio::{InputDevice, OutputKind};

use crate::output;
use crate::resample::Resampler;

/// Seconds of sound the ring holds.
const RING_SECONDS: usize = 1;
/// How often the thread takes what has been heard.
const POLL: Duration = Duration::from_millis(10);
/// How long the device may give nothing before it counts as gone.
const LOST_AFTER: Duration = Duration::from_secs(2);

/// Why a recording ended by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The reader closed its end of the pipe.
    Closed,
    /// The microphone stopped giving sound: unplugged, say.
    Lost,
}

/// What to record from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// The microphone with this id.
    Device(String),
    /// A 440 Hz tone at half of full scale, for tests.
    Tone,
}

/// A recording under way.
pub struct Recording {
    /// The microphone's name.
    pub name: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Ended>>,
}

impl Recording {
    /// Record from `source`, writing mono `f32`s at `rate` Hz to `pipe`.
    /// Returns once the device is open, which takes a moment.
    pub fn start(source: Source, rate: u32, pipe: OwnedFd) -> Result<Recording, String> {
        nonblocking(&pipe).map_err(|e| format!("the pipe: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        // The stream lives on the thread that made it: cpal's aren't `Send` everywhere.
        let thread = std::thread::Builder::new()
            .name("audiod-input".into())
            .spawn(move || {
                let mut heard = match open(&source) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return Ended::Lost;
                    }
                };
                let _ = tx.send(Ok(heard.name.clone()));
                run(&mut heard, rate, pipe, &flag)
            })
            .map_err(|e| e.to_string())?;
        match rx.recv() {
            Ok(Ok(name)) => Ok(Recording { name, stop, thread: Some(thread) }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("the microphone's thread stopped".into()),
        }
    }

    /// Whether it has ended by itself, and why.
    pub fn ended(&mut self) -> Option<Ended> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        Some(self.thread.take()?.join().unwrap_or(Ended::Lost))
    }
}

impl Drop for Recording {
    /// Stop, closing the device.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// An open microphone: stereo frames at `rate` come out of `ring`.
struct Heard {
    name: String,
    rate: u32,
    ring: rtrb::Consumer<f32>,
    failed: Arc<AtomicBool>,
    /// Keeps the device recording, or the tone's thread sounding.
    _source: Box<dyn std::any::Any>,
}

fn run(heard: &mut Heard, rate: u32, pipe: OwnedFd, stop: &AtomicBool) -> Ended {
    let mut convert = Resampler::new(heard.rate, rate);
    let mut pipe = std::fs::File::from(pipe);
    let (mut input, mut out, mut bytes) = (Vec::new(), Vec::new(), Vec::new());
    let (mut last, mut dropped) = (Instant::now(), 0u64);
    let ended = loop {
        if stop.load(Ordering::Relaxed) || closed(&pipe) {
            break Ended::Closed;
        }
        if heard.failed.load(Ordering::Relaxed) || last.elapsed() >= LOST_AFTER {
            break Ended::Lost;
        }
        let n = heard.ring.slots() & !1;
        if n == 0 {
            std::thread::sleep(POLL);
            continue;
        }
        last = Instant::now();
        input.clear();
        if let Ok(chunk) = heard.ring.read_chunk(n) {
            input.extend(chunk);
        }
        out.clear();
        convert.process(&input, &mut out);
        bytes.clear();
        bytes.extend(out.as_chunks::<2>().0.iter().flat_map(|[l, r]| ((l + r) / 2.0).to_le_bytes()));
        // Whole blocks of samples no longer than PIPE_BUF, which a pipe takes
        // entire or not at all: a sample is never split by a drop.
        let mut gone = false;
        for block in bytes.chunks(BLOCK) {
            match pipe.write_all(block) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => dropped += block.len() as u64 / 4,
                // Not every system's `poll` says so first (macOS's doesn't).
                Err(_) => {
                    gone = true;
                    break;
                }
            }
        }
        if gone {
            break Ended::Closed;
        }
        std::thread::sleep(POLL);
    };
    if dropped > 0 {
        log::warn!("audiod: a recording's reader fell behind: {dropped} samples dropped");
    }
    ended
}

/// Bytes written at once: the least POSIX lets `PIPE_BUF` be.
const BLOCK: usize = 512;

/// Whether the reader has closed its end.
pub(crate) fn closed(pipe: &std::fs::File) -> bool {
    let mut p = libc::pollfd { fd: pipe.as_raw_fd(), events: 0, revents: 0 };
    // SAFETY: one valid pollfd, for the length given.
    let n = unsafe { libc::poll(&mut p, 1, 0) };
    n > 0 && p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
}

pub(crate) fn nonblocking(fd: &OwnedFd) -> std::io::Result<()> {
    // SAFETY: plain fcntl calls on a descriptor we own.
    let ok = unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        flags >= 0 && libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) >= 0
    };
    if ok { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

fn open(source: &Source) -> Result<Heard, String> {
    match source {
        Source::Device(id) => open_device(id),
        Source::Tone => Ok(tone()),
    }
}

/// The left and right of one frame: a mono microphone's sound on both.
fn stereo<T: Copy>(frame: &[T], sample: impl Fn(T) -> f32) -> [f32; 2] {
    let left = sample(frame[0]);
    [left, frame.get(1).map_or(left, |r| sample(*r))]
}

/// Push `data`'s frames; what the ring has no room for is dropped, whole
/// frames at a time.
fn push<T: Copy>(ring: &mut rtrb::Producer<f32>, data: &[T], channels: usize, sample: impl Fn(T) -> f32) {
    for frame in data.chunks_exact(channels) {
        if ring.slots() < 2 {
            return;
        }
        for v in stereo(frame, &sample) {
            let _ = ring.push(v);
        }
    }
}

fn open_device(id: &str) -> Result<Heard, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let dev = cpal::default_host()
        .input_devices()
        .map_err(|e| e.to_string())?
        .find(|d| d.id().is_ok_and(|i| steady(i.id(), output::card_id) == id))
        .ok_or_else(|| format!("no microphone {id:?}"))?;
    let name = output::describe(&dev).map_or_else(|| "microphone".into(), |d| d.name);
    let fail = |e: cpal::Error| format!("{name}: {e}");
    let config = dev.default_input_config().map_err(fail)?;
    let format = config.sample_format();
    let buffer_size = output::buffer_size(config.sample_rate(), config.buffer_size());
    let config: cpal::StreamConfig = config.into();
    let (rate, channels) = (config.sample_rate, config.channels as usize);
    if channels == 0 {
        return Err(format!("{name}: it has no channels"));
    }
    log::info!("audiod: recording from {name}: {channels} ch, {format}, {rate} Hz");
    let failed = Arc::new(AtomicBool::new(false));
    // Each try at opening gets a ring of its own: a refused one keeps its end.
    let open = |buffer_size: cpal::BufferSize| {
        let config = cpal::StreamConfig { buffer_size, ..config };
        let (mut ring, heard) = rtrb::RingBuffer::new(2 * rate as usize * RING_SECONDS);
        let failed = failed.clone();
        let err = move |e: cpal::Error| {
            if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable) {
                // Said once: a device that's gone fails again at every wake-up.
                if !failed.swap(true, Ordering::Relaxed) {
                    log::warn!("audiod: microphone: {e}");
                }
            } else {
                log::debug!("audiod: microphone: {e}");
            }
        };
        let stream = match format {
            cpal::SampleFormat::F32 => dev.build_input_stream(
                config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| push(&mut ring, data, channels, |v| v),
                err,
                None,
            ),
            cpal::SampleFormat::I16 => dev.build_input_stream(
                config,
                move |data: &[i16], _: &cpal::InputCallbackInfo| {
                    push(&mut ring, data, channels, |v| v as f32 / 32_768.0)
                },
                err,
                None,
            ),
            cpal::SampleFormat::I32 => dev.build_input_stream(
                config,
                move |data: &[i32], _: &cpal::InputCallbackInfo| {
                    push(&mut ring, data, channels, |v| (v as f64 / 2_147_483_648.0) as f32)
                },
                err,
                None,
            ),
            other => Err(cpal::Error::with_message(
                cpal::ErrorKind::UnsupportedConfig,
                format!("can't record {other} samples"),
            )),
        };
        stream.map(|s| (s, heard))
    };
    let (stream, ring) = output::or_its_own_period(buffer_size, open).map_err(fail)?;
    stream.play().map_err(fail)?;
    Ok(Heard { name, rate, ring, failed, _source: Box::new(stream) })
}

/// The tone's thread, ended when dropped.
struct ToneThread(Arc<AtomicBool>);

impl Drop for ToneThread {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The rate the tone comes at, unlike any asked for by default.
const TONE_RATE: u32 = 44_100;

fn tone() -> Heard {
    let (mut ring, heard) = rtrb::RingBuffer::new(2 * TONE_RATE as usize * RING_SECONDS);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        let (start, mut n) = (Instant::now(), 0u64);
        while !flag.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
            let due = (start.elapsed().as_secs_f64() * TONE_RATE as f64) as u64;
            let frames: Vec<f32> = (n..due)
                .map(|i| (i as f64 * 440.0 * std::f64::consts::TAU / TONE_RATE as f64).sin() as f32 / 2.0)
                .collect();
            push(&mut ring, &frames, 1, |v| v);
            n = due;
        }
    });
    Heard {
        name: "Test tone".into(),
        rate: TONE_RATE,
        ring: heard,
        failed: Arc::new(AtomicBool::new(false)),
        _source: Box::new(ToneThread(stop)),
    }
}

/// The microphones there are now, by name.
pub fn inputs() -> Vec<InputDevice> {
    use cpal::traits::HostTrait;
    let all: Vec<InputDevice> = cpal::default_host()
        .input_devices()
        .map(|ds| ds.filter_map(|d| output::describe(&d)).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|d| {
            let id = steady(&d.id, output::card_id);
            // Asked of the card's id, as it's known by its number only here.
            let kind = output::kind_of(&id, output::usb_card);
            InputDevice { id, name: d.name, kind }
        })
        .collect();
    let mut picked =
        if all.iter().any(|d| output::alsa_card(&d.id).is_some()) { hardware(&all, records) } else { all };
    picked.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    picked.dedup_by(|a, b| a.id == b.id);
    picked
}

/// An ALSA device's id with its card's own id in place of a number:
/// `hw:CARD=USB,DEV=0` for `hw:CARD=3,DEV=0`. ALSA lists the hardware by number
/// only, and numbers go by the order cards turn up in, so a microphone chosen
/// by one could be another's after a restart.
fn steady(id: &str, card_id: impl Fn(&str) -> Option<String>) -> String {
    match output::alsa_card(id) {
        Some((_, n)) if output::is_number(&n) => match card_id(&n) {
            Some(card) => id.replacen(&format!("CARD={n}"), &format!("CARD={card}"), 1),
            None => id.to_owned(),
        },
        _ => id.to_owned(),
    }
}

/// Of ALSA's many names for each card, the hardware itself (`hw:CARD=USB,DEV=0`),
/// so audiod does the converting; and only cards that `records`: the list also
/// has cards that just play.
fn hardware(all: &[InputDevice], records: impl Fn(&str) -> bool) -> Vec<InputDevice> {
    all.iter()
        .filter(|d| output::alsa_card(&d.id).is_some_and(|(kind, card)| kind == "hw" && records(&card)))
        .cloned()
        .collect()
}

/// Whether ALSA card `card` has anything to record from.
fn records(card: &str) -> bool {
    let Ok(dir) = std::fs::read_dir(std::path::Path::new("/proc/asound").join(card)) else { return false };
    dir.flatten().any(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        name.starts_with("pcm") && name.ends_with('c')
    })
}

/// The id of the system's own default microphone, where it has one (a Mac; ALSA's
/// `default` isn't a card of its own).
pub fn default_input() -> Option<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    Some(cpal::default_host().default_input_device()?.id().ok()?.id().to_owned())
}

/// The stand-in for a microphone, in tests and app pictures.
pub fn stand_in() -> InputDevice {
    InputDevice { id: "tone".into(), name: "USB Headset".into(), kind: OutputKind::Usb }
}

/// The microphone to record from: the one `chosen`, or with none chosen the
/// system's `default`, or else the first there is. A chosen one that isn't there isn't replaced by another:
/// what's heard by a microphone the user didn't pick may not be meant to be.
pub fn pick<'a>(
    inputs: &'a [InputDevice],
    chosen: Option<&str>,
    default: Option<&str>,
) -> Option<&'a InputDevice> {
    let by_id = |id: &str| inputs.iter().find(|i| i.id == id);
    match chosen {
        Some(id) => by_id(id),
        None => default.and_then(by_id).or_else(|| inputs.first()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::audio::OutputKind;
    use std::io::Read;

    fn mic(id: &str, name: &str) -> InputDevice {
        InputDevice { id: id.into(), name: name.into(), kind: OutputKind::Usb }
    }

    #[test]
    fn offers_the_hardware_of_each_card_that_records() {
        // As a Pi 4 with a USB headset lists them: the hardware by number only.
        let card = |n: &str| {
            ["Headphones", "vc4hdmi0", "vc4hdmi1", "USB"].get(n.parse::<usize>().ok()?).map(|s| s.to_string())
        };
        let mic = |id: &str, name: &str| mic(&steady(id, card), name);
        let all = [
            mic("sysdefault:CARD=Headphones", "Headphones"),
            mic("hw:CARD=0,DEV=0", "Headphones"),
            mic("hw:CARD=3,DEV=0", "Plantronics .Audio 648 USB"),
            mic("plughw:CARD=3,DEV=0", "Plantronics .Audio 648 USB"),
            mic("sysdefault:CARD=USB", "Plantronics .Audio 648 USB"),
        ];
        let found = hardware(&all, |card| card == "USB");
        assert_eq!(found, [InputDevice { id: "hw:CARD=USB,DEV=0".into(), ..all[2].clone() }]);
        // A card that has just gone keeps the number it was listed by.
        assert_eq!(steady("hw:CARD=7,DEV=0", card), "hw:CARD=7,DEV=0");
    }

    #[test]
    fn a_chosen_microphone_that_isnt_there_isnt_replaced() {
        let all = [mic("a", "A"), mic("b", "B")];
        assert_eq!(pick(&all, None, None), Some(&all[0]));
        assert_eq!(pick(&all, None, Some("b")), Some(&all[1]));
        assert_eq!(pick(&all, None, Some("default")), Some(&all[0]));
        assert_eq!(pick(&all, Some("b"), Some("a")), Some(&all[1]));
        assert_eq!(pick(&all, Some("gone"), Some("a")), None);
        assert_eq!(pick(&[], None, None), None);
    }

    #[test]
    fn mono_and_stereo_microphones_both_fill_two_channels() {
        let (mut p, mut c) = rtrb::RingBuffer::new(5);
        push(&mut p, &[1i16, 2], 1, f32::from);
        // Room for one sample is no room for a frame.
        push(&mut p, &[3i16, 4], 2, f32::from);
        let got: Vec<f32> = std::iter::from_fn(|| c.pop().ok()).collect();
        assert_eq!(got, [1.0, 1.0, 2.0, 2.0]);
        push(&mut p, &[5i16, 6, 7], 3, f32::from);
        let got: Vec<f32> = std::iter::from_fn(|| c.pop().ok()).collect();
        assert_eq!(got, [5.0, 6.0], "channels past the second are left out");
    }

    #[test]
    fn records_mono_at_the_rate_asked_for() {
        let (mut read, write) = std::io::pipe().unwrap();
        let mut r = Recording::start(Source::Tone, 16_000, write.into()).unwrap();
        // Skip the filter's first samples, then take half a second.
        let mut skip = vec![0; 4 * 1000];
        read.read_exact(&mut skip).unwrap();
        let mut bytes = vec![0; 4 * 8000];
        read.read_exact(&mut bytes).unwrap();
        let v: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let crossings = v.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((219..=221).contains(&crossings), "440 Hz for half a second: {crossings}");
        let peak = v.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((0.48..0.52).contains(&peak), "{peak}");
        assert_eq!(r.ended(), None);

        // The reader closing its end stops it.
        drop(read);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ended = None;
        while ended.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            ended = r.ended();
        }
        assert_eq!(ended, Some(Ended::Closed));
    }

    #[test]
    fn a_reader_that_stalls_misses_sound_but_doesnt_hold_it_up() {
        let (read, write) = std::io::pipe().unwrap();
        let r = Recording::start(Source::Tone, 48_000, write.into()).unwrap();
        // More than a pipe holds (64 KB is a third of a second), unread.
        std::thread::sleep(Duration::from_millis(600));
        let t = Instant::now();
        drop(r);
        assert!(t.elapsed() < Duration::from_secs(1), "stopping doesn't wait for the reader");
        drop(read);
    }
}
