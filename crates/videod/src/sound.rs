//! A video's sound, which audiod plays from the same file: the link to it
//! ([`link`]), and its clock ([`SoundClock`]), which the player shows frames by.
//!
//! The player numbers each play, pause and seek ([`SoundClock::next_set`]) and
//! the link passes it on to audiod (`sound_set`); audiod's clocks say which set
//! they follow, so one from before the latest is never shown by. Until the
//! sound is open, after it ends, or if there's none, the player keeps time
//! itself.

use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};

use bus_client::Client;
use protocol::audio::{self, SoundEvent, SoundSetParams};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

/// What the player times frames by now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Follow {
    /// Its own clock: there's no sound to follow.
    Own,
    /// The sound, which hasn't said where it is since the last set.
    Wait,
    /// The sound, heard `position` seconds in now.
    At { position: f64, playing: bool },
}

#[derive(Debug, Default)]
struct State {
    /// How long frames wait for the sound after a set, if not the default.
    patience: Option<std::time::Duration>,
    /// audiod has the sound open.
    open: bool,
    /// The sound has played to its end since the last set.
    ended: bool,
    /// The latest set, and the last one a clock was heard after.
    seq: u64,
    heard: u64,
    /// The latest clock after the latest set: position, when, playing.
    clock: Option<(f64, u64, bool)>,
    /// Playing, the sound has said the same position since this moment: it
    /// ran dry (its server went quiet).
    still_since: Option<u64>,
    /// It's a file on a server, read ahead over a connection of its own.
    reads_ahead: bool,
    /// How much of the file was read ahead of it, as a part of all of it, last said
    /// after the latest set.
    ahead: Option<f64>,
}

/// How much of a sound is read ahead of where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReadAhead {
    /// It doesn't come from a server's file: there's nothing to wait for.
    Here,
    /// It hasn't said since the last set.
    Unsaid,
    /// This part of all of it: 1 if that's the rest.
    Part(f64),
}

/// How long a playing sound stays at one position before it's taken to be held
/// up, in nanoseconds: a little more than audiod's own steps.
const STILL: u64 = 300_000_000;

/// Where a video's sound is, shared by the link (which hears it) and the
/// player (which follows it).
#[derive(Debug, Default)]
pub struct SoundClock(Mutex<State>);

impl SoundClock {
    /// The player played, paused or seeked: the number of the set saying so.
    /// Clocks heard before it no longer count.
    pub fn next_set(&self) -> u64 {
        let mut s = self.0.lock().unwrap();
        s.seq += 1;
        s.clock = None;
        s.still_since = None;
        s.ended = false;
        s.ahead = None;
        s.seq
    }

    /// What to time frames by at `now` ([`audio::monotonic_ns`]).
    pub fn follow(&self, now: u64) -> Follow {
        let s = self.0.lock().unwrap();
        if !s.open || s.ended {
            return Follow::Own;
        }
        match s.clock {
            None => Follow::Wait,
            Some((position, at, playing)) => {
                // `at` may be ahead: the moment a frame given to the output is heard.
                // A sound that's stopped moving isn't run on past where it stopped.
                let moving = playing && s.still_since.is_none();
                let since = if moving { now.saturating_sub(at) as f64 / 1e9 } else { 0.0 };
                Follow::At { position: position + since, playing }
            }
        }
    }

    /// Whether the sound, playing, has stayed at one position for a while at
    /// `now`: audiod ran out of it (a server's sound held up on the network).
    pub fn stalled(&self, now: u64) -> bool {
        let s = self.0.lock().unwrap();
        s.open && !s.ended && s.still_since.is_some_and(|t| now.saturating_sub(t) >= STILL)
    }

    /// Whether the sound, playing, said the same position twice: it ran dry, if only
    /// just.
    pub fn is_dry(&self) -> bool {
        let s = self.0.lock().unwrap();
        s.open && !s.ended && s.still_since.is_some()
    }

    /// How much of the sound is read ahead.
    pub fn read_ahead(&self) -> ReadAhead {
        let s = self.0.lock().unwrap();
        match s.ahead {
            _ if !s.reads_ahead || !s.open || s.ended => ReadAhead::Here,
            None => ReadAhead::Unsaid,
            Some(part) => ReadAhead::Part(part),
        }
    }

