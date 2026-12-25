//! The decoder thread: decodes tracks, converts them to the output's rate, and
//! keeps the ring full.
//!
//! The service tells it what to play ([`Cmd`]) and hears back where each track
//! begins in the stream ([`Event`]), counted in output frames since the last
//! flush. Comparing that with the frames the mixer has played tells the service
//! which track is audible, without the audio path ever waiting on it.
//!
//! Gapless: as soon as a track begins, the thread asks what follows it
//! ([`Event::Want`]), and decodes that straight on from the last frame of this
//! one, through the same resampler, so the stream has no seam.

use std::fs::File;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::UnboundedSender;

use crate::decode::Track;
use crate::output::Shared;
use crate::queue::Key;
use crate::resample::Resampler;

/// A track to play: its queue key, its open audio, and what to scale its
/// samples by (its levelling, 1 for none).
pub struct Load {
    pub key: Key,
    pub file: Input,
    pub gain: f32,
}

/// Where a track's bytes are: a file here, or (a video's sound from a Jellyfin
/// server) a file on a web server that takes Range requests.
pub enum Input {
    File(File),
    /// A file on a web server that takes Range requests, and how much of it has been
    /// read ahead.
    Url {
        url: String,
        read: httpfile::Waiting,
    },
    /// A live stream that can't seek: to start at a time, it's asked for again
    /// with query parameter `start` set to the time in 100 ns ticks. Its sound
    /// starts at `first` seconds (the stream itself doesn't say).
    Live {
        url: String,
        start: String,
        first: f64,
    },
}

impl From<File> for Input {
    fn from(f: File) -> Input {
        Input::File(f)
    }
}

impl Input {
    /// Another handle on the same bytes.
    pub fn try_clone(&self) -> std::io::Result<Input> {
        match self {
            Input::File(f) => f.try_clone().map(Input::File),
            Input::Url { url, read } => Ok(Input::Url { url: url.clone(), read: read.clone() }),
            Input::Live { url, start, first } => {
                Ok(Input::Live { url: url.clone(), start: start.clone(), first: *first })
            }
        }
    }

    /// Open it as a track.
    pub fn open(self) -> Result<Track, String> {
        self.open_at(0.0).map(|(t, _)| t)
    }

    /// Open it as a track from `at` seconds in: the track, and where it is.
    pub fn open_at(self, at: f64) -> Result<(Track, f64), String> {
        // From the top, it starts where its first sound is, not at 0.
        let seek = |mut t: Track| {
            let start = if at > t.first() { t.seek(at)? } else { t.first() };
            Ok((t, start))
        };
        match self {
            Input::File(f) => seek(Track::open(f)?),
            Input::Url { url, read } => seek(Track::open(httpfile::HttpFile::open(&url)?.watched_by(read))?),
            Input::Live { url, start, first } => {
                // Before its first sound, the stream from the top starts there.
                let first = first.max(0.0);
                let url = if at > first { with_query(&url, &start, (at * 1e7).round() as u64) } else { url };
                Ok((Track::open(httpfile::HttpStream::open(&url)?)?, at.max(first)))
            }
        }
    }
}

/// `url` with query parameter `name` set to `value`.
fn with_query(url: &str, name: &str, value: u64) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{name}={value}")
}

pub enum Cmd {
    /// Drop what's buffered and play `load` from `at` seconds.
    Start { epoch: u64, load: Load, at: f64 },
    /// `load` follows the track `after` (replacing what was said before).
    Next { epoch: u64, after: Key, load: Load },
    /// Nothing follows `after`.
    Last { epoch: u64, after: Key },
    /// Drop what's buffered and play nothing.
    Stop { epoch: u64 },
    /// Server's file `url`, open already: play from this when it's started.
    Keep { url: String, track: Track },
    /// The last server's file won't be played again: close it.
    Forget,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Track `key` is heard from output frame `frame`, `start` seconds in.
    Began { epoch: u64, key: Key, frame: u64, start: f64, duration: Option<f64> },
    /// Say what follows `after` ([`Cmd::Next`] or [`Cmd::Last`]).
    Want { epoch: u64, after: Key },
    /// Track `key` couldn't be played (or not to its end).
    Failed { epoch: u64, key: Key, error: String },
    /// The stream ends at `frame`: nothing follows.
    Finished { epoch: u64, frame: u64 },
}

