//! A copy of what's playing, for a recording of the screen to have sound (see
//! `protocol::audio::TapOpened`).
//!
//! The mixer leaves each callback's frames in a lock-free ring, with the time
//! they're heard ([`Writer`]). A thread of its own, there only while something
//! listens, takes them from there ([`Reader`]), converts them to the rate given out
//! and writes them to the listener's pipe. It never waits for the listener: a block
//! that doesn't fit in the pipe is dropped, and the next one's time shows the gap.
//!
//! When the output is opened again its mixer has another ring, which takes the
//! last one's place in [`Slot`], and the listener hears on.

use std::io::{ErrorKind, Write};
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use protocol::audio::{TAP_RATE, tap_header};
use tokio::sync::mpsc::UnboundedSender;

use crate::input::{closed, nonblocking};
use crate::resample::Resampler;

/// Seconds of sound the ring holds.
const RING_SECONDS: usize = 1;
/// How often the thread takes what has been played.
const POLL: Duration = Duration::from_millis(20);
/// What's before a block's samples in the ring: its time in two halves, and its frames.
const HEAD: usize = 3;

/// The mixer's end.
pub struct Writer {
    on: Arc<AtomicBool>,
    /// Blocks: [`HEAD`], then the samples' bits.
    ring: rtrb::Producer<u32>,
}

/// The listening thread's end.
pub struct Reader {
    rate: u32,
    on: Arc<AtomicBool>,
    ring: rtrb::Consumer<u32>,
}

/// Where the reading end of the mixer playing now is.
pub type Slot = Arc<Mutex<Reader>>;

/// A ring for a mixer at `rate` Hz.
pub fn ring(rate: u32) -> (Writer, Reader) {
    let (producer, consumer) = rtrb::RingBuffer::new(2 * rate as usize * RING_SECONDS);
    let on = Arc::new(AtomicBool::new(false));
    (Writer { on: on.clone(), ring: producer }, Reader { rate, on, ring: consumer })
}

impl Writer {
    /// Whether anything listens.
    pub fn on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Leave `samples`, stereo, the first frame of which is heard at `at`. A block goes
    /// in whole, or not at all. Never blocks or allocates.
    pub fn push(&mut self, at: u64, samples: impl ExactSizeIterator<Item = f32>) {
        let n = samples.len();
        if let Ok(chunk) = self.ring.write_chunk_uninit(HEAD + n) {
            let head = [at as u32, (at >> 32) as u32, (n / 2) as u32];
            chunk.fill_from_iter(head.into_iter().chain(samples.map(f32::to_bits)));
        }
    }
}

impl Reader {
    /// The next block's time; its samples replace what's in `out`.
    fn next(&mut self, out: &mut Vec<f32>) -> Option<u64> {
        let (low, high, frames) = (self.ring.pop().ok()?, self.ring.pop().ok()?, self.ring.pop().ok()?);
        out.clear();
        if let Ok(chunk) = self.ring.read_chunk(2 * frames as usize) {
            out.extend(chunk.into_iter().map(f32::from_bits));
        }
        Some(u64::from(high) << 32 | u64::from(low))
    }
}

