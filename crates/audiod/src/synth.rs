//! synthd's sound: a pipe of stereo `f32` frames (see
//! `protocol::audio::SynthOpened`), read by a thread of its own into the
//! mixer's synth ring.
//!
//! The thread reads only while the ring holds less than [`QUEUED`] of sound,
//! so little waits between synthd and the speaker: when audiod is behind, the
//! pipe fills and synthd's writer waits. It checks every [`POLL`] whether it
//! has been asked to stop, and gives the ring back when it ends (the pipe
//! closed, or it was stopped), for the next `synth` to use.

use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The most sound the ring holds from synthd before the thread stops reading,
/// in seconds.
pub const QUEUED: f64 = 0.06;
/// How long the thread waits for the pipe before looking at `stop` again.
const POLL: Duration = Duration::from_millis(50);
/// How long it waits for the ring to drain when it holds [`QUEUED`].
const DRAIN: Duration = Duration::from_millis(2);

/// The thread reading synthd's pipe, and the `synth` stream it answers.
pub struct Link {
    pub stream: u64,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<rtrb::Producer<f32>>,
}

impl Link {
    /// Read `pipe` into `ring`, at `rate` Hz, on a thread of its own.
    pub fn spawn(stream: u64, pipe: OwnedFd, ring: rtrb::Producer<f32>, rate: u32) -> Link {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("synth-pipe".into())
            .spawn(move || read(pipe, ring, rate, &flag))
            .expect("start the synth pipe thread");
        Link { stream, stop, thread }
    }

    /// Whether the thread has ended by itself (the pipe closed).
    pub fn ended(&self) -> bool {
        self.thread.is_finished()
    }

    /// Stop the thread and have its ring back.
    pub fn stop(self) -> rtrb::Producer<f32> {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().expect("the synth pipe thread doesn't panic")
    }
}

/// Wait up to `timeout` for `fd` to be readable (or closed).
fn readable(fd: &OwnedFd, timeout: Duration) -> bool {
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd, for the length given.
    let n = unsafe { libc::poll(&mut p, 1, timeout.as_millis() as libc::c_int) };
    n > 0
}

fn read(pipe: OwnedFd, mut ring: rtrb::Producer<f32>, rate: u32, stop: &AtomicBool) -> rtrb::Producer<f32> {
    // Frames of four: the effects' stereo and the alarms'.
    let most = 4 * (rate as f64 * QUEUED) as usize;
    let capacity = ring.buffer().capacity();
    let mut file = std::fs::File::from(pipe.try_clone().expect("dup the synth pipe"));
    let mut buf = [0u8; 4096];
    // Bytes of a sample split across two reads.
    let mut have = 0usize;
    while !stop.load(Ordering::Relaxed) {
        if capacity - ring.slots() >= most {
            std::thread::sleep(DRAIN);
            continue;
        }
        if !readable(&pipe, POLL) {
            continue;
        }
        let n = match file.read(&mut buf[have..]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                log::warn!("audiod: synthd's pipe: {e}");
                break;
            }
        };
        let end = have + n;
        let whole = end / 4 * 4;
        for b in buf[..whole].as_chunks::<4>().0 {
            // Room is kept above, so this only drops when synthd sends far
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
        let link = Link::spawn(7, r, producer, 48_000);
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

    #[test]
    fn keeps_little_queued_and_stops_when_asked() {
        let (r, mut w) = pipe();
        let (producer, consumer) = rtrb::RingBuffer::new(48_000);
        let link = Link::spawn(1, r, producer, 48_000);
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
