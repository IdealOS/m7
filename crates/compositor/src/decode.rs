//! Decoding images off the frame loop's thread.
//!
//! A blob arriving for an image node used to be decoded where it arrived, on the
//! thread that draws: a grid of 120 thumbnails held the Pi 4's compositor for over
//! a second, then uploaded all 120 to the GPU in one 0.4 s frame (Spike J). Now
//! [`Decodes::start`] hands the bytes to a few worker threads, the frame loop picks
//! up what's finished each frame with [`Decodes::poll`], and [`Decodes::take`] gives
//! out only a couple of megabytes of new pixels a frame, which the renderer uploads
//! as it first draws them. Until then an image node shows its placeholder.
//!
//! A decode nobody shows any more is cancelled ([`Decodes::retain`]): skipped if it
//! hasn't started, and its pixels thrown away if it has.

use std::collections::{HashMap, VecDeque};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::image::{Decoded, Image};

/// Most bytes of newly decoded pixels handed out a frame (and so uploaded to the
/// GPU in one frame): five 256-pixel thumbnails. A bigger image still goes, alone.
/// The Pi 4 uploads about 100 MB a second, so this adds about 15 ms to a frame
/// while a grid fills in: 120 thumbnails in a 3440x1440 window show over 25
/// frames, about 1.5 s, at 48 ms a frame (one 0.5–0.7 s frame after a 1.2–1.6 s
/// stall when they were decoded and uploaded at once). 1 MB took 2.4 s at 42 ms a
/// frame, 4 MB 1.1 s at 63 ms.
pub const UPLOAD_BYTES: usize = 2 * 1024 * 1024;
/// Most newly decoded images handed out a frame, however small: each upload costs
/// a texture and a bind group as well as its bytes.
pub const MAX_UPLOADS: usize = 16;
/// Pictures bigger than this are uploaded this much a frame, a strip of rows at a
/// time, before they're shown, where the backend does that
/// ([`crate::desktop::Desktop::set_strip_uploads`]): a 12 MP photo (48 MB) written
/// whole held every frame on a Pi 4 for 236 ms (#373).
pub const STRIP_BYTES: usize = 2 * 1024 * 1024;

/// Who an image is for: the apps whose fetch of the blob came back (`None` is a
/// system window).
pub type Apps = Vec<Option<String>>;

/// Decoded pixels ready to show, with the apps they were fetched for.
pub struct Ready {
    pub hash: String,
    pub image: Arc<Image>,
    /// The picture's own size, upright, however big `image` is.
    pub natural: (u32, u32),
    /// Whether it could be decoded bigger (shown bigger later).
    pub can_grow: bool,
    pub apps: Apps,
}

/// One blob being decoded, or decoded and waiting its turn.
struct Pending {
    apps: Apps,
    cancel: Arc<AtomicBool>,
    image: Option<Decoded>,
}

/// Images being decoded for the desktop, by blob hash.
pub struct Decodes {
    pool: Pool,
    pending: HashMap<String, Pending>,
    /// Decoded ones, oldest first, waiting to be taken.
    ready: VecDeque<String>,
    /// Ones that couldn't be decoded, and for which apps, waiting to be taken.
    failed: Vec<(String, Apps)>,
}

impl Default for Decodes {
    fn default() -> Self {
        Decodes::new(default_threads())
    }
}

/// Workers for this machine: half the cores the frame loop leaves, one to three.
/// On the Pi 4 that's one. One worker decodes about 100 256-pixel thumbnails a
/// second there, as fast as [`UPLOAD_BYTES`] lets them be shown; more finished no
/// sooner and slowed the frames while they ran (three: 65–98 ms a frame against
/// 43–62 for the first five), the frame loop and the GPU driver needing the cores.
fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get().saturating_sub(1)) / 2).clamp(1, 3)
}

impl Decodes {
    /// Decodes on up to `threads` workers, started when first needed.
    pub fn new(threads: usize) -> Decodes {
        Decodes {
            pool: Pool::new(threads),
            pending: HashMap::new(),
            ready: VecDeque::new(),
            failed: Vec::new(),
        }
    }

    /// Decode blob `hash`'s `bytes` for `app`, to show at `need` pixels (or as big
    /// as it can be: see [`crate::image::decode_for`]). If it's being decoded
    /// already (for another app, or this one again), `app` waits for the same
    /// pixels.
    pub fn start(&mut self, hash: &str, app: Option<String>, bytes: Vec<u8>, need: Option<(u32, u32)>) {
        if let Some(p) = self.pending.get_mut(hash) {
            if !p.apps.contains(&app) {
                p.apps.push(app);
            }
            return;
        }
        let cancel = self.pool.decode(hash.to_owned(), bytes, need);
        self.pending.insert(hash.to_owned(), Pending { apps: vec![app], cancel, image: None });
    }

    /// Decode on `threads` workers, if they haven't started yet (they start
    /// with the first image). Returns whether it took.
    pub fn set_threads(&mut self, threads: usize) -> bool {
        let idle = self.pool.workers.is_none();
        if idle {
            self.pool.threads = threads.max(1);
        }
        idle
    }