/// Something listening.
pub struct Tap {
    pub stream: u64,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Tap {
    /// Write what `slot`'s mixer plays to `pipe`. Once the pipe's other end closes,
    /// `stream` is sent to `ended`.
    pub fn start(
        stream: u64,
        slot: Slot,
        pipe: OwnedFd,
        ended: UnboundedSender<u64>,
    ) -> std::io::Result<Tap> {
        nonblocking(&pipe)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new().name("audiod-tap".into()).spawn(move || {
            run(&slot, std::fs::File::from(pipe), &flag);
            slot.lock().unwrap().on.store(false, Ordering::Relaxed);
            let _ = ended.send(stream);
        })?;
        Ok(Tap { stream, stop, thread: Some(thread) })
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(slot: &Slot, mut pipe: std::fs::File, stop: &AtomicBool) {
    let mut convert = Resampler::new(TAP_RATE, TAP_RATE);
    let (mut heard, mut made) = (Vec::new(), Vec::new());
    // What the pipe is still to take of a block it has the start of.
    let mut left: Vec<u8> = Vec::new();
    let mut dropped = 0u64;
    'listening: while !stop.load(Ordering::Relaxed) && !closed(&pipe) {
        loop {
            let at = {
                let mut reader = slot.lock().unwrap();
                if !reader.on.load(Ordering::Relaxed) {
                    // Another mixer's, or there's something from a listener before.
                    while reader.next(&mut heard).is_some() {}
                    convert = Resampler::new(reader.rate, TAP_RATE);
                    reader.on.store(true, Ordering::Relaxed);
                }
                reader.next(&mut heard)
            };
            let Some(at) = at else { break };
            made.clear();
            convert.process(&heard, &mut made);
            if !send(&mut pipe, &mut left) {
                break 'listening;
            }
            if !left.is_empty() {
                dropped += 1;
                continue;
            }
            left.extend(tap_header(at, (made.len() / 2) as u32));
            left.extend(made.iter().flat_map(|s| s.to_le_bytes()));
            if !send(&mut pipe, &mut left) {
                break 'listening;
            }
        }
        std::thread::sleep(POLL);
        if !send(&mut pipe, &mut left) {
            break;
        }
    }
    if dropped > 0 {
        log::warn!("audiod: a recording of what's playing fell behind: {dropped} blocks dropped");
    }
}

/// Write as much of `left` as the pipe has room for. False once nobody reads it.
fn send(pipe: &mut std::fs::File, left: &mut Vec<u8>) -> bool {
    while !left.is_empty() {
        match pipe.write(left) {
            Ok(n) => drop(left.drain(..n)),
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use protocol::audio::TapBlock;
    use std::time::Instant;

    pub const RATE: u32 = TAP_RATE;

    /// Listen to the mixer with `writer`, whose other end is `reader`.
    pub fn listen(reader: Reader, writer: &Writer) -> (Tap, std::io::PipeReader) {
        let (tap, read, _) = open(&Arc::new(Mutex::new(reader)));
        wait_on(writer);
        (tap, read)
    }

    fn open(slot: &Slot) -> (Tap, std::io::PipeReader, tokio::sync::mpsc::UnboundedReceiver<u64>) {
        let (read, write) = std::io::pipe().unwrap();
        let (tx, ended) = tokio::sync::mpsc::unbounded_channel();
        let tap = Tap::start(7, slot.clone(), write.into(), tx).unwrap();
        (tap, read, ended)
    }

    fn wait_on(writer: &Writer) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !writer.on() {
            assert!(Instant::now() < deadline, "it never listened");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn blocks_come_with_their_times_and_go_on_from_another_mixer() {
        let (mut first, reader) = ring(TAP_RATE);
        let slot = Arc::new(Mutex::new(reader));
        first.push(1, [9.0, 9.0].into_iter()); // before anything listened
        let (tap, mut read, _ended) = open(&slot);
        wait_on(&first);
        let late = (5 << 32) + 3;
        first.push(late, [0.25, -0.25, 0.5, -0.5].into_iter());
        let block = TapBlock::read(&mut read).unwrap().unwrap();
        assert_eq!((block.at, block.samples), (late, vec![0.25, -0.25, 0.5, -0.5]));

        // At half the rate: as much sound has twice the frames.
        let (mut second, reader) = ring(TAP_RATE / 2);
        *slot.lock().unwrap() = reader;
        wait_on(&second);
        second.push(late + 1, std::iter::repeat_n(0.5, 2000));
        let block = TapBlock::read(&mut read).unwrap().unwrap();
        assert_eq!(block.at, late + 1);
        assert!((1900..=2000).contains(&(block.samples.len() / 2)), "{}", block.samples.len());
        drop(tap);
        assert!(!second.on(), "the mixer stops leaving it");
        assert_eq!(TapBlock::read(&mut read).unwrap(), None);
    }

    #[test]
    fn a_listener_that_stalls_misses_whole_blocks_and_one_that_goes_ends_it() {
        let (mut writer, reader) = ring(TAP_RATE);
        let slot = Arc::new(Mutex::new(reader));
        let (_tap, mut read, mut ended) = open(&slot);
        wait_on(&writer);
        // Far more than a pipe holds.
        for at in 0..40 {
            writer.push(at, std::iter::repeat_n(0.5, 4800));
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(3 * POLL);
        let reading = std::thread::spawn(move || {
            let mut times = Vec::new();
            while times.last() != Some(&99) {
                let block = TapBlock::read(&mut read).unwrap().unwrap();
                assert!(block.samples.len() == 4800 && block.samples.iter().all(|&s| s == 0.5));
                times.push(block.at);
            }
            (times, read)
        });
        std::thread::sleep(3 * POLL);
        writer.push(99, std::iter::repeat_n(0.5, 4800));
        let (times, read) = reading.join().unwrap();
        assert!(times.len() < 30 && times.is_sorted(), "some were dropped: {times:?}");

        drop(read);
        writer.push(100, [0.0, 0.0].into_iter());
        let deadline = Instant::now() + Duration::from_secs(5);
        while ended.try_recv() != Ok(7) {
            assert!(Instant::now() < deadline, "it went on with nobody listening");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!writer.on());
    }
}
