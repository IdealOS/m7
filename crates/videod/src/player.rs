//! A video's thread: it drives the [`Source`], keeps the frames decoded ahead, and
//! hands each out ([`Out::Show`]) when it's due, at the stream's frame rate.
//!
//! A frame handed out isn't the player's any more: the service gives the buffer
//! back ([`Command::Release`]) once the compositor has let go of it. A frame due a
//! whole period ago, with the next one waiting, is skipped instead, so a slow
//! moment drops frames rather than falling behind for good.
//!
//! It starts paused, showing the first frame. A seek shows the keyframe it lands
//! on, playing or not. At the end the last frame stays shown and it pauses; play
//! then starts it again from the top.
//!
//! With sound, the sound's clock is the master: a frame is shown when its moment
//! is heard ([`SoundClock`]). Each play, pause, seek and end is passed on
//! ([`Out::Sound`]), and frames wait for the sound to say where it is after it
//! (for [`SOUND_WAIT`] at most, then the player keeps time itself until the next).

use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use protocol::audio::monotonic_ns;

use crate::sound::{Follow, SoundClock};
use crate::source::{Layout, MakeSource, Polled, Source};
use crate::stream::Demux;

/// What the service tells a player.
#[derive(Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    /// Go to the keyframe at or before this frame.
    Seek(u32),
    /// The compositor is done with this buffer.
    Release(u32),
}

/// What a player tells the service.
pub enum Out {
    /// There's no decoder to use (from [`MakeSource`]).
    NoDecoder(String),
    /// The buffers frames will come in, and how many frames there are.
    Ready { layout: Layout, buffers: Vec<OwnedFd>, frames: u32 },
    /// Show the frame in this buffer.
    Show(u32),
    /// It played to the end, and has paused.
    Ended,
    /// Tell the sound: play (or pause) from frame `frame`, as set number `seq`.
    Sound { frame: u32, playing: bool, seq: u64 },
    /// Decoding failed; the player has stopped.
    Failed(String),
}

/// How long to wait for the decoder at most, so commands are seen promptly.
const TICK: Duration = Duration::from_millis(5);
/// How far behind the sound frames were shown, logged (at debug) every
/// [`Sync::EVERY`] frames: how well the player follows it, before the display.
#[derive(Default)]
struct Sync {
    frames: u32,
    skipped: u32,
    sum: f64,
    worst: f64,
}

impl Sync {
    const EVERY: u32 = 150;

    /// A frame shown `lag` seconds after the sound reached it.
    fn shown(&mut self, lag: f64) {
        self.frames += 1;
        self.sum += lag;
        self.worst = self.worst.max(lag);
        if self.frames == Self::EVERY {
            log::debug!(
                "videod: {} frames shown {:.1} ms after the sound on average, {:.1} at worst; {} skipped",
                self.frames,
                1e3 * self.sum / f64::from(self.frames),
                1e3 * self.worst,
                self.skipped,
            );
            *self = Sync::default();
        }
    }
}

/// How long to wait for a command when there's nothing to do.
const IDLE: Duration = Duration::from_millis(50);
/// How long frames wait for the sound to say where it is after a play or seek.
pub const SOUND_WAIT: Duration = Duration::from_secs(1);

/// Play `demux`'s stream from a source `make` makes, following `sound` when it
/// has some, steered by `commands`, until they stop (the service dropped its
/// end) or decoding fails.
pub fn run(
    make: &MakeSource,
    demux: Box<dyn Demux>,
    sound: Arc<SoundClock>,
    commands: &Receiver<Command>,
    mut out: impl FnMut(Out),
) {
    let (frames, frame_rate) = (demux.frames(), demux.frame_rate());
    let mut source = match make(demux) {
        Ok(s) => s,
        Err(e) => return out(Out::NoDecoder(e)),
    };
    let mut p = Player::new(frame_rate, sound);
    if let Err(e) = p.run(&mut *source, frames, commands, &mut out) {
        out(Out::Failed(e));
    }
}

struct Player {
    period: Duration,
    frame_rate: f64,
    sound: Arc<SoundClock>,
    /// The frame number of the next frame out of the decoder, and of the one shown.
    next: u32,
    shown: u32,
    /// Since when frames have waited for the sound to say where it is.
    waiting: Option<Instant>,
    /// The sound didn't say in time: keep time here until the next set.
    own: bool,
    sync: Sync,
    /// Frames decoded, waiting to be shown, oldest first.
    ready: VecDeque<u32>,
    playing: bool,
    /// When playing: when it started (or last restarted) and frames due since.
    clock: Option<(Instant, u32)>,
    /// Show the next frame whatever the clock says: the first, or after a seek.
    show_next: bool,
    /// The source has given every frame.
    drained: bool,
    /// Every frame has been shown and the end said.
    ended: bool,
}