    pub(crate) fn set_reads_ahead(&self) {
        self.0.lock().unwrap().reads_ahead = true;
    }

    pub(crate) fn read(&self, part: f64, seq: u64) {
        let mut s = self.0.lock().unwrap();
        if seq == s.seq {
            s.ahead = Some(part);
        }
    }

    /// How long frames wait for the sound to say where it is after a play or
    /// seek: longer for a sound from a server, which can take seconds to start.
    pub fn patience(&self) -> std::time::Duration {
        self.0.lock().unwrap().patience.unwrap_or(crate::player::SOUND_WAIT)
    }

    pub(crate) fn set_patience(&self, wait: std::time::Duration) {
        self.0.lock().unwrap().patience = Some(wait);
    }

    /// Whether audiod has the sound open.
    pub fn is_open(&self) -> bool {
        self.0.lock().unwrap().open
    }

    pub(crate) fn opened(&self) {
        self.0.lock().unwrap().open = true;
    }

    pub(crate) fn heard(&self, position: f64, at: u64, playing: bool, seq: u64) {
        let mut s = self.0.lock().unwrap();
        if seq == s.seq {
            s.still_since = match s.clock {
                Some((was, since, true)) if playing && at > since && (position - was).abs() < 1e-6 => {
                    Some(s.still_since.unwrap_or(since))
                }
                _ => None,
            };
            s.clock = Some((position, at, playing));
            s.heard = seq;
        }
    }

    fn ended(&self) {
        let mut s = self.0.lock().unwrap();
        // Only an end heard after the latest set: an older one is history.
        if s.heard == s.seq {
            s.ended = true;
        }
    }

    pub(crate) fn closed(&self) {
        let mut s = self.0.lock().unwrap();
        s.open = false;
        s.clock = None;
        s.still_since = None;
    }
}

/// A set for audiod: play or pause from `position` seconds; set number `seq`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Set {
    pub position: f64,
    pub playing: bool,
    pub seq: u64,
}

/// Where a video's sound is.
pub enum From {
    /// The video's file.
    File(OwnedFd),
    /// A file on a web server that takes Range requests, or a live stream.
    Url(audio::SoundParams),
}

/// How long frames wait for a sound from a server to start after a play or seek.
pub const NETWORK_SOUND_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Have audiod play the sound in `from`, telling `clock` where it is and passing
/// on `sets`, until `sets` closes (the video closed) or audiod ends it (there's
/// no sound, or another video's took over).
pub async fn link(bus: Client, from: From, clock: Arc<SoundClock>, mut sets: UnboundedReceiver<Set>) {
    let (params, fds) = match from {
        From::File(file) => (Value::Null, vec![file]),
        From::Url(p) => {
            // A server converting the sound as it plays may take seconds to start.
            clock.set_patience(NETWORK_SOUND_WAIT);
            if p.start.is_none() {
                clock.set_reads_ahead();
            }
            (serde_json::to_value(p).unwrap_or(Value::Null), Vec::new())
        }
    };
    let mut stream = match bus.request_stream_with(audio::SERVICE, audio::method::SOUND, params, fds).await {
        Ok(s) => s,
        Err(e) => {
            log::warn!("videod: no sound: {e:?}");
            return;
        }
    };
    let mut id: Option<String> = None;
    // The latest set before audiod opened the sound: sent once it has.
    let mut pending: Option<Set> = None;
    loop {
        tokio::select! {
            part = stream.next() => match part {
                Some(Ok(v)) => match serde_json::from_value::<SoundEvent>(v) {
                    Ok(SoundEvent::Opened { id: opened, duration }) => {
                        log::info!("videod: sound {opened} open ({duration:?} s); frames follow it");
                        clock.opened();
                        if let Some(set) = pending.take() {
                            send(&bus, &opened, set).await;
                        }
                        id = Some(opened);
                    }
                    Ok(SoundEvent::Clock { position, at, playing, seq }) => clock.heard(position, at, playing, seq),
                    Ok(SoundEvent::Ahead { part, seq }) => clock.read(part, seq),
                    Ok(SoundEvent::Ended) => clock.ended(),
                    Err(e) => log::warn!("videod: audiod said something odd: {e}"),
                },
                Some(Err(e)) => {
                    // No sound in the file (a silent video), or another's took over.
                    log::info!("videod: sound ended: {e:?}");
                    break;
                }
                None => break,
            },
            set = sets.recv() => match (set, &id) {
                (None, _) => break,
                (Some(set), Some(id)) => send(&bus, id, set).await,
                (Some(set), None) => pending = Some(set),
            },
        }
    }
    clock.closed();
    log::info!("videod: sound closed");
}

