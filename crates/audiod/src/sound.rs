//! A video's sound: its own decoder thread ([`Voice`]) playing into the mixer's
//! second voice, steered by videod with `sound_set`, and its clock told back.
//!
//! The clock is told as pairs: a moment in the sound, and the moment it's heard.
//! Each callback the mixer notes what it had played and when, and the output's
//! latency, so "the frame played up to then is heard at that time plus the
//! latency" is exact even when the ring runs dry. A pair is sent when what it
//! says moves away from what the last one said (a dry spell, a resume), when it
//! moves on after a dry spell, and once a second besides; between them, the
//! sound plays at its rate.
//!
//! A server's file paused at a new place is decoded from there all the same, held
//! still by the mixer: it's read ahead while it waits, so that it doesn't start with
//! nothing in hand. How much has been read is told too ([`SoundEvent::Ahead`]).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use protocol::audio::{SoundEvent, monotonic_ns};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::output::Shared;
use crate::player::{self, Cmd, Event, Input, Load};

/// A position this close (seconds) to where the sound is plays or pauses it
/// there, rather than decoding again from it.
pub const NEAR: f64 = 0.1;
/// How far (seconds) the sound may drift from what was last said before it's
/// said again.
const DRIFT: f64 = 0.002;
/// How often the clock is said while playing, whether it drifted or not.
const EVERY: Duration = Duration::from_secs(1);
/// How often at most how much is read ahead is said, waiting to play.
const AHEAD_EVERY: Duration = Duration::from_millis(100);

/// The video sound's decoder thread, and how to reach it.
pub struct Voice {
    pub shared: Arc<Shared>,
    pub cmds: std::sync::mpsc::Sender<Cmd>,
}

impl Voice {
    /// Start a decoder thread for `rate` Hz output, pushing into `ring`: the
    /// voice, and what its thread says.
    pub fn spawn(
        rate: u32,
        shared: Arc<Shared>,
        ring: rtrb::Producer<f32>,
    ) -> (Voice, UnboundedReceiver<Event>) {
        let (cmds, cmd_rx) = std::sync::mpsc::channel();
        let (event_tx, events) = tokio::sync::mpsc::unbounded_channel();
        player::spawn(rate, shared.clone(), ring, cmd_rx, event_tx);
        (Voice { shared, cmds }, events)
    }
}

/// One video's sound.
pub struct Sound {
    /// The `sound` request whose stream it answers.
    pub stream: u64,
    pub id: String,
    file: Input,
    pub duration: Option<f64>,
    /// Bumped by every start and stop, so the decoder's stale events are ignored.
    epoch: u64,
    playing: bool,
    /// The decoder is running (started, not stopped or at its end).
    started: bool,
    /// Where decoding began: its output frame and seconds into the sound.
    mark: Option<(u64, f64)>,
    /// Where the decoded sound ends, once it does.
    finished_at: Option<u64>,
    /// Where it is when not playing.
    hold: f64,
    /// A callback at or before this ([`monotonic_ns`]) predates the last start or
    /// resume: its clock doesn't count.
    fresh_after: u64,
    /// The last clock said, and when.
    said: Option<(SoundEvent, Instant)>,
    /// The part last said to be read ahead, after which set, and when.
    said_ahead: Option<(f64, u64, Instant)>,
    /// The last two said it was at the same position, playing: whoever heard them
    /// takes it to have run dry until it's told otherwise.
    still: bool,
    /// The last `sound_set`'s `seq`, echoed in each clock.
    seq: u64,
}

