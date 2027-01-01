//! A video's thread: it drives the [`Source`], keeps the frames decoded ahead, and
//! hands each out ([`Out::Show`]) when it's due, at the stream's frame rate.
//!
//! A frame handed out isn't the player's any more: the service gives the buffer
//! back ([`Command::Release`]) once the compositor has let go of it. A frame due a
//! whole period ago, with the next one waiting, is skipped instead, so a slow
//! moment drops frames rather than falling behind for good.
//!
//! It starts paused, showing the first frame. A seek shows the keyframe it lands
//! on, playing or not; an exact one, the very frame asked for, once those from the
//! keyframe up to it are decoded (they aren't shown). At the end the last frame stays shown and it pauses; play
//! then starts it again from the top.
//!
//! With sound, the sound's clock is the master: a frame is shown when its moment
//! is heard ([`SoundClock`]). Each play, pause, seek and end is passed on
//! ([`Out::Sound`]), and frames wait for the sound to say where it is after it
//! (for [`SOUND_WAIT`] at most, longer for a sound from a server, then the
//! player keeps time itself until the sound says, or the next set). After a seek
//! the sound isn't started until [`AHEAD`] frames past the one it landed on are
//! decoded, nor, from a server, until [`CUSHION`] seconds of the film are here:
//! started at once, it would run ahead of frames still coming over the network. The
//! sound is read from the same download, and held at the new place meanwhile, where it
//! gets ready to start.
//!
//! If a server's film runs out while playing, the picture or the sound, both are held
//! until more than that is here ([`CUSHION_HELD`]), rather than let the sound come in
//! bits or run ahead of the picture: one long wait is better than many short ones.

use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use protocol::audio::monotonic_ns;

use crate::sound::{Follow, SoundClock};
use crate::source::{Layout, MakeSource, Polled, Source};
use crate::stop::{InUse, stopping};
use crate::stream::{Ahead, Demux, Times};

/// What the service tells a player.
#[derive(Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    /// Go to the keyframe at or before this frame.
    Seek(u32),
    /// Go to this very frame.
    SeekExactly(u32),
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
    /// Frame `frame` is showing, playing or not: after each play, pause and
    /// seek, at the end, and every [`POSITION_EVERY`] while playing.
    Position { frame: u32, playing: bool },
    /// Playing is held up waiting on the sound (or goes on again): it hasn't
    /// said where it is a while after a play or seek, or it's stopped moving.
    /// Said on a change only.
    Buffering(bool),
    /// Decoding failed; the player has stopped.
    Failed(String),
}

/// How often the position is told while playing.
pub const POSITION_EVERY: Duration = Duration::from_millis(250);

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
/// Frames decoded past the one a seek landed on before its sound starts: as many
/// as every decoder has buffers for.
const AHEAD: usize = 2;
/// How many frames past those decoded an exact seek goes on to, rather than start again
/// from the keyframe before it: about as many as that takes at worst, in a recording.
const SOON: u32 = 30;
/// How long a seek waits for buffers the compositor has, if the decoder needs them: longer
/// than it's ever busy with one thing.
const SETTLE: Duration = Duration::from_secs(3);
/// Seconds of a server's film read ahead before its sound starts: a new connection
/// is often quiet a moment after its first bytes.
const CUSHION: f64 = 3.0;
/// The same once it has run out while playing: the network is slower than the film, so
/// it's to play for a while before that happens again, rather than stop every few
/// seconds. The second for when it's run out again within [`STEADY`].
const CUSHION_HELD: [f64; 2] = [8.0, 20.0];
/// Having played this long since it last ran out, a film is taken to be keeping up.
const STEADY: Duration = Duration::from_secs(120);
/// With less than this many seconds of a server's film read ahead, one that's behind has
/// run out.
const SHORT: f64 = 0.5;
/// How far behind the sound (in seconds) the picture may be, with none left, before both
/// are held.
const BEHIND: f64 = 0.5;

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
    let (frames, frame_rate, times) = (demux.frames(), demux.frame_rate(), demux.times());
    let ahead = demux.ahead();
    let _in_use = InUse::new();
    let mut source = match make(demux) {
        Ok(s) => s,
        Err(e) => return out(Out::NoDecoder(e)),
    };
    let mut p = Player { ahead, ..Player::new(frame_rate, times, sound) };
    let played = p.run(&mut *source, frames, commands, &mut out);
    // The decoder may need these to finish what it has.
    for r in p.ready.drain(..).chain(p.passed.take()) {
        let _ = source.requeue(r.index);
    }
    if let Err(e) = played {
        out(Out::Failed(e));
    }
}

/// A frame decoded: its buffer, and when it's shown, in seconds.
#[derive(Debug, Clone, Copy)]
struct Ready {
    index: u32,
    time: f64,
}