enum Following {
    Unknown,
    Track(Load),
    Nothing,
}

struct Player {
    rate: u32,
    shared: Arc<Shared>,
    ring: rtrb::Producer<f32>,
    events: UnboundedSender<Event>,
    epoch: u64,
    playing: Option<(Key, Track)>,
    /// The address `playing` is read from, if a server's file.
    url: Option<String>,
    /// The last server's file played, kept open: going elsewhere in it is a
    /// request or two, but opening it again is many more, which over a home
    /// network took a second or more at each seek.
    kept: Option<(String, Track)>,
    /// The playing track's levelling, and its samples scaled by it.
    gain: f32,
    scaled: Vec<f32>,
    /// The key whose successor was asked for, when nothing is playing until it
    /// comes.
    waiting: Option<Key>,
    following: Following,
    resampler: Option<Resampler>,
    /// Output frames pushed into the ring since the flush, and the output frame
    /// where the resampler's first frame falls.
    pushed: u64,
    base: u64,
    out: Vec<f32>,
}

/// Run the decoder thread until `cmds` closes.
pub fn spawn(
    rate: u32,
    shared: Arc<Shared>,
    ring: rtrb::Producer<f32>,
    cmds: Receiver<Cmd>,
    events: UnboundedSender<Event>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("audiod-decode".into())
        .spawn(move || {
            if let Err(e) = crate::priority::raise_decoder_thread() {
                log::info!("audiod: decoder keeps its priority: {e}");
            }
            let mut p = Player {
                rate,
                shared,
                ring,
                events,
                epoch: 0,
                playing: None,
                url: None,
                kept: None,
                gain: 1.0,
                scaled: Vec::new(),
                waiting: None,
                following: Following::Unknown,
                resampler: None,
                pushed: 0,
                base: 0,
                out: Vec::new(),
            };
            p.run(cmds);
        })
        .expect("spawn the decoder thread")
}

impl Player {
    fn run(&mut self, cmds: Receiver<Cmd>) {
        loop {
            // With nothing to decode, wait for something to do.
            let cmd = if self.playing.is_none() {
                match cmds.recv() {
                    Ok(c) => Some(c),
                    Err(_) => return,
                }
            } else {
                match cmds.try_recv() {
                    Ok(c) => Some(c),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => return,
                }
            };
            if let Some(cmd) = cmd {
                self.handle_latest(cmd, &cmds);
                // A command can leave samples to play: the resampler's last ones,
                // when `Last` comes after the track has run out. Pushed now, or
                // they'd wait for a next track that never comes, and the end
                // reported with `Finished` would never be heard.
                if !self.push_out(&cmds) {
                    return;
                }
                continue;
            }
            self.decode_some();
            if !self.push_out(&cmds) {
                return;
            }
        }
    }