impl Player {
    fn new(frame_rate: f64, sound: Arc<SoundClock>) -> Player {
        Player {
            period: Duration::from_secs_f64(1.0 / frame_rate),
            frame_rate,
            sound,
            next: 0,
            shown: 0,
            waiting: None,
            own: false,
            sync: Sync::default(),
            ready: VecDeque::new(),
            playing: false,
            clock: None,
            show_next: true,
            drained: false,
            ended: false,
        }
    }

    fn run(
        &mut self,
        source: &mut dyn Source,
        frames: u32,
        commands: &Receiver<Command>,
        out: &mut impl FnMut(Out),
    ) -> Result<(), String> {
        loop {
            // Nothing to show or decode: wait for a command instead of spinning.
            let quiet = !self.playing && !self.show_next && (self.drained || self.ready.len() >= 2);
            let mut pending = Vec::new();
            if quiet {
                match commands.recv_timeout(IDLE) {
                    Ok(c) => pending.push(c),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }
            }
            loop {
                match commands.try_recv() {
                    Ok(c) => pending.push(c),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            }
            for c in pending {
                self.command(c, source, out)?;
            }
            match source.poll(self.wait())? {
                Polled::Ready { layout, buffers } => out(Out::Ready { layout, buffers, frames }),
                Polled::Frame { index } => self.ready.push_back(index),
                Polled::Ended => self.drained = true,
                Polled::Idle => {}
            }
            self.show(source, out)?;
        }
    }

    fn command(
        &mut self,
        c: Command,
        source: &mut dyn Source,
        out: &mut impl FnMut(Out),
    ) -> Result<(), String> {
        match c {
            Command::Play if self.ended => {
                self.playing = true;
                self.seek(0, source, out)?;
            }
            Command::Play => {
                self.playing = true;
                self.clock = None;
                self.tell_sound(self.shown, out);
            }
            Command::Pause => {
                self.playing = false;
                self.tell_sound(self.shown, out);
            }
            Command::Seek(frame) => self.seek(frame, source, out)?,
            Command::Release(index) => source.requeue(index)?,
        }
        Ok(())
    }

    fn seek(&mut self, frame: u32, source: &mut dyn Source, out: &mut impl FnMut(Out)) -> Result<(), String> {
        for index in self.ready.drain(..) {
            source.requeue(index)?;
        }
        let at = source.seek(frame)?;
        self.next = at;
        self.show_next = true;
        self.clock = None;
        self.drained = false;
        self.ended = false;
        self.tell_sound(at, out);
        Ok(())
    }

    /// Have the sound play (or pause) from frame `frame`, as the video now does.
    fn tell_sound(&mut self, frame: u32, out: &mut impl FnMut(Out)) {
        let seq = self.sound.next_set();
        self.waiting = None;
        self.own = false;
        out(Out::Sound { frame, playing: self.playing, seq });
    }

    /// What frames are timed by now: the sound, unless there's none (or it
    /// didn't say where it was in time).
    fn follow(&mut self) -> Follow {
        if self.own {
            return Follow::Own;
        }
        let f = self.sound.follow(monotonic_ns());
        match f {
            Follow::Wait if self.playing => {
                let since = *self.waiting.get_or_insert_with(Instant::now);
                if since.elapsed() >= SOUND_WAIT {
                    log::info!("videod: the sound didn't say where it is; keeping time without it");
                    self.own = true;
                    self.clock = None;
                    return Follow::Own;
                }
            }
            Follow::At { .. } => self.waiting = None,
            _ => {}
        }
        f
    }

    /// Seconds into the video frame `frame` is shown at.
    fn time_of(&self, frame: u32) -> f64 {
        f64::from(frame) / self.frame_rate
    }

    /// How long the source may wait: no later than the next frame is due.
    fn wait(&mut self) -> Duration {
        if self.playing && !self.ready.is_empty() {
            match self.follow() {
                Follow::At { position, playing: true } => {
                    let until = (self.time_of(self.next) - position).max(0.0);
                    return Duration::from_secs_f64(until).min(TICK);
                }
                Follow::At { .. } | Follow::Wait => return TICK,
                Follow::Own => {}
            }
        }
        match (self.playing, self.clock, self.ready.is_empty()) {
            (true, Some((start, n)), false) => {
                (start + self.period * n).saturating_duration_since(Instant::now()).min(TICK)
            }
            _ => TICK,
        }
    }

    /// Hand out the frame that's due, if one is; say when the end is reached.
    fn show(&mut self, source: &mut dyn Source, out: &mut impl FnMut(Out)) -> Result<(), String> {
        if self.show_next {
            if let Some(index) = self.ready.pop_front() {
                self.show_next = false;
                self.shown = self.next;
                self.next += 1;
                out(Out::Show(index));
            }
        } else if self.playing && !self.ready.is_empty() {
            // Late by a whole frame with the next one waiting: skip; due: show.
            let mut heard = None;
            let (late, due) = match self.follow() {
                Follow::At { position, playing: true } => {
                    heard = Some(position);
                    (position >= self.time_of(self.next + 1), position >= self.time_of(self.next))
                }
                Follow::At { .. } | Follow::Wait => (false, false),
                Follow::Own => {
                    let now = Instant::now();
                    let (start, n) = *self.clock.get_or_insert((now, 0));
                    let due = start + self.period * n;
                    (now >= due + self.period, now >= due)
                }
            };
            if late && self.ready.len() > 1 {
                source.requeue(self.ready.pop_front().expect("not empty"))?;
                self.sync.skipped += 1;
                self.next += 1;
                self.tick_own();
            } else if due {
                if let Some(position) = heard {
                    self.sync.shown(position - self.time_of(self.next));
                }
                out(Out::Show(self.ready.pop_front().expect("not empty")));
                self.shown = self.next;
                self.next += 1;
                self.tick_own();
            }
        }
        if self.drained && self.ready.is_empty() && !self.show_next && !self.ended {
            self.ended = true;
            self.playing = false;
            out(Out::Ended);
            self.tell_sound(self.shown, out);
        }
        Ok(())
    }

    /// A frame went (shown or skipped): the next one's due a period later on
    /// the player's own clock.
    fn tick_own(&mut self) {
        if let Some((start, n)) = self.clock {
            self.clock = Some((start, n + 1));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::source::fake;
    use crate::stream::Stream;
    use std::sync::{Arc, mpsc};

    fn nal(header: u8, payload: &[u8]) -> Vec<u8> {
        [&[0, 0, 0, 1, header][..], payload].concat()
    }

    /// A stream of `n` frames, a keyframe every `gop`.
    pub fn stream(n: usize, gop: usize, frame_rate: f64) -> Box<dyn Demux> {
        let data: Vec<u8> =
            (0..n).flat_map(|i| if i % gop == 0 { nal(0x65, &[0x88]) } else { nal(0x41, &[0x9a]) }).collect();
        Box::new(Stream::new(Box::new(data), frame_rate).unwrap())
    }

    /// Run a player on a thread: its command sender, and what it says.
    fn start(n: usize, frame_rate: f64) -> (mpsc::Sender<Command>, mpsc::Receiver<Out>) {
        let (tx, rx, _) = start_with(n, frame_rate, Arc::default());
        (tx, rx)
    }

    /// What the player told the sound: frame, playing, set number.
    type SoundSet = (u32, bool, u64);

    /// Run a player following `sound`: also what it tells the sound.
    fn start_with(
        n: usize,
        frame_rate: f64,
        sound: Arc<SoundClock>,
    ) -> (mpsc::Sender<Command>, mpsc::Receiver<Out>, mpsc::Receiver<SoundSet>) {
        let (tx, commands) = mpsc::channel();
        let (outs, rx) = mpsc::channel();
        let (sets, said) = mpsc::channel();
        let make = fake::make(4);
        let s = stream(n, 10, frame_rate);
        std::thread::spawn(move || {
            run(&make, s, sound, &commands, |o| match o {
                Out::Sound { frame, playing, seq } => _ = sets.send((frame, playing, seq)),
                o => outs.send(o).unwrap(),
            })
        });
        (tx, rx, said)
    }

    fn next(rx: &mpsc::Receiver<Out>) -> Out {
        rx.recv_timeout(Duration::from_secs(5)).expect("the player said something")
    }

    /// The next frame shown: its buffer.
    fn shown(rx: &mpsc::Receiver<Out>) -> u32 {
        match next(rx) {
            Out::Show(i) => i,
            Out::Ended => panic!("ended, not shown"),
            _ => panic!("not shown"),
        }
    }

    #[test]
    fn it_starts_paused_on_the_first_frame_then_plays_at_its_rate_to_the_end() {
        let (tx, rx) = start(6, 50.0);
        let Out::Ready { buffers, frames, .. } = next(&rx) else { panic!("not ready first") };
        assert_eq!(frames, 6);
        let first = shown(&rx);
        assert_eq!(fake::frame_in(&buffers[first as usize]), 0);
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err(), "paused: nothing more");

        tx.send(Command::Play).unwrap();
        tx.send(Command::Release(first)).unwrap();
        let t = Instant::now();
        let mut seen = Vec::new();
        loop {
            match next(&rx) {
                Out::Show(i) => {
                    seen.push(fake::frame_in(&buffers[i as usize]));
                    tx.send(Command::Release(i)).unwrap();
                }
                Out::Ended => break,
                _ => panic!("unexpected"),
            }
        }
        // In order to the last; one it was a whole period late for may be skipped
        // (a busy machine), but never the last.
        assert!(seen.is_sorted() && seen.first() >= Some(&1) && seen.last() == Some(&5), "{seen:?}");
        // At 50 a second, frame 5 is due four periods after frame 1.
        assert!(t.elapsed() >= Duration::from_millis(75), "paced: {:?}", t.elapsed());
    }

    #[test]
    fn a_seek_shows_the_keyframe_before_and_play_after_the_end_starts_over() {
        let (tx, rx) = start(25, 1000.0);
        let Out::Ready { buffers, .. } = next(&rx) else { panic!() };
        let first = shown(&rx);
        tx.send(Command::Release(first)).unwrap();
        tx.send(Command::Seek(17)).unwrap();
        let at = shown(&rx);
        assert_eq!(fake::frame_in(&buffers[at as usize]), 10, "the keyframe before 17");
        tx.send(Command::Release(at)).unwrap();
        tx.send(Command::Play).unwrap();
        loop {
            match next(&rx) {
                Out::Show(i) => tx.send(Command::Release(i)).unwrap(),
                Out::Ended => break,
                _ => panic!(),
            }
        }
        tx.send(Command::Play).unwrap();
        let again = shown(&rx);
        assert_eq!(fake::frame_in(&buffers[again as usize]), 0, "from the top");
    }

    #[test]
    fn frames_not_given_back_hold_it_up_and_no_decoder_says_so() {
        let (tx, rx) = start(10, 1000.0);
        let Out::Ready { .. } = next(&rx) else { panic!() };
        tx.send(Command::Play).unwrap();
        // Four buffers, none given back: four frames, then nothing.
        for _ in 0..4 {
            shown(&rx);
        }
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "out of buffers");

        let (_tx, commands) = mpsc::channel();
        let none: MakeSource = Arc::new(|_| Err("no decoder here".into()));
        let mut said = None;
        run(&none, stream(3, 3, 30.0), Arc::default(), &commands, |o| said = Some(o));
        assert!(matches!(said, Some(Out::NoDecoder(e)) if e == "no decoder here"));
    }

    #[test]
    fn with_sound_it_tells_the_sound_and_shows_frames_by_its_clock() {
        let clock = Arc::new(SoundClock::default());
        clock.opened();
        let (tx, rx, said) = start_with(90, 30.0, clock.clone());
        let Out::Ready { buffers, .. } = next(&rx) else { panic!() };
        let first = shown(&rx);
        tx.send(Command::Release(first)).unwrap();

        tx.send(Command::Play).unwrap();
        assert_eq!(said.recv_timeout(Duration::from_secs(1)).unwrap(), (0, true, 1), "play from the top");
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "frames wait to hear the sound");

        // The sound is half a second in: frames before that are skipped.
        clock.heard(0.5, monotonic_ns(), true, 1);
        let t = Instant::now();
        let mut frame = 0;
        while frame < 15 {
            let i = shown(&rx);
            frame = fake::frame_in(&buffers[i as usize]);
            tx.send(Command::Release(i)).unwrap();
        }
        assert!(frame <= 17, "caught up with the sound, not past it: {frame}");
        assert!(t.elapsed() < Duration::from_millis(300), "caught up at once: {:?}", t.elapsed());

        // The sound holds still: so do frames.
        clock.heard(1.0, monotonic_ns(), false, 1);
        while let Ok(o) = rx.recv_timeout(Duration::from_millis(100)) {
            if let Out::Show(i) = o {
                frame = fake::frame_in(&buffers[i as usize]);
                tx.send(Command::Release(i)).unwrap();
            }
        }
        assert!(frame <= 31, "nothing past the sound's moment: {frame}");
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "held");

        tx.send(Command::Pause).unwrap();
        assert_eq!(
            said.recv_timeout(Duration::from_secs(1)).unwrap(),
            (u32::from(frame), false, 2),
            "paused where shown"
        );
        tx.send(Command::Seek(45)).unwrap();
        assert_eq!(
            said.recv_timeout(Duration::from_secs(1)).unwrap(),
            (40, false, 3),
            "the keyframe it landed on"
        );
    }

    #[test]
    fn a_sound_that_never_says_where_it_is_is_waited_for_a_while_only() {
        let clock = Arc::new(SoundClock::default());
        clock.opened();
        let (tx, rx, _said) = start_with(30, 30.0, clock);
        let Out::Ready { .. } = next(&rx) else { panic!() };
        let first = shown(&rx);
        tx.send(Command::Release(first)).unwrap();
        let t = Instant::now();
        tx.send(Command::Play).unwrap();
        shown(&rx);
        assert!(t.elapsed() >= SOUND_WAIT, "waited: {:?}", t.elapsed());
        assert!(t.elapsed() < SOUND_WAIT + Duration::from_millis(500), "then went on: {:?}", t.elapsed());
    }
}