struct Player {
    frame_rate: f64,
    /// When the frames out of the decoder are shown, if the file says; if not,
    /// they're counted at the frame rate.
    times: Option<Arc<Times>>,
    sound: Arc<SoundClock>,
    /// How many seconds of a server's film are read ahead.
    ahead: Option<Ahead>,
    /// How many of them are waited for before the sound starts.
    cushion: f64,
    /// When it last started again after running out.
    ran_out: Option<Instant>,
    /// The frame the sound was last told to hold at, if it hasn't been told to play since.
    held: Option<u32>,
    /// The next frame out of the decoder, as counted.
    next: u32,
    /// The frame shown: its time, at the frame rate.
    shown: u32,
    /// The frame the last seek landed on.
    landed: u32,
    /// An exact seek's frame, until it's decoded, and the last one before it: what's
    /// shown if the film ends first.
    until: Option<u32>,
    passed: Option<Ready>,
    /// The sound is to play from this frame once enough past it are decoded, and
    /// since when.
    cue: Option<(u32, Instant)>,
    /// Since when frames have waited for the sound to say where it is.
    waiting: Option<Instant>,
    /// The sound didn't say in time: keep time here until the next set.
    own: bool,
    sync: Sync,
    /// When the position was last told.
    told: Option<Instant>,
    /// A seek waiting for its frame: when it was asked for, and the frame asked.
    seeking: Option<(Instant, u32)>,
    /// Frames decoded, waiting to be shown, oldest first.
    ready: VecDeque<Ready>,
    /// Commands taken but not yet followed, oldest first.
    pending: VecDeque<Command>,
    playing: bool,
    /// When playing: when it started (or last restarted), and the time of the
    /// frame due then.
    clock: Option<(Instant, f64)>,
    /// Show the next frame whatever the clock says: the first, or after a seek.
    show_next: bool,
    /// The source has given every frame.
    drained: bool,
    /// Every frame has been shown and the end said.
    ended: bool,
    /// Held up waiting on the sound, as last said.
    buffering: bool,
    /// When the sound was last told to play or pause somewhere, until it's heard
    /// from after: how long a server's sound takes, logged.
    set_at: Option<Instant>,
}

impl Player {
    fn new(frame_rate: f64, times: Option<Arc<Times>>, sound: Arc<SoundClock>) -> Player {
        Player {
            frame_rate,
            times,
            sound,
            ahead: None,
            cushion: CUSHION,
            ran_out: None,
            held: None,
            next: 0,
            shown: 0,
            landed: 0,
            until: None,
            passed: None,
            cue: None,
            waiting: None,
            own: false,
            sync: Sync::default(),
            told: None,
            seeking: None,
            ready: VecDeque::new(),
            pending: VecDeque::new(),
            playing: false,
            clock: None,
            show_next: true,
            drained: false,
            ended: false,
            buffering: false,
            set_at: None,
        }
    }