    /// Handle `cmd`, but for a start that another start or a stop already waits
    /// behind: seeking a server's file takes a while, and a slider dragged along a
    /// film asks for many.
    fn handle_latest(&mut self, mut cmd: Cmd, cmds: &Receiver<Cmd>) {
        while matches!(cmd, Cmd::Start { .. }) {
            match cmds.try_recv() {
                Ok(next @ (Cmd::Start { .. } | Cmd::Stop { .. })) => cmd = next,
                Ok(next) => {
                    self.handle(cmd);
                    cmd = next;
                }
                Err(_) => break,
            }
        }
        self.handle(cmd);
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Start { epoch, load, at } => {
                self.reset(epoch);
                self.begin(load, at);
            }
            Cmd::Stop { epoch } => self.reset(epoch),
            Cmd::Keep { url, track } => self.kept = Some((url, track)),
            Cmd::Forget => self.kept = None,
            Cmd::Next { epoch, after, load } if epoch == self.epoch => {
                if self.waiting == Some(after) {
                    self.waiting = None;
                    self.begin(load, 0.0);
                } else if self.playing.as_ref().is_some_and(|(k, _)| *k == after) {
                    self.following = Following::Track(load);
                }
            }
            Cmd::Last { epoch, after } if epoch == self.epoch => {
                if self.waiting == Some(after) {
                    self.waiting = None;
                    self.finish();
                } else if self.playing.as_ref().is_some_and(|(k, _)| *k == after) {
                    self.following = Following::Nothing;
                }
            }
            // About a stream that's been dropped since.
            Cmd::Next { .. } | Cmd::Last { .. } => {}
        }
    }

    /// Drop everything buffered, decoded or planned.
    fn reset(&mut self, epoch: u64) {
        self.epoch = epoch;
        if let (Some((_, track)), Some(url)) = (self.playing.take(), self.url.take()) {
            self.kept = Some((url, track));
        }
        self.waiting = None;
        self.following = Following::Unknown;
        self.resampler = None;
        self.out.clear();
        self.pushed = 0;
        self.base = 0;
        self.shared.flush.store(true, Ordering::Release);
        // The mixer drops the ring on its next call; wait for it, but not forever
        // (an output that's stopped calling will drop it whenever it starts).
        let deadline = Instant::now() + Duration::from_secs(1);
        while self.shared.flush.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Start decoding `load` from `at` seconds, straight after what's pushed.
    fn begin(&mut self, load: Load, at: f64) {
        let (key, gain) = (load.key, load.gain);
        let url = if let Input::Url { url, .. } = &load.file { Some(url.clone()) } else { None };
        let kept = self.kept.take().filter(|(u, _)| Some(u) == url.as_ref());
        let there = kept.and_then(|(_, mut track)| {
            let start = track.seek(at.max(track.first())).ok()?;
            Some((track, start))
        });
        let opened = there.map_or_else(|| load.file.open_at(at), Ok);
        match opened {
            Ok((track, start)) => {
                // A track at another rate needs another resampler: finish the old one.
                if !self.resampler.as_ref().is_some_and(|r| r.converts(track.rate(), self.rate)) {
                    if let Some(mut old) = self.resampler.take() {
                        old.finish(&mut self.out);
                    }
                    self.resampler = Some(Resampler::new(track.rate(), self.rate));
                    self.base = self.written();
                }
                let r = self.resampler.as_ref().expect("made above");
                let frame = self.base + r.output_frame(r.taken());
                let duration = track.duration();
                self.playing = Some((key, track));
                self.url = url;
                self.gain = gain;
                self.following = Following::Unknown;
                self.send(Event::Began { epoch: self.epoch, key, frame, start, duration });
                self.send(Event::Want { epoch: self.epoch, after: key });
            }
            Err(error) => {
                self.send(Event::Failed { epoch: self.epoch, key, error });
                self.waiting = Some(key);
                self.send(Event::Want { epoch: self.epoch, after: key });
            }
        }
    }

    /// Output frames made since the flush: pushed, and waiting to be.
    fn written(&self) -> u64 {
        self.pushed + (self.out.len() / 2) as u64
    }

    /// Decode the next piece of the playing track into `out`, or move on at its end.
    fn decode_some(&mut self) {
        let Some((key, track)) = &mut self.playing else { return };
        let key = *key;
        match track.frames() {
            Ok(Some(frames)) => {
                if let Some(r) = &mut self.resampler {
                    if self.gain == 1.0 {
                        r.process(frames, &mut self.out);
                    } else {
                        crate::gain::apply(frames, self.gain, &mut self.scaled);
                        r.process(&self.scaled, &mut self.out);
                    }
                }
            }
            Ok(None) => self.ended(),
            Err(error) => {
                self.send(Event::Failed { epoch: self.epoch, key, error });
                self.ended();
            }
        }
    }

    /// The playing track is done: go on to what follows.
    fn ended(&mut self) {
        let Some((key, _)) = self.playing.take() else { return };
        match std::mem::replace(&mut self.following, Following::Unknown) {
            Following::Track(load) => self.begin(load, 0.0),
            Following::Nothing => self.finish(),
            Following::Unknown => self.waiting = Some(key),
        }
    }

    /// The stream ends: flush the resampler and say where.
    fn finish(&mut self) {
        if let Some(mut r) = self.resampler.take() {
            r.finish(&mut self.out);
        }
        let frame = self.written();
        self.send(Event::Finished { epoch: self.epoch, frame });
    }

    /// Move `out` into the ring, waiting for room. Commands that arrive meanwhile
    /// are handled; one that drops the stream ends the wait. False when the
    /// service has gone.
    fn push_out(&mut self, cmds: &Receiver<Cmd>) -> bool {
        let mut done = 0;
        while done < self.out.len() {
            let room = self.ring.slots() & !1;
            if room == 0 {
                match cmds.recv_timeout(Duration::from_millis(5)) {
                    Ok(cmd) => {
                        let epoch = self.epoch;
                        self.handle_latest(cmd, cmds);
                        if self.epoch != epoch {
                            return true; // `out` belonged to the dropped stream
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return false,
                }
                continue;
            }
            let n = room.min(self.out.len() - done);
            let (pushed, _) = self.ring.push_partial_slice(&self.out[done..done + n]);
            done += pushed.len();
            self.pushed += (pushed.len() / 2) as u64;
        }
        self.out.clear();
        true
    }

    fn send(&self, e: Event) {
        let _ = self.events.send(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::wav;
    use crate::output;
    use std::sync::atomic::AtomicBool;

    /// The decoder thread with a mixer pulled as fast as it fills.
    struct Rig {
        cmds: std::sync::mpsc::Sender<Cmd>,
        events: tokio::sync::mpsc::UnboundedReceiver<Event>,
        shared: Arc<Shared>,
        stop: Arc<AtomicBool>,
        /// The loudest sample the mixer has played, as `f32` bits.
        peak: Arc<std::sync::atomic::AtomicU32>,
    }

    impl Rig {
        fn new() -> Rig {
            let shared = Shared::new(1.0);
            let (producer, mut mixer) = output::ring(48_000, shared.clone());
            let (cmds, rx) = std::sync::mpsc::channel();
            let (tx, events) = tokio::sync::mpsc::unbounded_channel();
            spawn(48_000, shared.clone(), producer, rx, tx);
            let stop = Arc::new(AtomicBool::new(false));
            let peak = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let (s, pk) = (stop.clone(), peak.clone());
            std::thread::spawn(move || {
                let mut buf = vec![0.0; 2 * 4096];
                while !s.load(Ordering::Relaxed) {
                    mixer.fill(&mut buf, 2);
                    let loudest =
                        buf.iter().fold(f32::from_bits(pk.load(Ordering::Relaxed)), |m, v| m.max(v.abs()));
                    pk.store(loudest.to_bits(), Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            Rig { cmds, events, shared, stop, peak }
        }

        fn next(&mut self) -> Event {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Ok(e) = self.events.try_recv() {
                    return e;
                }
                assert!(Instant::now() < deadline, "no event");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    fn began(key: Key, frame: u64) -> Event {
        Event::Began { epoch: 1, key, frame, start: 0.0, duration: None }
    }

    fn no_duration(e: Event) -> Event {
        match e {
            Event::Began { epoch, key, frame, start, .. } => {
                Event::Began { epoch, key, frame, start, duration: None }
            }
            e => e,
        }
    }

    #[test]
    fn a_tracks_gain_scales_what_it_plays() {
        // The test tone peaks at 8000 of 32768.
        let tone = 8000.0 / 32768.0;
        for gain in [1.0, 0.5] {
            let mut rig = Rig::new();
            rig.cmds
                .send(Cmd::Start {
                    epoch: 1,
                    load: Load { key: 1, file: wav(48_000, 2, 0.3).into(), gain },
                    at: 0.0,
                })
                .unwrap();
            rig.cmds.send(Cmd::Last { epoch: 1, after: 1 }).unwrap();
            while !matches!(rig.next(), Event::Finished { .. }) {}
            // Let the mixer play what's left in the ring.
            std::thread::sleep(Duration::from_millis(400));
            let peak = f32::from_bits(rig.peak.load(Ordering::Relaxed));
            assert!((peak - tone * gain).abs() < 0.01, "gain {gain}: peak {peak}, want {}", tone * gain);
        }
    }

    #[test]
    fn tracks_join_on_the_exact_frame_even_across_rates() {
        let mut rig = Rig::new();
        rig.cmds
            .send(Cmd::Start {
                epoch: 1,
                load: Load { key: 1, file: wav(8000, 1, 1.0).into(), gain: 1.0 },
                at: 0.0,
            })
            .unwrap();
        assert_eq!(no_duration(rig.next()), began(1, 0));
        assert_eq!(rig.next(), Event::Want { epoch: 1, after: 1 });
        // The same rate: one continuous stream through the resampler.
        rig.cmds
            .send(Cmd::Next {
                epoch: 1,
                after: 1,
                load: Load { key: 2, file: wav(8000, 2, 1.0).into(), gain: 1.0 },
            })
            .unwrap();
        assert_eq!(no_duration(rig.next()), began(2, 48_000));
        assert_eq!(rig.next(), Event::Want { epoch: 1, after: 2 });
        // Another rate: a new resampler, starting exactly where the last one ended.
        rig.cmds
            .send(Cmd::Next {
                epoch: 1,
                after: 2,
                load: Load { key: 3, file: wav(44_100, 2, 0.5).into(), gain: 1.0 },
            })
            .unwrap();
        assert_eq!(no_duration(rig.next()), began(3, 96_000));
        assert_eq!(rig.next(), Event::Want { epoch: 1, after: 3 });
        rig.cmds.send(Cmd::Last { epoch: 1, after: 3 }).unwrap();
        assert_eq!(rig.next(), Event::Finished { epoch: 1, frame: 120_000 });
        // Every frame reaches the mixer: no more, no fewer.
        let deadline = Instant::now() + Duration::from_secs(10);
        while rig.shared.since_flush() < 120_000 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(rig.shared.since_flush(), 120_000);
    }

    #[test]
    fn the_end_is_heard_when_told_after_the_track_ran_out() {
        // audiod says nothing follows only after the track has been decoded to its
        // end (a short track, a busy service). The resampler's last frames still
        // reach the mixer, up to the frame `Finished` gives: 0.2 s at 8 kHz is
        // 9600 frames at 48 kHz.
        let mut rig = Rig::new();
        rig.cmds
            .send(Cmd::Start {
                epoch: 1,
                load: Load { key: 1, file: wav(8000, 1, 0.2).into(), gain: 1.0 },
                at: 0.0,
            })
            .unwrap();
        assert_eq!(no_duration(rig.next()), began(1, 0));
        assert_eq!(rig.next(), Event::Want { epoch: 1, after: 1 });
        // Let the decoder run out and the mixer play all it was given.
        let mut last = u64::MAX;
        let deadline = Instant::now() + Duration::from_secs(10);
        while rig.shared.since_flush() != last && Instant::now() < deadline {
            last = rig.shared.since_flush();
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(last > 0 && last < 9600, "played all but the resampler's last frames: {last}");
        rig.cmds.send(Cmd::Last { epoch: 1, after: 1 }).unwrap();
        assert_eq!(rig.next(), Event::Finished { epoch: 1, frame: 9600 });
        let deadline = Instant::now() + Duration::from_secs(10);
        while rig.shared.since_flush() < 9600 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(rig.shared.since_flush(), 9600, "the last frames were played too");
    }

    #[test]
    fn a_bad_track_is_reported_and_the_next_one_plays() {
        let mut rig = Rig::new();
        let junk = {
            use std::io::{Seek, Write};
            let mut f = wav(8000, 1, 0.1);
            f.set_len(0).unwrap();
            f.write_all(&[1; 999]).unwrap();
            f.rewind().unwrap();
            f
        };
        rig.cmds
            .send(Cmd::Start { epoch: 1, load: Load { key: 1, file: junk.into(), gain: 1.0 }, at: 0.0 })
            .unwrap();
        assert!(matches!(rig.next(), Event::Failed { key: 1, .. }));
        assert_eq!(rig.next(), Event::Want { epoch: 1, after: 1 });
        rig.cmds
            .send(Cmd::Next {
                epoch: 1,
                after: 1,
                load: Load { key: 2, file: wav(8000, 1, 0.5).into(), gain: 1.0 },
            })
            .unwrap();
        assert_eq!(no_duration(rig.next()), began(2, 0));
    }

    #[test]
    fn starting_again_drops_the_old_stream_and_seeks() {
        let mut rig = Rig::new();
        rig.cmds
            .send(Cmd::Start {
                epoch: 1,
                load: Load { key: 1, file: wav(8000, 1, 3.0).into(), gain: 1.0 },
                at: 0.0,
            })
            .unwrap();
        assert_eq!(no_duration(rig.next()), began(1, 0));
        assert_eq!(rig.next(), Event::Want { epoch: 1, after: 1 });
        rig.cmds
            .send(Cmd::Start {
                epoch: 2,
                load: Load { key: 1, file: wav(8000, 1, 3.0).into(), gain: 1.0 },
                at: 2.0,
            })
            .unwrap();
        assert_eq!(
            no_duration(rig.next()),
            Event::Began { epoch: 2, key: 1, frame: 0, start: 2.0, duration: None }
        );
        assert_eq!(rig.next(), Event::Want { epoch: 2, after: 1 });
        // A late answer about the dropped stream changes nothing.
        rig.cmds.send(Cmd::Last { epoch: 1, after: 1 }).unwrap();
        rig.cmds.send(Cmd::Last { epoch: 2, after: 1 }).unwrap();
        // One second was left after the seek.
        assert_eq!(rig.next(), Event::Finished { epoch: 2, frame: 48_000 });
    }

    /// Serve `body` with no length to each request, as a live stream: the
    /// address, and the request lines seen.
    fn serve_live(body: Vec<u8>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/Audio/1/stream.wav?api_key=k", listener.local_addr().unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                s.lock().unwrap().push(first.trim_end().to_owned());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim_end().is_empty() {
                        break;
                    }
                }
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(&body);
            }
        });
        (url, seen)
    }

    #[test]
    fn a_live_stream_starts_at_a_time_by_asking_again() {
        // A second of tone as a Jellyfin server converts sound: MP3 from
        // ffmpeg writing to a pipe, ID3 tags and all.
        let body = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/tone.mp3")).unwrap();
        let (url, seen) = serve_live(body);
        let live = Input::Live { url, start: "StartTimeTicks".into(), first: 0.0 };
        let (mut t, at) = live.try_clone().unwrap().open_at(0.0).unwrap();
        assert_eq!(at, 0.0);
        assert_eq!(t.rate(), 48_000);
        let mut frames = 0;
        while let Some(f) = t.frames().unwrap() {
            frames += f.len() / 2;
        }
        assert!((47_000..50_000).contains(&frames), "about a second: {frames}");
        let (_, at) = live.open_at(2.5).unwrap();
        assert_eq!(at, 2.5, "it starts where it was asked for, not seeking");
        let seen = seen.lock().unwrap();
        assert!(seen[0].starts_with("GET /Audio/1/stream.wav?api_key=k HTTP"), "{seen:?}");
        assert!(
            seen[1].starts_with("GET /Audio/1/stream.wav?api_key=k&StartTimeTicks=25000000 HTTP"),
            "{seen:?}"
        );
    }

    #[test]
    fn a_live_stream_that_says_its_length_is_nothing_plays() {
        // What a Jellyfin server sends of an MP3 it's still making: its header has
        // room for the length, filled in at the end.
        let body =
            std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/tone-unfinished.mp3")).unwrap();
        let (url, _) = serve_live(body);
        let live = Input::Live { url, start: "StartTimeTicks".into(), first: 0.0 };
        let (mut t, _) = live.open_at(0.0).unwrap();
        assert_eq!(t.duration(), None, "it isn't known");
        let mut frames = 0;
        while let Some(f) = t.frames().unwrap() {
            frames += f.len() / 2;
        }
        assert!((47_000..51_000).contains(&frames), "about a second: {frames}");
    }

    #[test]
    fn a_films_sound_starts_where_it_says() {
        let film = concat!(env!("CARGO_MANIFEST_DIR"), "/../videod/testdata/late-sound.mkv");
        let file = || Input::File(File::open(film).unwrap());
        let (_, at) = file().open_at(0.0).unwrap();
        assert!((at - 0.479).abs() < 0.002, "from the top, it starts at its first sound: {at}");
        let (_, at) = file().open_at(1.0).unwrap();
        assert_eq!(at, 1.0);
    }

    #[test]
    fn a_live_stream_before_its_first_sound_starts_from_the_top() {
        let body = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/tone.mp3")).unwrap();
        let (url, seen) = serve_live(body);
        let live = Input::Live { url, start: "StartTimeTicks".into(), first: 0.5 };
        let (_, at) = live.try_clone().unwrap().open_at(0.2).unwrap();
        assert_eq!(at, 0.5);
        let (_, at) = live.open_at(1.0).unwrap();
        assert_eq!(at, 1.0);
        let seen = seen.lock().unwrap();
        assert!(!seen[0].contains("StartTimeTicks"), "{seen:?}");
        assert!(seen[1].contains("StartTimeTicks=10000000"), "{seen:?}");
    }
}