async fn send(bus: &Client, id: &str, set: Set) {
    let params =
        SoundSetParams { id: id.to_owned(), position: set.position, playing: set.playing, seq: set.seq };
    let params = serde_json::to_value(params).expect("plain data");
    if let Err(e) = bus.request(audio::SERVICE, audio::method::SOUND_SET, params).await {
        log::warn!("videod: steering the sound: {e:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_follows_the_latest_set_only_and_its_own_clock_without_sound() {
        let c = SoundClock::default();
        assert_eq!(c.follow(0), Follow::Own, "not open");
        c.opened();
        assert_eq!(c.follow(0), Follow::Wait, "open, nothing heard");
        let seq = c.next_set();
        c.heard(1.0, 1_000, true, seq - 1);
        assert_eq!(c.follow(2_000), Follow::Wait, "a clock from before the set");
        c.heard(1.0, 1_000_000_000, true, seq);
        assert_eq!(c.follow(1_500_000_000), Follow::At { position: 1.5, playing: true });
        assert_eq!(c.follow(500_000_000), Follow::At { position: 1.0, playing: true }, "not heard yet");
        c.heard(2.0, 0, false, seq);
        assert_eq!(c.follow(9_000_000_000), Follow::At { position: 2.0, playing: false }, "held");
        c.ended();
        assert_eq!(c.follow(0), Follow::Own, "played out");
        let seq = c.next_set();
        assert_eq!(c.follow(0), Follow::Wait, "a seek after the end follows the sound again");
        c.ended();
        assert_eq!(c.follow(0), Follow::Wait, "an end from before the set");
        c.heard(0.0, 0, false, seq);
        c.closed();
        assert_eq!(c.follow(0), Follow::Own, "closed");
    }

    #[test]
    fn a_sound_that_stops_moving_while_playing_is_stalled_and_held_where_it_stopped() {
        const MS: u64 = 1_000_000;
        let c = SoundClock::default();
        c.opened();
        let seq = c.next_set();
        c.heard(1.0, 1_000 * MS, true, seq);
        c.heard(1.5, 1_500 * MS, true, seq);
        assert!(!c.stalled(1_900 * MS), "moving");
        // It ran dry at 1.5 s: audiod says so again as time goes by.
        c.heard(1.5, 1_550 * MS, true, seq);
        assert!(!c.stalled(1_700 * MS), "not for long yet");
        assert_eq!(c.follow(1_700 * MS), Follow::At { position: 1.5, playing: true }, "held, not run on");
        c.heard(1.5, 1_900 * MS, true, seq);
        assert!(c.stalled(1_900 * MS), "still since 1.5 s of the clock");
        // Sound again: moving, and run on from there.
        c.heard(1.52, 1_920 * MS, true, seq);
        assert!(!c.stalled(2_000 * MS));
        let Follow::At { position, playing: true } = c.follow(2_020 * MS) else { panic!("playing") };
        assert!((position - 1.62).abs() < 1e-9, "{position}");
        // Paused at one place isn't stalled, nor is a new set.
        c.heard(1.6, 2_100 * MS, false, seq);
        c.heard(1.6, 3_100 * MS, false, seq);
        assert!(!c.stalled(4_000 * MS));
        c.heard(1.6, 4_000 * MS, true, seq);
        c.heard(1.6, 4_500 * MS, true, seq);
        c.next_set();
        assert!(!c.stalled(5_000 * MS), "a new set starts afresh");
    }
}