    fn run(
        &mut self,
        source: &mut dyn Source,
        frames: u32,
        commands: &Receiver<Command>,
        out: &mut impl FnMut(Out),
    ) -> Result<(), String> {
        while !stopping() {
            // Nothing to show or decode: wait for a command instead of spinning.
            let quiet = !self.playing && !self.show_next && (self.drained || self.ready.len() >= 2);
            if quiet && self.pending.is_empty() {
                match commands.recv_timeout(IDLE) {
                    Ok(c) => self.pending.push_back(c),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }
            }
            loop {
                match commands.try_recv() {
                    Ok(c) => self.pending.push_back(c),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            }
            while let Some(c) = self.pending.pop_front() {
                self.command(c, source, commands, out)?;
            }
            match source.poll(self.wait())? {
                Polled::Ready { layout, buffers } => out(Out::Ready { layout, buffers, frames }),
                Polled::Frame { index } => self.decoded(index, source)?,
                Polled::Ended => self.drain(),
                Polled::Idle => {}
            }
            self.show(source, out)?;
            self.start_sound(out);
            self.hold_if_out(out);
            self.tell_buffering(out);
        }
        Ok(())
    }

    /// A frame came out of the decoder.
    fn decoded(&mut self, index: u32, source: &mut dyn Source) -> Result<(), String> {
        let counted = self.time_of(self.next);
        let time = self.times.as_ref().and_then(|t| t.pop()).unwrap_or(counted);
        // Some can have been left out of the film.
        self.next = self.frame_at(time) + 1;
        let frame = Ready { index, time };
        if let Some(until) = self.until {
            let old = if self.frame_at(time) < until {
                self.passed.replace(frame)
            } else {
                self.until = None;
                self.passed.take()
            };
            if let Some(old) = old {
                source.requeue(old.index)?;
            }
            if self.until.is_some() {
                return Ok(());
            }
        }
        self.ready.push_back(frame);
        Ok(())
    }

    /// The decoder has no more.
    fn drain(&mut self) {
        self.drained = true;
        self.until = None;
        if let Some(last) = self.passed.take() {
            self.landed = self.frame_at(last.time);
            self.ready.push_back(last);
        }
    }

    /// Say whether playing is held up waiting on the sound, if that's changed:
    /// it's said nothing for a while since the last play or seek (a server's
    /// sound starting), or it's stopped moving (a server's sound ran dry).
    fn tell_buffering(&mut self, out: &mut impl FnMut(Out)) {
        let held = self.playing
            && !self.own
            && (self.waiting.is_some_and(|t| t.elapsed() >= httpfile::WAIT_TOLD)
                || self.cue.is_some_and(|(_, t)| t.elapsed() >= httpfile::WAIT_TOLD)
                || self.sound.stalled(monotonic_ns()));
        if held != self.buffering {
            self.buffering = held;
            out(Out::Buffering(held));
        }
    }

    fn command(
        &mut self,
        c: Command,
        source: &mut dyn Source,
        commands: &Receiver<Command>,
        out: &mut impl FnMut(Out),
    ) -> Result<(), String> {
        match c {
            Command::Play if self.ended => {
                self.playing = true;
                self.seek(0, false, source, commands, out)?;
            }
            Command::Play => {
                self.playing = true;
                self.clock = None;
                self.play_sound(out);
                self.tell_position(out);
            }
            Command::Pause => {
                self.playing = false;
                self.cue = None;
                self.tell_sound(self.here(), out);
                self.tell_position(out);
            }
            Command::Seek(frame) => {
                self.seeking = Some((Instant::now(), frame));
                self.seek(frame, false, source, commands, out)?;
            }
            Command::SeekExactly(frame) => {
                self.seeking = Some((Instant::now(), frame));
                if !self.skip_to(frame, source, out)? {
                    self.seek(frame, true, source, commands, out)?;
                }
            }
            Command::Release(index) => source.requeue(index)?,
        }
        Ok(())
    }

    /// Have `source` ready to seek. It may need buffers the compositor has, which are taken
    /// as they come back; what else is asked meanwhile waits. False if the video is closed
    /// first.
    fn settle(&mut self, source: &mut dyn Source, commands: &Receiver<Command>) -> Result<bool, String> {
        let give_up = Instant::now() + SETTLE;
        loop {
            let mut later = VecDeque::new();
            for c in self.pending.drain(..) {
                match c {
                    Command::Release(index) => source.requeue(index)?,
                    c => later.push_back(c),
                }
            }
            self.pending = later;
            if stopping() {
                return Ok(false);
            }
            if source.settle()? || Instant::now() >= give_up {
                return Ok(true);
            }
            match commands.recv_timeout(Duration::from_millis(1)) {
                Ok(c) => self.pending.push_back(c),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(false),
            }
        }
    }

    /// Show `frame` next if it's one of those decoded ahead: false if it isn't.
    fn skip_to(
        &mut self,
        frame: u32,
        source: &mut dyn Source,
        out: &mut impl FnMut(Out),
    ) -> Result<bool, String> {
        let Some(i) = self.ready.iter().position(|r| self.frame_at(r.time) == frame) else {
            if self.drained || !(self.next..self.next + SOON).contains(&frame) {
                return Ok(false);
            }
            // The decoder's nearly there: it goes on, rather than start from a keyframe.
            for r in self.ready.drain(..) {
                source.requeue(r.index)?;
            }
            self.until = Some(frame);
            self.land(frame, out);
            return Ok(true);
        };
        for r in self.ready.drain(..i) {
            source.requeue(r.index)?;
        }
        self.landed = frame;
        self.show_next = true;
        self.clock = None;
        self.play_sound(out);
        Ok(true)
    }

    fn seek(
        &mut self,
        frame: u32,
        exact: bool,
        source: &mut dyn Source,
        commands: &Receiver<Command>,
        out: &mut impl FnMut(Out),
    ) -> Result<(), String> {
        for r in self.ready.drain(..).chain(self.passed.take()) {
            source.requeue(r.index)?;
        }
        self.until = None;
        if !self.settle(source, commands)? {
            // The player's own loop ends next.
            return Ok(());
        }
        let at = source.seek(frame)?;
        self.next = at;
        if exact && frame > at {
            self.until = Some(frame);
        }
        self.drained = false;
        self.ended = false;
        self.land(self.until.unwrap_or(at), out);
        Ok(())
    }

    /// Show the next frame there is, `at`, and have the sound go there.
    fn land(&mut self, at: u32, out: &mut impl FnMut(Out)) {
        self.landed = at;
        self.cue = None;
        self.show_next = true;
        self.clock = None;
        // The sound mustn't play on where it was: hold it at the new place, if it's
        // not to play there yet.
        if self.playing && self.sound.is_open() {
            self.tell_sound_to(at, false, out);
        }
        self.play_sound(out);
    }

    /// The frame showing, or about to be after a seek.
    fn here(&self) -> u32 {
        if self.show_next { self.landed } else { self.shown }
    }

    /// Whether enough past what's showing is here for the sound to start.
    fn stocked(&self) -> bool {
        self.drained || (!self.show_next && self.ready.len() >= AHEAD && self.read() >= self.cushion)
    }

    /// How many seconds of a server's film are read ahead: no end of them if it's here.
    fn read(&self) -> f64 {
        self.ahead.as_ref().and_then(|a| a()).unwrap_or(f64::INFINITY)
    }

    /// If a server's film has run out, of pictures or of sound, hold both until enough
    /// of it is here again.
    fn hold_if_out(&mut self, out: &mut impl FnMut(Out)) {
        if !self.playing || self.cue.is_some() || self.own || self.drained || self.ahead.is_none() {
            return;
        }
        if self.read() >= SHORT {
            return;
        }
        let behind = match self.sound.follow(monotonic_ns()) {
            Follow::At { position, playing: true } => position - self.time_of(self.shown),
            _ => return,
        };
        let no_pictures = self.ready.is_empty() && behind > BEHIND;
        let no_sound = self.sound.is_served() && self.sound.is_dry();
        if no_pictures || no_sound {
            let what = if no_pictures { "pictures" } else { "sound" };
            let again = self.ran_out.is_some_and(|t| t.elapsed() < STEADY);
            self.cushion = CUSHION_HELD[usize::from(again)];
            log::info!(
                "videod: out of {what} at frame {}: holding until {} s more are here",
                self.shown,
                self.cushion
            );
            self.tell_sound_to(self.shown, false, out);
            self.cue = Some((self.shown, Instant::now()));
        }
    }

    /// Have the sound play from here (or pause, if that's how it is): at once, or
    /// once enough is here to go with it.
    fn play_sound(&mut self, out: &mut impl FnMut(Out)) {
        self.cue = None;
        // Someone asked for this: it's to start soon, even if it may not go on for long.
        self.cushion = CUSHION;
        if self.playing && self.sound.is_open() && !self.stocked() {
            // A film's sound gets ready where it's held.
            if self.sound.is_served() && self.held != Some(self.here()) {
                self.tell_sound_to(self.here(), false, out);
            }
            self.cue = Some((self.here(), Instant::now()));
        } else {
            self.tell_sound(self.here(), out);
        }
    }

    /// Start the sound if it's been waiting for frames and they're ready.
    fn start_sound(&mut self, out: &mut impl FnMut(Out)) {
        if let Some((frame, since)) = self.cue
            && (self.stocked() || !self.sound.is_open())
        {
            self.cue = None;
            if self.cushion > CUSHION {
                self.ran_out = Some(Instant::now());
                log::info!("videod: going on after {:.1} s", since.elapsed().as_secs_f64());
            }
            self.tell_sound(frame, out);
        }
    }

    /// Say which frame is showing.
    fn tell_position(&mut self, out: &mut impl FnMut(Out)) {
        self.told = Some(Instant::now());
        out(Out::Position { frame: self.shown, playing: self.playing });
    }

    /// Have the sound play (or pause) from frame `frame`, as the video now does.
    fn tell_sound(&mut self, frame: u32, out: &mut impl FnMut(Out)) {
        self.tell_sound_to(frame, self.playing, out);
    }

    fn tell_sound_to(&mut self, frame: u32, playing: bool, out: &mut impl FnMut(Out)) {
        let seq = self.sound.next_set();
        self.set_at = Some(Instant::now());
        self.waiting = None;
        self.own = false;
        self.held = (!playing).then_some(frame);
        out(Out::Sound { frame, playing, seq });
    }

    /// What frames are timed by now: the sound, unless there's none (or it
    /// didn't say where it was in time).
    fn follow(&mut self) -> Follow {
        let f = self.sound.follow(monotonic_ns());
        if let (Follow::At { playing, .. }, Some(at)) = (f, self.set_at) {
            self.set_at = None;
            let ms = at.elapsed().as_secs_f64() * 1e3;
            log::debug!("videod: the sound said where it is {ms:.0} ms after the set (playing {playing})");
        }
        if self.own {
            // A sound slow to start (one a server converts as it plays takes a
            // second or two) is followed once it says where it is, rather than
            // left to run that far off the picture.
            if let Follow::At { .. } = f {
                log::info!("videod: the sound said where it is at last; following it again");
                self.own = false;
                return f;
            }
            return Follow::Own;
        }
        match f {
            Follow::Wait if self.playing => {
                let since = *self.waiting.get_or_insert_with(Instant::now);
                if since.elapsed() >= self.sound.patience() {
                    log::info!("videod: the sound didn't say where it is; keeping time without it");
                    self.own = true;
                    self.clock = None;
                    return Follow::Own;
                }
            }
            Follow::At { .. } | Follow::Own => self.waiting = None,
            Follow::Wait => {}
        }
        f
    }

    /// Seconds into the video frame `frame` is shown at.
    fn time_of(&self, frame: u32) -> f64 {
        f64::from(frame) / self.frame_rate
    }

    fn frame_at(&self, time: f64) -> u32 {
        (time * self.frame_rate).round().max(0.0) as u32
    }

    /// How long the source may wait: no later than the next frame is due.
    fn wait(&mut self) -> Duration {
        let Some(&Ready { time, .. }) = self.ready.front().filter(|_| self.playing) else { return TICK };
        let position = match self.follow() {
            Follow::At { position, playing: true } => position,
            Follow::At { .. } | Follow::Wait => return TICK,
            Follow::Own => match self.clock {
                Some((start, from)) => from + start.elapsed().as_secs_f64(),
                None => return TICK,
            },
        };
        Duration::from_secs_f64((time - position).max(0.0)).min(TICK)
    }

    /// Hand out the frame that's due, if one is; say when the end is reached.
    fn show(&mut self, source: &mut dyn Source, out: &mut impl FnMut(Out)) -> Result<(), String> {
        if self.show_next {
            if let Some(r) = self.ready.pop_front() {
                self.show_next = false;
                self.shown = self.frame_at(r.time);
                out(Out::Show(r.index));
                if let Some((asked, frame)) = self.seeking.take() {
                    let ms = asked.elapsed().as_secs_f64() * 1e3;
                    log::debug!("videod: a seek to frame {frame} showed frame {} in {ms:.0} ms", self.shown);
                }
                self.tell_position(out);
            }
        } else if let Some(&Ready { index, time }) = self.ready.front().filter(|_| self.playing) {
            // The next one waiting is due as well: skip; due: show.
            let mut heard = None;
            let position = match self.follow() {
                Follow::At { position, playing: true } => {
                    heard = Some(position);
                    Some(position)
                }
                Follow::At { .. } | Follow::Wait => None,
                Follow::Own => {
                    let (start, from) = *self.clock.get_or_insert_with(|| (Instant::now(), time));
                    Some(from + start.elapsed().as_secs_f64())
                }
            };
            let due = |r: &Ready| position.is_some_and(|p| p >= r.time);
            if self.ready.get(1).is_some_and(due) {
                self.ready.pop_front();
                source.requeue(index)?;
                self.sync.skipped += 1;
            } else if due(&Ready { index, time }) {
                if let Some(position) = heard {
                    self.sync.shown(position - time);
                }
                self.ready.pop_front();
                out(Out::Show(index));
                self.shown = self.frame_at(time);
                if self.told.is_none_or(|t| t.elapsed() >= POSITION_EVERY) {
                    self.tell_position(out);
                }
            }
        }
        if self.drained && self.ready.is_empty() && !self.show_next && !self.ended {
            self.ended = true;
            self.playing = false;
            out(Out::Ended);
            self.tell_sound(self.shown, out);
            self.tell_position(out);
        }
        Ok(())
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
        let r = start_with(n, frame_rate, Arc::default());
        (r.tx, r.rx)
    }

    /// What the player told the sound: frame, playing, set number.
    type SoundSet = (u32, bool, u64);

    /// A player running on a thread: its command sender, what it says (but the
    /// two below), what it tells the sound, and the positions it tells.
    struct Run {
        tx: mpsc::Sender<Command>,
        rx: mpsc::Receiver<Out>,
        said: mpsc::Receiver<SoundSet>,
        positions: mpsc::Receiver<(u32, bool)>,
        buffering: mpsc::Receiver<bool>,
    }

    /// Run a player following `sound`.
    fn start_with(n: usize, frame_rate: f64, sound: Arc<SoundClock>) -> Run {
        let (tx, commands) = mpsc::channel();
        let (outs, rx) = mpsc::channel();
        let (sets, said) = mpsc::channel();
        let (at, positions) = mpsc::channel();
        let (held, buffering) = mpsc::channel();
        let make = fake::make(4);
        let s = stream(n, 10, frame_rate);
        std::thread::spawn(move || {
            run(&make, s, sound, &commands, |o| match o {
                Out::Sound { frame, playing, seq } => _ = sets.send((frame, playing, seq)),
                Out::Position { frame, playing } => _ = at.send((frame, playing)),
                Out::Buffering(b) => _ = held.send(b),
                o => outs.send(o).unwrap(),
            })
        });
        Run { tx, rx, said, positions, buffering }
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

    /// A stream whose frames are shown at `times`, decoded two at a time the wrong
    /// way round, as B-frames are.
    struct Uneven {
        times: Vec<f64>,
        given: usize,
        said: Arc<Times>,
    }

    impl Demux for Uneven {
        fn frames(&self) -> u32 {
            self.times.len() as u32
        }
        fn frame_rate(&self) -> f64 {
            100.0
        }
        fn times(&self) -> Option<Arc<Times>> {
            Some(self.said.clone())
        }
        fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
            // The stand-in decoder gives each unit's frame at once: say both times of
            // a pair with its first.
            if self.given.is_multiple_of(2) {
                for &t in self.times.iter().skip(self.given).take(2).rev() {
                    self.said.push(t);
                }
            }
            self.given += 1;
            Ok((self.given <= self.times.len()).then(Vec::new))
        }
        fn seek(&mut self, _: u32) -> Result<u32, String> {
            self.said.clear();
            self.given = 0;
            Ok(0)
        }
    }

    #[test]
    fn frames_are_shown_at_their_own_times_not_a_fixed_rate_apart() {
        // At 100 a second frame 3 would be due 30 ms in; it's shown at 300.
        let times = vec![0.0, 0.01, 0.02, 0.3, 0.31, 0.32];
        let demux = Box::new(Uneven { times, given: 0, said: Arc::default() });
        let (tx, commands) = mpsc::channel();
        let (outs, rx) = mpsc::channel();
        std::thread::spawn(move || {
            run(&fake::make(6), demux, Arc::default(), &commands, |o| _ = outs.send(o));
        });
        tx.send(Command::Play).unwrap();
        let (mut playing_since, mut shown, mut at) = (None, 0, None);
        loop {
            match next(&rx) {
                Out::Show(i) => {
                    shown += 1;
                    playing_since.get_or_insert_with(Instant::now);
                    let _ = tx.send(Command::Release(i));
                }
                // The slider's place goes by the time too: 0.3 s is frame 30.
                Out::Position { frame, .. } if frame >= 30 => {
                    at.get_or_insert_with(|| playing_since.unwrap().elapsed());
                }
                Out::Ended => break,
                _ => {}
            }
        }
        assert!(shown >= 4, "{shown} shown");
        let at = at.expect("the last frames' place was told");
        assert!(at >= Duration::from_millis(250), "shown at its own time: {at:?}");
    }

    #[test]
    fn a_seek_waits_for_the_buffers_the_decoder_needs() {
        /// Says what's asked of it, and is ready to seek once it's been given a buffer.
        struct Stuck(mpsc::Sender<&'static str>, bool);
        impl Source for Stuck {
            fn poll(&mut self, wait: Duration) -> Result<Polled, String> {
                std::thread::sleep(wait.min(Duration::from_millis(1)));
                Ok(Polled::Idle)
            }
            fn requeue(&mut self, _: u32) -> Result<(), String> {
                self.1 = true;
                let _ = self.0.send("given back");
                Ok(())
            }
            fn settle(&mut self) -> Result<bool, String> {
                Ok(self.1)
            }
            fn seek(&mut self, _: u32) -> Result<u32, String> {
                let _ = self.0.send("seek");
                Ok(20)
            }
        }
        let (did, does) = mpsc::channel();
        let make: MakeSource = Arc::new(move |_| Ok(Box::new(Stuck(did.clone(), false)) as Box<dyn Source>));
        let (tx, commands) = mpsc::channel();
        let (outs, rx) = mpsc::channel();
        let player = std::thread::spawn(move || {
            run(&make, stream(90, 10, 30.0), Arc::default(), &commands, |o| _ = outs.send(o));
        });
        tx.send(Command::Seek(25)).unwrap();
        tx.send(Command::Play).unwrap();
        assert!(does.recv_timeout(Duration::from_millis(50)).is_err(), "it should wait");
        tx.send(Command::Release(3)).unwrap();
        assert_eq!(does.recv_timeout(Duration::from_secs(1)), Ok("given back"));
        assert_eq!(does.recv_timeout(Duration::from_secs(1)), Ok("seek"));
        // What came while it waited is followed after.
        let played = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(1)).ok())
            .any(|o| matches!(o, Out::Position { frame: _, playing: true }));
        assert!(played);
        drop(tx);
        player.join().unwrap();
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
    fn an_exact_seek_shows_that_frame_and_none_of_those_before_it() {
        let Run { tx, rx, positions, .. } = start_with(40, 50.0, Arc::default());
        let Out::Ready { buffers, .. } = next(&rx) else { panic!("not ready first") };
        let mut last = shown(&rx);
        assert_eq!(positions.recv_timeout(Duration::from_secs(5)), Ok((0, false)));
        // On within a group; to the one just after, decoded already; back; a keyframe;
        // and past the end, which shows the last there is.
        for (to, lands) in [(17, 17), (18, 18), (13, 13), (20, 20), (39, 39), (90, 39), (1, 1)] {
            tx.send(Command::SeekExactly(to)).unwrap();
            let now = shown(&rx);
            assert_eq!(fake::frame_in(&buffers[now as usize]), lands, "to {to}");
            assert_eq!(positions.recv_timeout(Duration::from_secs(5)), Ok((u32::from(lands), false)));
            tx.send(Command::Release(last)).unwrap();
            last = now;
            // At the film's end that's said too.
            while let Ok(o) = rx.recv_timeout(Duration::from_millis(30)) {
                assert!(matches!(o, Out::Ended), "nothing more is shown");
                let _ = positions.recv_timeout(Duration::from_secs(5));
            }
        }
    }

    #[test]
    fn exact_seeks_a_little_way_on_dont_start_from_a_keyframe_again() {
        let Run { tx, rx, positions, .. } = start_with(100, 50.0, Arc::default());
        let Out::Ready { buffers, .. } = next(&rx) else { panic!("not ready first") };
        let mut last = shown(&rx);
        let _ = positions.recv_timeout(Duration::from_secs(5));
        // As a faster part is shown: each before the one before is given back.
        for to in [6u32, 12, 18, 24, 48, 49, 75, 99] {
            tx.send(Command::SeekExactly(to)).unwrap();
            let now = shown(&rx);
            assert_eq!(u32::from(fake::frame_in(&buffers[now as usize])), to);
            assert_eq!(positions.recv_timeout(Duration::from_secs(5)), Ok((to, false)));
            tx.send(Command::Release(last)).unwrap();
            last = now;
        }
        // One that's asked for while another's on its way takes its place.
        tx.send(Command::SeekExactly(5)).unwrap();
        tx.send(Command::SeekExactly(9)).unwrap();
        loop {
            let Out::Show(i) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else { continue };
            tx.send(Command::Release(last)).unwrap();
            last = i;
            if fake::frame_in(&buffers[i as usize]) == 9 {
                break;
            }
        }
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
        let Run { tx, rx, said, .. } = start_with(90, 30.0, clock.clone());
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
    fn a_seek_while_playing_starts_the_sound_once_frames_past_it_are_ready() {
        let clock = Arc::new(SoundClock::default());
        clock.opened();
        let Run { tx, rx, said, .. } = start_with(90, 30.0, clock.clone());
        let set = || said.recv_timeout(Duration::from_secs(1)).unwrap();
        let Out::Ready { buffers, .. } = next(&rx) else { panic!() };
        // The picture holds three of the four buffers: one frame at most is ready.
        let mut held = vec![shown(&rx)];
        tx.send(Command::Play).unwrap();
        assert_eq!(set(), (0, true, 1));
        clock.heard(0.07, monotonic_ns(), true, 1);
        while held.len() < 3 {
            held.push(shown(&rx));
        }
        tx.send(Command::Seek(45)).unwrap();
        assert_eq!(set(), (40, false, 2), "held at once where the seek landed");
        let i = shown(&rx);
        assert_eq!(fake::frame_in(&buffers[i as usize]), 40);
        assert!(said.recv_timeout(Duration::from_millis(200)).is_err(), "no frames past it yet");
        for i in held {
            tx.send(Command::Release(i)).unwrap();
        }
        assert_eq!(set(), (40, true, 3), "they're ready");

        // Played straight after a seek while paused, it's from the new place.
        tx.send(Command::Pause).unwrap();
        assert!(!set().1);
        tx.send(Command::Seek(70)).unwrap();
        tx.send(Command::Play).unwrap();
        assert_eq!(set().0, 70);
        tx.send(Command::Release(i)).unwrap();
        loop {
            let (frame, playing, _) = set();
            assert_eq!(frame, 70);
            if playing {
                break;
            }
        }
    }

    #[test]
    fn a_sound_taken_over_while_waited_for_isnt_waited_for_any_more() {
        let clock = Arc::new(SoundClock::default());
        clock.set_patience(Duration::from_secs(20));
        clock.opened();
        let (tx, commands) = mpsc::channel();
        let (outs, rx) = mpsc::channel();
        let sound = clock.clone();
        std::thread::spawn(move || {
            run(&fake::make(4), stream(90, 10, 30.0), sound, &commands, |o| _ = outs.send(o));
        });
        tx.send(Command::Play).unwrap();
        let said = || {
            std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(2)).ok())
                .find_map(|o| if let Out::Buffering(on) = o { Some(on) } else { None })
        };
        assert_eq!(said(), Some(true));
        // Another video's sound took over.
        clock.closed();
        assert_eq!(said(), Some(false));
    }