    /// Whether any image is being decoded or waiting to be taken.
    pub fn busy(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Whether blob `hash` is being decoded or waiting to be taken.
    pub fn has(&self, hash: &str) -> bool {
        self.pending.contains_key(hash)
    }

    /// Collect what the workers have finished, without waiting. Failures are
    /// logged and kept for [`Decodes::take_failed`].
    pub fn poll(&mut self) {
        while let Some(done) = self.pool.try_recv() {
            self.finished(done);
        }
    }

    fn finished(&mut self, done: Done) {
        // Cancelled since, or decoded twice (cancelled, then started again before
        // the first decode noticed): only the first result counts.
        let Some(p) = self.pending.get_mut(&done.hash).filter(|p| p.image.is_none()) else { return };
        match done.result {
            Ok(image) => {
                // A second decode of it that's still queued is skipped.
                p.cancel.store(true, Ordering::Relaxed);
                p.image = Some(image);
                self.ready.push_back(done.hash);
            }
            Err(e) => {
                log::warn!("image {}: {e}", done.hash.get(..12).unwrap_or(&done.hash));
                if let Some(p) = self.pending.remove(&done.hash) {
                    self.failed.push((done.hash, p.apps));
                }
            }
        }
    }

    /// The blobs that couldn't be decoded since this was last called, each with
    /// the apps it was for.
    pub fn take_failed(&mut self) -> Vec<(String, Apps)> {
        std::mem::take(&mut self.failed)
    }

    /// Wait up to `timeout` for every decode in flight to finish (for tools and
    /// tests that want what a settled screen shows). Returns whether they did.
    pub fn wait(&mut self, timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        while self.pending.values().any(|p| p.image.is_none()) {
            let left = until.saturating_duration_since(Instant::now());
            match self.pool.recv_timeout(left) {
                Some(done) => self.finished(done),
                None => return false,
            }
        }
        true
    }

    /// The decoded images to show this frame, oldest first: as many as fit in
    /// `bytes` and `count`, and always the first one ready.
    pub fn take(&mut self, mut bytes: usize, count: usize) -> Vec<Ready> {
        let mut out = Vec::new();
        while out.len() < count
            && let Some(hash) = self.ready.front()
        {
            let size =
                self.pending.get(hash).and_then(|p| p.image.as_ref()).map_or(0, |d| d.image.rgba.len());
            if !out.is_empty() && size > bytes {
                break;
            }
            bytes = bytes.saturating_sub(size);
            let hash = self.ready.pop_front().expect("looked at");
            if let Some(Pending { apps, image: Some(d), .. }) = self.pending.remove(&hash) {
                out.push(Ready { hash, image: d.image, natural: d.natural, can_grow: d.can_grow, apps });
            }
        }
        out
    }

    /// Every decoded image, whatever the frame's budget (for tools and tests).
    pub fn take_all(&mut self) -> Vec<Ready> {
        self.take(usize::MAX, usize::MAX)
    }

    /// Cancel the decodes of blobs `wanted` says no longer are: one not started
    /// is skipped, and one under way is thrown away when it's done.
    pub fn retain(&mut self, mut wanted: impl FnMut(&str) -> bool) {
        self.pending.retain(|hash, p| {
            let keep = wanted(hash);
            if !keep {
                p.cancel.store(true, Ordering::Relaxed);
            }
            keep
        });
        self.ready.retain(|hash| self.pending.contains_key(hash));
    }
}

/// A blob to decode, unless it's cancelled first.
struct Job {
    hash: String,
    bytes: Vec<u8>,
    need: Option<(u32, u32)>,
    cancel: Arc<AtomicBool>,
}

/// A worker's answer.
struct Done {
    hash: String,
    result: Result<Decoded, String>,
}

/// Worker threads sharing one queue of jobs. They start with the first job, and
/// end when the pool is dropped (each finishing the decode it's on).
struct Pool {
    threads: usize,
    workers: Option<(mpsc::Sender<Job>, mpsc::Receiver<Done>)>,
}

impl Pool {
    fn new(threads: usize) -> Pool {
        Pool { threads: threads.max(1), workers: None }
    }

    /// Queue `bytes` for decoding. Returns the flag that cancels it.
    fn decode(&mut self, hash: String, bytes: Vec<u8>, need: Option<(u32, u32)>) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (jobs, _) = self.workers.get_or_insert_with(|| spawn(self.threads));
        // The workers outlive the pool's end of the queue, so this can't fail
        // unless every one of them has gone, which `spawn` logs.
        let _ = jobs.send(Job { hash, bytes, need, cancel: cancel.clone() });
        cancel
    }

    fn try_recv(&self) -> Option<Done> {
        self.workers.as_ref()?.1.try_recv().ok()
    }

    fn recv_timeout(&self, timeout: Duration) -> Option<Done> {
        self.workers.as_ref()?.1.recv_timeout(timeout).ok()
    }
}

