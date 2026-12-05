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

use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use crate::source::{Layout, MakeSource, Polled, Source};
use crate::stream::Stream;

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
    /// Decoding failed; the player has stopped.
    Failed(String),
}

/// How long to wait for the decoder at most, so commands are seen promptly.
const TICK: Duration = Duration::from_millis(5);
/// How long to wait for a command when there's nothing to do.
const IDLE: Duration = Duration::from_millis(50);

/// Play `stream` from a source `make` makes, steered by `commands`, until they
/// stop (the service dropped its end) or decoding fails.
pub fn run(make: &MakeSource, stream: Arc<Stream>, commands: &Receiver<Command>, mut out: impl FnMut(Out)) {
    let mut source = match make(stream.clone()) {
        Ok(s) => s,
        Err(e) => return out(Out::NoDecoder(e)),
    };
    let mut p = Player::new(stream.frame_rate);
    if let Err(e) = p.run(&mut *source, &stream, commands, &mut out) {
        out(Out::Failed(e));
    }
}

struct Player {
    period: Duration,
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
    fn new(frame_rate: f64) -> Player {
        Player {
            period: Duration::from_secs_f64(1.0 / frame_rate),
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
        stream: &Stream,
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
                self.command(c, source, stream)?;
            }
            match source.poll(self.wait())? {
                Polled::Ready { layout, buffers } => {
                    out(Out::Ready { layout, buffers, frames: stream.units.len() as u32 })
                }
                Polled::Frame { index } => self.ready.push_back(index),
                Polled::Ended => self.drained = true,
                Polled::Idle => {}
            }
            self.show(source, out)?;
        }
    }

    fn command(&mut self, c: Command, source: &mut dyn Source, stream: &Stream) -> Result<(), String> {
        match c {
            Command::Play if self.ended => {
                self.seek(0, source, stream)?;
                self.playing = true;
            }
            Command::Play => {
                self.playing = true;
                self.clock = None;
            }
            Command::Pause => self.playing = false,
            Command::Seek(frame) => self.seek(frame as usize, source, stream)?,
            Command::Release(index) => source.requeue(index)?,
        }
        Ok(())
    }

    fn seek(&mut self, frame: usize, source: &mut dyn Source, stream: &Stream) -> Result<(), String> {
        for index in self.ready.drain(..) {
            source.requeue(index)?;
        }
        source.seek(stream.keyframe_before(frame))?;
        self.show_next = true;
        self.clock = None;
        self.drained = false;
        self.ended = false;
        Ok(())
    }

    /// How long the source may wait: no later than the next frame is due.
    fn wait(&self) -> Duration {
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
                out(Out::Show(index));
            }
        } else if self.playing && !self.ready.is_empty() {
            let now = Instant::now();
            let (start, n) = *self.clock.get_or_insert((now, 0));
            let due = start + self.period * n;
            if now >= due + self.period && self.ready.len() > 1 {
                // A whole frame late with the next one waiting: skip this one.
                source.requeue(self.ready.pop_front().expect("not empty"))?;
                self.clock = Some((start, n + 1));
            } else if now >= due {
                out(Out::Show(self.ready.pop_front().expect("not empty")));
                self.clock = Some((start, n + 1));
            }
        }
        if self.drained && self.ready.is_empty() && !self.show_next && !self.ended {
            self.ended = true;
            self.playing = false;
            out(Out::Ended);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::fake;
    use std::sync::mpsc;

    fn nal(header: u8, payload: &[u8]) -> Vec<u8> {
        [&[0, 0, 0, 1, header][..], payload].concat()
    }

    /// A stream of `n` frames, a keyframe every `gop`.
    pub fn stream(n: usize, gop: usize, frame_rate: f64) -> Arc<Stream> {
        let data: Vec<u8> =
            (0..n).flat_map(|i| if i % gop == 0 { nal(0x65, &[0x88]) } else { nal(0x41, &[0x9a]) }).collect();
        Arc::new(Stream::new(Box::new(data), frame_rate).unwrap())
    }

    /// Run a player on a thread: its command sender, and what it says.
    fn start(n: usize, frame_rate: f64) -> (mpsc::Sender<Command>, mpsc::Receiver<Out>) {
        let (tx, commands) = mpsc::channel();
        let (outs, rx) = mpsc::channel();
        let make = fake::make(4);
        let s = stream(n, 10, frame_rate);
        std::thread::spawn(move || run(&make, s, &commands, |o| outs.send(o).unwrap()));
        (tx, rx)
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
        run(&none, stream(3, 3, 30.0), &commands, |o| said = Some(o));
        assert!(matches!(said, Some(Out::NoDecoder(e)) if e == "no decoder here"));
    }
}