    /// A stream with the seconds of it that are here.
    struct Coming(Box<dyn Demux>, Arc<std::sync::Mutex<f64>>);
    impl Demux for Coming {
        fn frames(&self) -> u32 {
            self.0.frames()
        }
        fn frame_rate(&self) -> f64 {
            self.0.frame_rate()
        }
        fn ahead(&self) -> Option<Ahead> {
            let here = self.1.clone();
            Some(Box::new(move || Some(*here.lock().unwrap())))
        }
        fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
            self.0.next_unit()
        }
        fn seek(&mut self, frame: u32) -> Result<u32, String> {
            self.0.seek(frame)
        }
    }

    #[test]
    fn a_servers_film_plays_once_a_cushion_of_it_is_here() {
        let here = Arc::new(std::sync::Mutex::new(0.2));
        let clock = Arc::new(SoundClock::default());
        clock.opened();
        let (tx, commands) = mpsc::channel();
        let (outs, rx) = mpsc::channel();
        let film = Box::new(Coming(stream(90, 10, 30.0), here.clone()));
        std::thread::spawn(move || run(&fake::make(4), film, clock, &commands, |o| _ = outs.send(o)));
        tx.send(Command::Play).unwrap();
        // Waiting, it says so, and the sound isn't told to play.
        let mut buffering = false;
        while let Ok(o) = rx.recv_timeout(Duration::from_millis(500)) {
            match o {
                Out::Sound { .. } => panic!("told to play already"),
                Out::Buffering(on) => buffering = on,
                _ => {}
            }
        }
        assert!(buffering);
        *here.lock().unwrap() = CUSHION;
        let playing = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(1)).ok()).find_map(|o| {
            if let Out::Sound { frame, playing, .. } = o { Some((frame, playing)) } else { None }
        });
        assert_eq!(playing, Some((0, true)));
    }

    /// A server's film of 300 frames at 30 a second playing, its sound from the same
    /// download: the player, how many seconds of the film are here, its sound's clock, and
    /// its buffers.
    struct Served {
        tx: mpsc::Sender<Command>,
        rx: mpsc::Receiver<Out>,
        here: Arc<std::sync::Mutex<f64>>,
        clock: Arc<SoundClock>,
    }

    impl Served {
        fn start() -> Served {
            let here = Arc::new(std::sync::Mutex::new(CUSHION));
            let clock = Arc::new(SoundClock::default());
            clock.set_patience(Duration::from_secs(20));
            clock.set_served();
            clock.opened();
            let (tx, commands) = mpsc::channel();
            let (outs, rx) = mpsc::channel();
            let film = Box::new(Coming(stream(300, 10, 30.0), here.clone()));
            let sound = clock.clone();
            std::thread::spawn(move || run(&fake::make(4), film, sound, &commands, |o| _ = outs.send(o)));
            Served { tx, rx, here, clock }
        }

        /// As [`Served::start`], playing: that, and the number of the set that said so.
        fn playing() -> (Served, u64) {
            let f = Served::start();
            f.tx.send(Command::Play).unwrap();
            loop {
                // Held first, if it's asked before there are pictures.
                if let (0, true, seq) = f.set(SOON).expect("told to play") {
                    return (f, seq);
                }
            }
        }

        /// The next set the sound is told within `wait`, giving buffers back meanwhile.
        fn set(&self, wait: Duration) -> Option<SoundSet> {
            let until = Instant::now() + wait;
            while let Ok(o) = self.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                match o {
                    Out::Sound { frame, playing, seq } => return Some((frame, playing, seq)),
                    Out::Show(i) => _ = self.tx.send(Command::Release(i)),
                    _ => {}
                }
            }
            None
        }

        /// This many seconds of the film are read ahead.
        fn read(&self, secs: f64) {
            *self.here.lock().unwrap() = secs;
        }

        /// The sound runs dry, `at` seconds in, after set `seq`.
        fn dry(&self, at: f64, seq: u64) {
            self.clock.heard(at, monotonic_ns(), true, seq);
            self.clock.heard(at, monotonic_ns() + 50_000_000, true, seq);
        }
    }

    const SOON: Duration = Duration::from_secs(1);
    const A_WHILE: Duration = Duration::from_millis(200);

    #[test]
    fn a_servers_sound_is_held_where_its_to_start_until_enough_of_the_film_is_here() {
        let (f, _) = Served::playing();
        // A seek starts over, held at the new place to get ready there.
        f.read(0.0);
        f.tx.send(Command::Seek(95)).unwrap();
        let (at, playing, seq) = f.set(SOON).unwrap();
        assert_eq!((at, playing), (90, false));
        f.read(CUSHION - 0.5);
        assert_eq!(f.set(A_WHILE), None, "not enough yet");
        f.read(CUSHION);
        assert_eq!(f.set(SOON), Some((90, true, seq + 1)));
    }

    #[test]
    fn a_servers_film_that_runs_out_waits_for_more_each_time_and_a_seek_for_little() {
        let (f, mut last) = Served::playing();
        // The output found nothing to play for a moment, but there's plenty here: not the
        // network's doing.
        f.read(5.0);
        f.dry(0.1, last);
        assert_eq!(f.set(A_WHILE), None);
        for enough in [CUSHION_HELD[0], CUSHION_HELD[1], CUSHION_HELD[1]] {
            f.dry(0.1, last);
            f.read(0.0);
            let (at, playing, held) = f.set(SOON).expect("held");
            assert!(at <= 4 && !playing && held == last + 1, "{at} {playing} {held}");
            f.read(enough - 0.5);
            assert_eq!(f.set(A_WHILE), None, "not until {enough} s are here");
            f.read(enough);
            assert_eq!(f.set(SOON), Some((at, true, held + 1)));
            last = held + 1;
        }
        f.read(0.0);
        f.tx.send(Command::Seek(95)).unwrap();
        assert_eq!(f.set(SOON), Some((90, false, last + 1)));
        f.read(CUSHION);
        assert_eq!(f.set(SOON), Some((90, true, last + 2)));
    }

    #[test]
    fn a_servers_film_out_of_pictures_holds_the_sound_for_them() {
        let f = Served::start();
        f.tx.send(Command::Play).unwrap();
        let mut seq = 0;
        let mut shown = 0;
        // No buffers are given back from here on, so no more pictures come, and the sound
        // runs on. With the film here, that's not the network's doing.
        let mut t = Instant::now();
        while t.elapsed() < Duration::from_millis(900) {
            match f.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Out::Show(_)) => shown += 1,
                Ok(Out::Sound { playing: true, seq: n, .. }) => {
                    assert_eq!(seq, 0, "told once");
                    seq = n;
                    f.clock.heard(0.0, monotonic_ns(), true, n);
                    t = Instant::now();
                }
                Ok(Out::Sound { .. }) => assert_eq!(seq, 0, "held with the film here"),
                _ => {}
            }
        }
        assert!((2..=4).contains(&shown), "{shown}");
        f.read(0.1);
        let (at, playing, held) = f.set(SOON).expect("held");
        assert!(at <= 4 && !playing && held == seq + 1, "back at the last picture: {at} {playing} {held}");
    }

    #[test]
    fn a_sound_that_never_says_where_it_is_is_waited_for_a_while_only() {
        let clock = Arc::new(SoundClock::default());
        clock.opened();
        let Run { tx, rx, .. } = start_with(30, 30.0, clock);
        let Out::Ready { .. } = next(&rx) else { panic!() };
        let first = shown(&rx);
        tx.send(Command::Release(first)).unwrap();
        let t = Instant::now();
        tx.send(Command::Play).unwrap();
        shown(&rx);
        assert!(t.elapsed() >= SOUND_WAIT, "waited: {:?}", t.elapsed());
        assert!(t.elapsed() < SOUND_WAIT + Duration::from_millis(500), "then went on: {:?}", t.elapsed());
    }

    #[test]
    fn a_sound_slow_to_start_is_followed_once_it_does() {
        let clock = Arc::new(SoundClock::default());
        clock.opened();
        let Run { tx, rx, said, .. } = start_with(300, 30.0, clock.clone());
        let Out::Ready { buffers, .. } = next(&rx) else { panic!() };
        let first = shown(&rx);
        tx.send(Command::Release(first)).unwrap();
        tx.send(Command::Play).unwrap();
        let (_, _, seq) = said.recv_timeout(Duration::from_secs(1)).unwrap();
        // No word from the sound: after a while frames go on by the player's own clock.
        let mut frame = 0;
        let t = Instant::now();
        while t.elapsed() < SOUND_WAIT + Duration::from_millis(300) {
            if let Ok(Out::Show(i)) = rx.recv_timeout(Duration::from_millis(50)) {
                frame = fake::frame_in(&buffers[i as usize]);
                tx.send(Command::Release(i)).unwrap();
            }
        }
        assert!(frame > 0, "went on without the sound");
        // Then the sound starts, five seconds in (well ahead of the picture):
        // frames catch up with it rather than keep their own time.
        clock.heard(5.0, monotonic_ns(), true, seq);
        let t = Instant::now();
        while frame < 150 && t.elapsed() < Duration::from_secs(2) {
            if let Ok(Out::Show(i)) = rx.recv_timeout(Duration::from_millis(50)) {
                frame = fake::frame_in(&buffers[i as usize]);
                tx.send(Command::Release(i)).unwrap();
            }
        }
        assert!(frame >= 150, "caught up with the sound: frame {frame} after {:?}", t.elapsed());
        assert!(t.elapsed() < Duration::from_millis(1500), "at once: {:?}", t.elapsed());
    }

    #[test]
    fn waiting_on_the_sound_is_buffering_and_hearing_it_again_ends_that() {
        let clock = Arc::new(SoundClock::default());
        clock.opened();
        clock.set_patience(Duration::from_secs(20));
        let Run { tx, rx, said, buffering, .. } = start_with(300, 30.0, clock.clone());
        let Out::Ready { .. } = next(&rx) else { panic!() };
        let first = shown(&rx);
        tx.send(Command::Release(first)).unwrap();
        let held = || buffering.recv_timeout(Duration::from_secs(2)).expect("buffering said");
        // Played, and the sound says nothing: buffering, once it's been a while.
        let t = Instant::now();
        tx.send(Command::Play).unwrap();
        let (_, _, seq) = said.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(held());
        assert!(t.elapsed() >= httpfile::WAIT_TOLD, "not at once: {:?}", t.elapsed());
        // The sound starts: not any more.
        clock.heard(0.0, monotonic_ns(), true, seq);
        assert!(!held());
        // It runs dry, saying the same place as time goes on: buffering again.
        std::thread::sleep(Duration::from_millis(200));
        clock.heard(0.2, monotonic_ns(), true, seq);
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(100));
            clock.heard(0.2, monotonic_ns(), true, seq);
        }
        assert!(held(), "a sound that stopped moving");
        // Pausing isn't buffering, whatever the sound.
        tx.send(Command::Pause).unwrap();
        assert!(!held());
        while let Ok(o) = rx.recv_timeout(Duration::from_millis(50)) {
            if let Out::Show(i) = o {
                tx.send(Command::Release(i)).unwrap();
            }
        }
        assert!(buffering.recv_timeout(Duration::from_millis(400)).is_err(), "nothing more said");
    }

    #[test]
    fn it_tells_its_position_on_each_change_and_now_and_then_while_playing() {
        let Run { tx, rx, positions, .. } = start_with(40, 50.0, Arc::default());
        let Out::Ready { .. } = next(&rx) else { panic!() };
        let first = shown(&rx);
        let pos = || positions.recv_timeout(Duration::from_secs(2)).expect("a position");
        assert_eq!(pos(), (0, false), "the first frame, paused");
        tx.send(Command::Release(first)).unwrap();
        tx.send(Command::Seek(25)).unwrap();
        let at = shown(&rx);
        assert_eq!(pos(), (20, false), "where the seek landed");
        tx.send(Command::Release(at)).unwrap();
        tx.send(Command::Play).unwrap();
        assert_eq!(pos(), (20, true), "playing from there");
        loop {
            match next(&rx) {
                Out::Show(i) => tx.send(Command::Release(i)).unwrap(),
                Out::Ended => break,
                _ => panic!(),
            }
        }
        // The player says it ended and then where it stopped, from its own thread:
        // that may not be here yet, so wait for it (a position not playing).
        let mut told: Vec<(u32, bool)> = positions.try_iter().collect();
        while told.last().is_none_or(|&(_, playing)| playing) {
            told.push(pos());
        }
        // 20 frames at 50 a second: 0.4 s, so a position or two on the way.
        assert!(told.len() >= 2 && told.len() <= 4, "{told:?}");
        assert_eq!(told.last(), Some(&(39, false)), "the last frame, paused: {told:?}");
        assert!(told.windows(2).all(|w| w[0].0 <= w[1].0), "in order: {told:?}");
    }
}