/// Start `n` decoding threads on one queue.
fn spawn(n: usize) -> (mpsc::Sender<Job>, mpsc::Receiver<Done>) {
    let (jobs_tx, jobs) = mpsc::channel::<Job>();
    let (done_tx, done) = mpsc::channel::<Done>();
    let jobs = Arc::new(Mutex::new(jobs));
    for i in 0..n {
        let (jobs, done_tx) = (jobs.clone(), done_tx.clone());
        let spawned = std::thread::Builder::new().name(format!("decode-{i}")).spawn(move || {
            loop {
                // One worker waits on the queue at a time; the others wait for it.
                let job = match jobs.lock().map(|q| q.recv()) {
                    Ok(Ok(job)) => job,
                    _ => return,
                };
                if job.cancel.load(Ordering::Relaxed) {
                    continue;
                }
                // A decoder bug in a bad file costs that image, not the worker.
                let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                    crate::image::decode_for(&job.bytes, job.need)
                }))
                .unwrap_or_else(|_| Err("the decoder panicked".into()));
                drop(job.bytes);
                if done_tx.send(Done { hash: job.hash, result }).is_err() {
                    return;
                }
            }
        });
        if let Err(e) = spawned {
            log::warn!("decode: couldn't start a worker: {e}");
        }
    }
    (jobs_tx, done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG `w` by `h`, all one grey.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![128; (w * h) as usize]).unwrap();
        out
    }

    fn hash(i: usize) -> String {
        format!("{i:064x}")
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn images_decode_on_workers_and_come_back_with_their_apps() {
        let mut d = Decodes::new(2);
        d.start(&hash(1), Some("a".into()), png(4, 2), None);
        d.start(&hash(1), Some("b".into()), png(4, 2), None);
        d.start(&hash(1), Some("a".into()), png(4, 2), None);
        assert!(d.busy() && d.has(&hash(1)));
        assert!(d.wait(WAIT));
        let ready = d.take_all();
        assert_eq!(ready.len(), 1, "decoded once for both apps");
        assert_eq!((ready[0].image.width, ready[0].image.height), (4, 2));
        assert_eq!(ready[0].apps, [Some("a".to_owned()), Some("b".to_owned())]);
        assert!(!d.busy());
    }

    #[test]
    fn a_frame_takes_only_its_upload_budget() {
        let mut d = Decodes::new(3);
        // 64x64 RGBA is 16 KB; 20 of them is 320 KB.
        for i in 0..20 {
            d.start(&hash(i), None, png(64, 64), None);
        }
        assert!(d.wait(WAIT));
        let per = 64 * 64 * 4;
        assert_eq!(d.take(per * 5, MAX_UPLOADS).len(), 5, "by bytes");
        assert_eq!(d.take(usize::MAX, 4).len(), 4, "by count");
        assert_eq!(d.take(per - 1, MAX_UPLOADS).len(), 1, "the first always goes, however big");
        assert_eq!(d.take(0, MAX_UPLOADS).len(), 1);
        let mut frames = 0;
        let mut taken = 11;
        while d.busy() {
            let got = d.take(UPLOAD_BYTES, 3);
            assert!(!got.is_empty() && got.len() <= 3);
            taken += got.len();
            frames += 1;
        }
        assert_eq!((taken, frames), (20, 3), "the rest over three frames");
    }

    #[test]
    fn cancelled_decodes_are_skipped_or_thrown_away() {
        let mut d = Decodes::new(1);
        for i in 0..50 {
            d.start(&hash(i), None, png(256, 256), None);
        }
        // Cancel all but two, most likely before the one worker gets to them.
        d.retain(|h| h == hash(0) || h == hash(49));
        assert!(d.has(&hash(0)) && !d.has(&hash(1)));
        assert!(d.wait(WAIT));
        let mut got: Vec<String> = d.take_all().into_iter().map(|r| r.hash).collect();
        got.sort();
        assert_eq!(got, [hash(0), hash(49)]);
        // Whatever else the worker finished is thrown away as it comes.
        std::thread::sleep(Duration::from_millis(50));
        d.poll();
        assert!(!d.busy() && d.take_all().is_empty());
    }

    #[test]
    fn a_decode_cancelled_and_started_again_counts_once() {
        let mut d = Decodes::new(1);
        d.start(&hash(7), None, png(8, 8), None);
        d.retain(|_| false);
        d.start(&hash(7), Some("a".into()), png(8, 8), None);
        assert!(d.wait(WAIT));
        let ready = d.take_all();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].apps, [Some("a".to_owned())]);
        std::thread::sleep(Duration::from_millis(50));
        d.poll();
        assert!(!d.busy(), "the second result, if any, is dropped");
    }

    #[test]
    fn a_failed_decode_is_dropped() {
        let mut d = Decodes::new(1);
        d.start(&hash(2), None, b"not an image".to_vec(), None);
        assert!(d.wait(WAIT));
        assert!(!d.busy() && d.take_all().is_empty());
    }
}