impl Sound {
    /// `file`'s sound, paused at the start.
    pub fn new(stream: u64, id: String, file: Input, duration: Option<f64>) -> Sound {
        Sound {
            stream,
            id,
            file,
            duration,
            epoch: 0,
            playing: false,
            started: false,
            mark: None,
            finished_at: None,
            hold: 0.0,
            fresh_after: 0,
            said: None,
            said_ahead: None,
            still: false,
            seq: 0,
        }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Seconds into the sound of the last frame given to the output.
    pub fn position(&self, shared: &Shared, rate: u32) -> f64 {
        match self.mark {
            Some((frame, start)) if self.started => {
                start + shared.since_flush().saturating_sub(frame) as f64 / f64::from(rate)
            }
            _ => self.hold,
        }
    }

    /// Play or pause it from `position` (`sound_set`, numbered `seq`).
    pub fn set(&mut self, position: f64, playing: bool, seq: u64, voice: &Voice, rate: u32) {
        self.seq = seq;
        let mut position = if position.is_finite() { position.max(0.0) } else { 0.0 };
        if let Some(d) = self.duration {
            position = position.min(d);
        }
        let here = self.position(&voice.shared, rate);
        let near = self.started && (position - here).abs() < NEAR;
        if playing {
            if near {
                voice.shared.paused.store(false, Ordering::Relaxed);
            } else {
                self.start(position, true, voice);
            }
            self.fresh_after = monotonic_ns();
        } else if near {
            self.hold = here;
            voice.shared.paused.store(true, Ordering::Relaxed);
        } else if matches!(self.file, Input::Url { .. }) {
            self.start(position, false, voice);
        } else {
            self.stop(voice);
            self.hold = position;
        }
        self.playing = playing;
    }

    /// Decode from `at`, playing or held there.
    fn start(&mut self, at: f64, playing: bool, voice: &Voice) {
        self.epoch += 1;
        self.mark = None;
        self.finished_at = None;
        self.hold = at;
        match self.file.try_clone() {
            Ok(file) => {
                voice.shared.paused.store(!playing, Ordering::Relaxed);
                let load = Load { key: 0, file, gain: 1.0 };
                let _ = voice.cmds.send(Cmd::Start { epoch: self.epoch, load, at });
                self.started = true;
            }
            Err(e) => {
                log::warn!("audiod: a video's sound: {e}");
                self.started = false;
            }
        }
    }

    /// Stop decoding, keeping where it is.
    pub fn stop(&mut self, voice: &Voice) {
        self.epoch += 1;
        let _ = voice.cmds.send(Cmd::Stop { epoch: self.epoch });
        self.started = false;
        self.mark = None;
        self.finished_at = None;
    }

    /// The output changed (a new [`Voice`]): go on where it was.
    pub fn moved(&mut self, at: f64, voice: &Voice) {
        self.epoch = 0;
        self.said = None;
        self.said_ahead = None;
        if self.playing {
            self.start(at, true, voice);
            self.fresh_after = monotonic_ns();
        } else {
            self.started = false;
            self.mark = None;
            self.hold = at;
        }
    }

    /// What the decoder thread said.
    pub fn event(&mut self, event: Event, voice: &Voice) {
        match event {
            Event::Began { epoch, frame, start, duration, .. } if epoch == self.epoch => {
                self.mark = Some((frame, start));
                self.duration = self.duration.or(duration);
            }
            Event::Want { epoch, after } if epoch == self.epoch => {
                let _ = voice.cmds.send(Cmd::Last { epoch, after });
            }
            Event::Failed { epoch, error, .. } if epoch == self.epoch => {
                log::warn!("audiod: a video's sound: {error}");
            }
            Event::Finished { epoch, frame } if epoch == self.epoch => self.finished_at = Some(frame),
            _ => {}
        }
    }

    /// What to tell videod now: the clock, if it's moved on from what was said,
    /// and the end once it's heard.
    pub fn tick(&mut self, voice: &Voice, rate: u32) -> Vec<SoundEvent> {
        let shared = &*voice.shared;
        let mut out = Vec::new();
        if self.playing && self.started && self.finished_at.is_some_and(|end| shared.since_flush() >= end) {
            self.hold = self.position(shared, rate);
            self.started = false;
            self.playing = false;
            if let Some(c) = self.say(SoundEvent::Clock {
                position: self.hold,
                at: monotonic_ns(),
                playing: false,
                seq: self.seq,
            }) {
                out.push(c);
            }
            out.push(SoundEvent::Ended);
            return out;
        }
        let clock = if self.playing { self.heard(shared, rate) } else { Some(self.paused_clock()) };
        if let Some(c) = clock.and_then(|c| self.say(c)) {
            out.push(c);
        }
        out.extend(self.say_ahead());
        out
    }

    /// How much of a server's file is read ahead of where it is, if it's time to say.
    fn say_ahead(&mut self) -> Option<SoundEvent> {
        let Input::Url { read, .. } = &self.file else { return None };
        // Until decoding has begun, what's read is of the place before.
        if !self.started || self.mark.is_none() {
            return None;
        }
        let part = read.ahead()?;
        let every = if self.playing && !self.still { EVERY } else { AHEAD_EVERY };
        if let Some((said, seq, when)) = self.said_ahead
            && seq == self.seq
            && (said == part || when.elapsed() < every)
        {
            return None;
        }
        self.said_ahead = Some((part, self.seq, Instant::now()));
        Some(SoundEvent::Ahead { part, seq: self.seq })
    }

    /// The clock while not playing: where it's held.
    fn paused_clock(&self) -> SoundEvent {
        SoundEvent::Clock { position: self.hold, at: monotonic_ns(), playing: false, seq: self.seq }
    }

    /// The clock while playing, from the mixer's last callback: `None` until
    /// that callback has played some of what was started.
    fn heard(&self, shared: &Shared, rate: u32) -> Option<SoundEvent> {
        let (frame, start) = self.mark?;
        if !self.started {
            return None;
        }
        let c = shared.clock();
        if c.at <= self.fresh_after {
            return None;
        }
        let played = c.played.saturating_sub(shared.flushed_at.load(Ordering::Acquire));
        // Nothing of this start heard yet.
        if played <= frame {
            return None;
        }
        let position = start + (played - frame) as f64 / f64::from(rate);
        Some(SoundEvent::Clock { position, at: c.at + c.latency, playing: true, seq: self.seq })
    }

    /// `clock`, if it says something the last one didn't (or, playing, it's time
    /// to say it again anyway).
    fn say(&mut self, clock: SoundEvent) -> Option<SoundEvent> {
        let now = Instant::now();
        let playing = matches!(clock, SoundEvent::Clock { playing: true, .. });
        let still = self.said.as_ref().is_some_and(|(said, _)| stays(said, &clock));
        // Going on after a dry spell agrees with the last clock said, run on: it's
        // news all the same.
        let resumed = self.still && !still;
        if let Some((said, when)) = &self.said
            && !differs(said, &clock)
            && !resumed
            && (!playing || now.duration_since(*when) < EVERY)
        {
            return None;
        }
        self.still = still;
        self.said = Some((clock.clone(), now));
        Some(clock)
    }
}

/// Whether two clocks of a playing sound say the same position.
fn stays(a: &SoundEvent, b: &SoundEvent) -> bool {
    matches!((a, b), (
        SoundEvent::Clock { position: p1, playing: true, seq: s1, .. },
        SoundEvent::Clock { position: p2, playing: true, seq: s2, .. },
    ) if s1 == s2 && (p1 - p2).abs() < 1e-6)
}

/// Whether two clocks disagree: one plays and the other doesn't, or where the
/// first puts the second's moment is more than [`DRIFT`] from where it is.
fn differs(a: &SoundEvent, b: &SoundEvent) -> bool {
    match (a, b) {
        (
            SoundEvent::Clock { position: p1, at: t1, playing: g1, seq: s1 },
            SoundEvent::Clock { position: p2, at: t2, playing: g2, seq: s2 },
        ) => {
            if g1 != g2 || s1 != s2 {
                return true;
            }
            let expected = if *g1 { p1 + (*t2 as f64 - *t1 as f64) / 1e9 } else { *p1 };
            (expected - p2).abs() > DRIFT
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::wav;
    use crate::output;
    use std::sync::atomic::AtomicBool;

    /// A voice with a mixer pulled in real time by a thread, as an output would.
    struct Rig {
        voice: Voice,
        events: UnboundedReceiver<Event>,
        stop: Arc<AtomicBool>,
    }

    const RATE: u32 = 48_000;

    impl Rig {
        fn new() -> Rig {
            let shared = Shared::new(0.0);
            let (rings, mut mixer) = output::rings(RATE, Shared::new(1.0), shared.clone());
            let (voice, events) = Voice::spawn(RATE, shared, rings.sound);
            let stop = Arc::new(AtomicBool::new(false));
            let s = stop.clone();
            std::thread::spawn(move || {
                let mut buf = vec![0.0; 2 * 480];
                let start = Instant::now();
                let mut done = 0u64;
                while !s.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(2));
                    let due = (start.elapsed().as_secs_f64() * f64::from(RATE)) as u64;
                    while done + 480 <= due {
                        // 5 ms of latency, as a device would say.
                        mixer.fill_with_latency(&mut buf, 2, 5_000_000);
                        done += 480;
                    }
                }
            });
            Rig { voice, events, stop }
        }

        /// Tick until `f` says it's done, up to 5 s: what was said.
        fn until(&mut self, s: &mut Sound, f: impl Fn(&[SoundEvent]) -> bool) -> Vec<SoundEvent> {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut said = Vec::new();
            while Instant::now() < deadline {
                while let Ok(e) = self.events.try_recv() {
                    s.event(e, &self.voice);
                }
                said.extend(s.tick(&self.voice, RATE));
                if f(&said) {
                    return said;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("not done in 5 s: {said:?}");
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    fn sound(seconds: f64) -> Sound {
        Sound::new(1, "1".into(), wav(RATE, 2, seconds).into(), Some(seconds))
    }

    fn clocks(said: &[SoundEvent]) -> Vec<(f64, u64, bool)> {
        said.iter()
            .filter_map(|e| match e {
                SoundEvent::Clock { position, at, playing, .. } => Some((*position, *at, *playing)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn going_on_after_a_dry_spell_is_said_at_once() {
        const MS: u64 = 1_000_000;
        let mut s =
            Sound::new(1, "1".into(), Input::Url { url: String::new(), read: Default::default() }, None);
        let clock = |position, ms: u64| SoundEvent::Clock { position, at: ms * MS, playing: true, seq: 1 };
        assert!(s.say(clock(1.0, 1_000)).is_some());
        assert!(s.say(clock(1.01, 1_010)).is_none(), "playing on");
        // It runs dry at 1.02 s, said as it's found out, then goes on.
        assert!(s.say(clock(1.02, 1_030)).is_some());
        assert!(s.say(clock(1.02, 1_040)).is_some());
        assert!(s.say(clock(1.03, 1_050)).is_some(), "though it's where the last one would put it");
        assert!(s.say(clock(1.04, 1_060)).is_none());
    }

    #[test]
    fn paused_it_says_where_it_is_once() {
        let mut rig = Rig::new();
        let mut s = sound(1.0);
        let said = s.tick(&rig.voice, RATE);
        assert!(matches!(said[..], [SoundEvent::Clock { position: 0.0, playing: false, .. }]));
        assert!(s.tick(&rig.voice, RATE).is_empty(), "said already");
        s.set(0.5, false, 0, &rig.voice, RATE);
        let said = rig.until(&mut s, |e| !e.is_empty());
        assert_eq!(clocks(&said)[0].0, 0.5, "moved while paused");
    }

    #[test]
    fn playing_its_clock_keeps_to_real_time_from_where_it_started() {
        let mut rig = Rig::new();
        let mut s = sound(2.0);
        s.set(0.25, true, 0, &rig.voice, RATE);
        let said = rig.until(&mut s, |e| clocks(e).iter().any(|c| c.2));
        let (p, at, _) = *clocks(&said).iter().find(|c| c.2).unwrap();
        // Heard from 0.25 s, a little after it started: and not before now.
        assert!((0.25..0.4).contains(&p), "{p}");
        let now = monotonic_ns();
        assert!(at <= now + 10_000_000, "heard by now, give or take the latency");
        // Half a second on, what it says is where real time puts it.
        std::thread::sleep(Duration::from_millis(500));
        let c = s.heard(&rig.voice.shared, RATE).unwrap();
        let SoundEvent::Clock { position: p2, at: at2, .. } = c else { panic!() };
        let expected = p + (at2 as f64 - at as f64) / 1e9;
        assert!((p2 - expected).abs() < 0.02, "{p2} against {expected}");
    }

    #[test]
    fn pause_holds_resume_goes_on_and_the_end_is_said() {
        let mut rig = Rig::new();
        let mut s = sound(0.6);
        s.set(0.0, true, 0, &rig.voice, RATE);
        rig.until(&mut s, |e| clocks(e).iter().any(|c| c.2));
        while s.position(&rig.voice.shared, RATE) < 0.1 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let at = s.position(&rig.voice.shared, RATE);
        s.set(at, false, 0, &rig.voice, RATE);
        let said = rig.until(&mut s, |e| clocks(e).iter().any(|c| !c.2));
        let held = clocks(&said).iter().find(|c| !c.2).unwrap().0;
        assert!((held - at).abs() < NEAR, "held where it was: {held} against {at}");
        // Resumed near there: no new decode (the mark stays), and it plays to the end.
        s.set(held, true, 0, &rig.voice, RATE);
        let said = rig.until(&mut s, |e| e.contains(&SoundEvent::Ended));
        let last = clocks(&said).into_iter().rfind(|c| !c.2).unwrap();
        assert!((last.0 - 0.6).abs() < 0.02, "paused at the end: {}", last.0);
        assert!(!s.playing());
    }

    /// Serve `file` on a loopback port, each request answered after `quiet`: its URL, and
    /// how many requests it's had.
    fn slow_server(mut file: std::fs::File, quiet: Duration) -> (String, Arc<std::sync::atomic::AtomicU32>) {
        use std::io::{BufRead, BufReader, Read, Seek, Write};
        let mut data = Vec::new();
        file.rewind().unwrap();
        file.read_to_end(&mut data).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/film", listener.local_addr().unwrap());
        let count = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let asked = count.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (Ok(mut stream), data) = (stream, data.clone()) else { continue };
                asked.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || {
                    let mut from = 0;
                    for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                        let line = line.unwrap_or_default().to_ascii_lowercase();
                        if let Some(r) = line.strip_prefix("range: bytes=") {
                            from = r.trim_end_matches('-').parse().unwrap();
                        }
                        if line.is_empty() {
                            break;
                        }
                    }
                    std::thread::sleep(quiet);
                    let (body, all) = (&data[from..], data.len());
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{all}\r\nConnection: close\r\n\r\n",
                        body.len(),
                        all - 1
                    );
                    let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
                });
            }
        });
        (url, count)
    }

    #[test]
    fn a_servers_sound_paused_at_a_new_place_reads_ahead_there_and_then_starts_at_once() {
        const QUIET: Duration = Duration::from_millis(400);
        let mut rig = Rig::new();
        // Long enough that the place gone to isn't in what's read at first.
        let (url, asked) = slow_server(wav(RATE, 2, 120.0), QUIET);
        let mut s = Sound::new(1, "1".into(), Input::Url { url, read: Default::default() }, Some(120.0));
        s.set(110.0, false, 1, &rig.voice, RATE);
        let ahead = |e: &SoundEvent| matches!(e, SoundEvent::Ahead { part, seq: 1 } if *part > 0.05);
        let said = rig.until(&mut s, |e| e.iter().any(ahead));
        assert!(clocks(&said).iter().all(|c| c.0 == 110.0 && !c.2), "held there: {said:?}");
        let requests = asked.load(Ordering::SeqCst);
        // Told to play, it's heard sooner than the server answers anything.
        let t = Instant::now();
        s.set(110.0, true, 2, &rig.voice, RATE);
        let said = rig.until(&mut s, |e| clocks(e).iter().any(|c| c.2));
        assert!(t.elapsed() < QUIET / 2, "at once: {:?}", t.elapsed());
        assert_eq!(asked.load(Ordering::SeqCst), requests, "nothing more asked for");
        let at = clocks(&said).iter().find(|c| c.2).unwrap().0;
        assert!((110.0..110.2).contains(&at), "from where it was held: {at}");
    }

    #[test]
    fn clocks_differ_when_they_disagree_by_more_than_the_drift() {
        let c = |position, at, playing| SoundEvent::Clock { position, at, playing, seq: 0 };
        assert!(!differs(&c(1.0, 0, true), &c(2.0, 1_000_000_000, true)), "a second on, a second later");
        assert!(differs(&c(1.0, 0, true), &c(1.9, 1_000_000_000, true)), "fell behind");
        assert!(differs(&c(1.0, 0, true), &c(2.0, 1_000_000_000, false)), "stopped playing");
        assert!(!differs(&c(1.0, 0, false), &c(1.0, 5_000_000_000, false)), "still held");
        assert!(differs(&c(1.0, 0, false), &SoundEvent::Ended));
        let later = SoundEvent::Clock { position: 1.0, at: 0, playing: false, seq: 1 };
        assert!(differs(&c(1.0, 0, false), &later), "a set since");
    }
}
