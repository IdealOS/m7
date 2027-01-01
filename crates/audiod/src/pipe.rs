//! Sound made elsewhere as it plays, synthd's and apps': a pipe of `f32` frames
//! (see `protocol::audio::SynthOpened` and `SamplesOpened`), read by a thread
//! of its own into one of the mixer's rings.
//!
//! The thread reads only while the ring holds less than [`QUEUED`] of sound,
//! so little waits between the writer and the speaker: when audiod is behind,
//! the pipe fills and the writer waits. With nothing in the pipe it sleeps
//! until there is, or until it is asked to stop, which a second pipe tells it
//! (#1806: it used to wake every 50 ms to look). It gives the ring back when
//! it ends (the pipe closed, or it was stopped), for the next stream to use.

use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The most sound the ring holds before the thread stops reading,
/// in seconds.
pub const QUEUED: f64 = 0.06;
/// How long it waits for the ring to drain when it holds [`QUEUED`].
const DRAIN: Duration = Duration::from_millis(2);

/// The thread reading a pipe, and the stream it answers.
pub struct Link {
    pub stream: u64,
    stop: Arc<AtomicBool>,
    /// The writing end of the pipe the thread waits on beside the sound's:
    /// closing it wakes the thread, to see `stop`.
    wake: OwnedFd,
    /// How many times the thread has woken from waiting for the pipe.
    woken: Arc<AtomicU64>,
    thread: JoinHandle<rtrb::Producer<f32>>,
}

impl Link {
    /// Read `pipe` into `ring`, `samples` a second in all, on a thread of its own.
    pub fn spawn(stream: u64, pipe: OwnedFd, ring: rtrb::Producer<f32>, samples: u32) -> Link {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (asleep, wake) = wake_pipe();
        let woken = Arc::new(AtomicU64::new(0));
        let count = woken.clone();
        let thread = std::thread::Builder::new()
            .name("sound-pipe".into())
            .spawn(move || read(pipe, asleep, ring, samples, &flag, &count))
            .expect("start a sound pipe's thread");
        Link { stream, stop, wake, woken, thread }
    }

    /// How many times the thread has woken from waiting for the pipe: not
    /// once while nothing is written.
    pub fn woken(&self) -> u64 {
        self.woken.load(Ordering::Relaxed)
    }

    /// Whether the thread has ended by itself (the pipe closed).
    pub fn ended(&self) -> bool {
        self.thread.is_finished()
    }

    /// Stop the thread and have its ring back.
    pub fn stop(self) -> rtrb::Producer<f32> {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.wake);
        self.thread.join().expect("a sound pipe's thread doesn't panic")
    }
}

/// A pipe to wake the thread with: the end it waits on, and the end whose
/// closing wakes it.
fn wake_pipe() -> (OwnedFd, OwnedFd) {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    // SAFETY: two ints for pipe(2) to fill.
    let made = unsafe { libc::pipe(fds.as_mut_ptr()) };
    assert_eq!(made, 0, "a pipe to wake a sound pipe's thread");
    // SAFETY: pipe(2) just made both, and nothing else owns them.
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

/// Sleep until `fd` is readable (or closed), or `wake`'s other end closes.
fn wait(fd: &OwnedFd, wake: &OwnedFd) {
    let mut p = [
        libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        libc::pollfd { fd: wake.as_raw_fd(), events: libc::POLLIN, revents: 0 },
    ];
    // SAFETY: two valid pollfds, for the length given.
    unsafe { libc::poll(p.as_mut_ptr(), 2, -1) };
}

fn read(
    pipe: OwnedFd,
    wake: OwnedFd,
    mut ring: rtrb::Producer<f32>,
    samples: u32,
    stop: &AtomicBool,
    woken: &AtomicU64,
) -> rtrb::Producer<f32> {
    let most = (samples as f64 * QUEUED) as usize;
    let capacity = ring.buffer().capacity();
    let mut file = std::fs::File::from(pipe.try_clone().expect("dup a sound pipe"));
    let mut buf = [0u8; 4096];
    // Bytes of a sample split across two reads.
    let mut have = 0usize;
    while !stop.load(Ordering::Relaxed) {
        if capacity - ring.slots() >= most {
            std::thread::sleep(DRAIN);
            continue;
        }
        // Either there is sound to read, the pipe closed (read says so), or
        // it's time to stop (the loop sees it).
        wait(&pipe, &wake);
        woken.fetch_add(1, Ordering::Relaxed);
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let n = match file.read(&mut buf[have..]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                log::warn!("audiod: a sound pipe: {e}");
                break;
            }
        };
        let end = have + n;
        let whole = end / 4 * 4;
        for b in buf[..whole].as_chunks::<4>().0 {
            // Room is kept above, so this only drops when the writer sends far
            // more than it said.
            let _ = ring.push(f32::from_le_bytes(*b));
        }
        buf.copy_within(whole..end, 0);
        have = end - whole;
    }
    ring
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn pipe() -> (OwnedFd, std::fs::File) {
        let mut fds = [0; 2];
        // SAFETY: two ints for pipe(2) to fill.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        use std::os::fd::FromRawFd;
        // SAFETY: pipe(2) just made both, and nothing else owns them.
        unsafe { (OwnedFd::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) }
    }

    #[test]
    fn reads_frames_split_anywhere_until_the_pipe_closes() {
        let (r, mut w) = pipe();
        let (producer, mut consumer) = rtrb::RingBuffer::new(48_000);
        let link = Link::spawn(7, r, producer, 4 * 48_000);
        let samples: Vec<f32> = (0..200).map(|i| i as f32 / 200.0).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        // Split mid-sample, as a pipe may.
        w.write_all(&bytes[..13]).unwrap();
        w.flush().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        w.write_all(&bytes[13..]).unwrap();
        drop(w);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !link.ended() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(link.ended(), "a closed pipe ends the thread");
        let _ring = link.stop();
        let got: Vec<f32> = std::iter::from_fn(|| consumer.pop().ok()).collect();
        assert_eq!(got, samples);
    }

    /// #1806: with nothing written the thread sleeps, and still stops at once.
    #[test]
    fn sleeps_while_nothing_is_written_and_still_stops() {
        let (r, w) = pipe();
        let (producer, _consumer) = rtrb::RingBuffer::new(48_000);
        let link = Link::spawn(3, r, producer, 4 * 48_000);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(link.woken(), 0, "an idle pipe's thread does not wake");
        assert!(!link.ended());
        let asked = std::time::Instant::now();
        let _ring = link.stop();
        assert!(asked.elapsed() < Duration::from_millis(40), "stopped after {:?}", asked.elapsed());
        drop(w);
    }

    #[test]
    fn keeps_little_queued_and_stops_when_asked() {
        let (r, mut w) = pipe();
        let (producer, consumer) = rtrb::RingBuffer::new(48_000);
        let link = Link::spawn(1, r, producer, 4 * 48_000);
        // A second of sound: far more than it keeps queued. Written from
        // another thread, as the pipe fills and the write waits.
        let writer = std::thread::spawn(move || {
            let bytes = vec![0u8; 48_000 * 2 * 4];
            let _ = w.write_all(&bytes);
        });
        std::thread::sleep(Duration::from_millis(100));
        let queued = consumer.slots();
        assert!(queued <= 4 * (48_000.0 * QUEUED) as usize + 1024, "queued {queued}");
        assert!(queued > 0);
        let _ring = link.stop();
        // The reader's gone, so the writer's write fails and it ends.
        drop(consumer);
        writer.join().unwrap();
    }
}
