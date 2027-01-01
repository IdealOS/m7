//! The sound of a recording of the screen: what audiod plays meanwhile, put in time with
//! the picture.
//!
//! audiod says when each block of sound is heard ([`TapBlock`]), on the clock that the
//! film's start is on too. So the sound is laid down by the time and not by how much of it
//! has come: where there was none, as while the output was closed, there's silence, and a
//! sound card whose clock isn't quite the computer's is put right now and then.

use std::io::PipeReader;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use mp4::flac::{self, BLOCK, Encoder};
use protocol::audio::{TAP_RATE, TapBlock};

/// How far from its time sound may be, in frames: 40 ms, which isn't noticed.
const SLACK: i64 = TAP_RATE as i64 / 25;
/// How much sound has to be that far out before it's moved, as one callback's time may be
/// wrong; or how far out it has to be for that not to matter. 200 ms.
const SURE: i64 = TAP_RATE as i64 / 5;
/// How far behind the picture the sound may be before there's taken to be none.
const LATE: i64 = TAP_RATE as i64;
/// How long to wait at the end for what's heard with the last pictures.
const LAST: Duration = Duration::from_millis(500);

/// A packet, and the frames in it.
pub type Packet = (Vec<u8>, u32);

/// What's played during a film, as it comes.
pub struct Soundtrack {
    coming: Receiver<TapBlock>,
    encoder: Encoder,
    /// Laid down, and not yet coded.
    waiting: Vec<[i16; 2]>,
    /// Frames coded.
    coded: i64,
    /// There's been sound, so what's next has its place.
    placed: bool,
    /// How much sound in a row has been too far from its time.
    astray: i64,
}

/// The track's format.
pub fn format() -> mp4::Format {
    flac::format(TAP_RATE)
}

impl Soundtrack {
    /// From the blocks that come through `pipe`.
    pub fn new(mut pipe: PipeReader) -> std::io::Result<Soundtrack> {
        let (blocks, coming) = channel();
        std::thread::Builder::new().name("recording-sound".into()).spawn(move || {
            loop {
                match TapBlock::read(&mut pipe) {
                    Ok(Some(block)) => {
                        // Nobody takes them once the film's done: audiod stops when this end closes.
                        if blocks.send(block).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        log::warn!("recording: the sound: {e}");
                        break;
                    }
                }
            }
        })?;
        Ok(Soundtrack {
            coming,
            encoder: Encoder::new(),
            waiting: Vec::new(),
            coded: 0,
            placed: false,
            astray: 0,
        })
    }

    /// What goes with the pictures of a film begun at `began` up to `now`, from its start.
    pub fn until(&mut self, now: Duration, began: u64) -> Vec<Packet> {
        while let Ok(block) = self.coming.try_recv() {
            self.lay(&block, began);
        }
        let now = frames(now);
        self.silence(now - LATE);
        self.code(now)
    }

    /// The rest, of a film that ends at `end`.
    pub fn finish(mut self, end: Duration, began: u64) -> Vec<Packet> {
        let (end, since) = (frames(end), Instant::now());
        while self.laid() < end {
            match self.coming.recv_timeout(LAST.saturating_sub(since.elapsed())) {
                Ok(block) => self.lay(&block, began),
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
            }
        }
        self.silence(end);
        let mut packets = self.code(end);
        self.waiting.truncate(usize::try_from(end - self.coded).unwrap_or(0));
        if !self.waiting.is_empty() {
            packets.push((self.encoder.encode(&self.waiting), self.waiting.len() as u32));
        }
        packets
    }

    /// Frames laid down so far.
    fn laid(&self) -> i64 {
        self.coded + self.waiting.len() as i64
    }

    fn lay(&mut self, block: &TapBlock, began: u64) {
        let sound = block.samples.as_chunks::<2>().0;
        let since = i128::from(block.at) - i128::from(began);
        let at = (since * i128::from(TAP_RATE) / 1_000_000_000) as i64;
        let out = at - self.laid();
        self.astray = if out.abs() > SLACK { self.astray + sound.len() as i64 } else { 0 };
        let mut skip = 0;
        if !self.placed || out.abs() > SURE || self.astray > SURE {
            self.silence_for(out);
            skip = usize::try_from(-out).unwrap_or(0).min(sound.len());
            self.astray = 0;
        }
        if skip < sound.len() {
            self.placed = true;
        }
        let sample = |s: f32| (s * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
        self.waiting.extend(sound[skip..].iter().map(|f| f.map(sample)));
    }

    /// Silence up to frame `to`, if it's not got there. None before there's been any sound,
    /// as there may be nothing that plays any.
    fn silence(&mut self, to: i64) {
        if self.placed {
            self.silence_for(to - self.laid());
        }
    }

    fn silence_for(&mut self, frames: i64) {
        let frames = usize::try_from(frames).unwrap_or(0);
        self.waiting.resize(self.waiting.len() + frames, [0; 2]);
    }

    /// Code the whole blocks there are up to frame `to`.
    fn code(&mut self, to: i64) -> Vec<Packet> {
        let ready = usize::try_from(to.min(self.laid()) - self.coded).unwrap_or(0) / BLOCK * BLOCK;
        let packets: Vec<Packet> =
            self.waiting[..ready].chunks(BLOCK).map(|b| (self.encoder.encode(b), BLOCK as u32)).collect();
        self.waiting.drain(..ready);
        self.coded += ready as i64;
        packets
    }
}

fn frames(time: Duration) -> i64 {
    (time.as_nanos() * u128::from(TAP_RATE) / 1_000_000_000) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const BEGAN: u64 = 1_000_000_000_000;
    const SECOND: Duration = Duration::from_secs(1);

    fn block(ms: i64, frames: usize, level: f32) -> TapBlock {
        let at = BEGAN.saturating_add_signed(ms * 1_000_000);
        TapBlock { at, samples: vec![level; 2 * frames] }
    }

    fn track() -> Soundtrack {
        Soundtrack::new(std::io::pipe().unwrap().0).unwrap()
    }

    /// Runs of the same level laid down: it, and how many frames.
    fn runs(t: &Soundtrack) -> Vec<(i16, usize)> {
        t.waiting.chunk_by(|a, b| a == b).map(|r| (r[0][0], r.len())).collect()
    }

    #[test]
    fn sound_starts_with_the_picture_and_gaps_are_silent() {
        let mut t = track();
        t.lay(&block(-500, 4800, 0.25), BEGAN); // over before it began
        assert!(t.waiting.is_empty() && !t.placed);
        t.lay(&block(-50, 4800, 0.5), BEGAN);
        t.lay(&block(50, 4800, 0.5), BEGAN);
        // Nothing for a second, the output being closed.
        t.lay(&block(1150, 4800, 2.0), BEGAN);
        assert_eq!(runs(&t), [(16_384, 7200), (0, 48_000), (32_767, 4800)]);
    }

    #[test]
    fn a_time_thats_wrong_once_is_let_be_and_one_that_stays_so_put_right() {
        let mut t = track();
        for n in 0..10 {
            // 50 ms blocks, one of them 60 ms late.
            t.lay(&block(50 * n + if n == 5 { 60 } else { 0 }, 2400, 0.5), BEGAN);
        }
        assert_eq!(runs(&t), [(16_384, 24_000)]);
        // A card that's fallen behind by 50 ms.
        for n in 10..20 {
            t.lay(&block(50 * n + 50, 2400, 0.5), BEGAN);
        }
        let silent: usize = runs(&t).iter().filter(|r| r.0 == 0).map(|r| r.1).sum();
        assert_eq!((silent, t.laid()), (2400, 21 * 2400));
        // And one that's ahead by as much.
        for n in 20..30 {
            t.lay(&block(50 * n, 2400, 0.5), BEGAN);
        }
        assert_eq!(t.laid(), 30 * 2400);
    }

    #[test]
    fn its_as_long_as_the_film_whatever_came() {
        let length = |packets: &[Packet]| packets.iter().map(|p| p.1).sum::<u32>();
        // Nothing did: no track.
        assert!(track().finish(3 * SECOND, BEGAN).is_empty());
        let (read, mut write) = std::io::pipe().unwrap();
        let mut t = Soundtrack::new(read).unwrap();
        let mut send = |b: TapBlock| {
            write.write_all(&protocol::audio::tap_header(b.at, b.samples.len() as u32 / 2)).unwrap();
            b.samples.iter().for_each(|s| write.write_all(&s.to_le_bytes()).unwrap());
        };
        send(block(0, 4800, 0.5));
        // Then the output closes, and the pictures go on.
        let mut packets = Vec::new();
        let deadline = Instant::now() + 5 * SECOND;
        while packets.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            packets = t.until(3 * SECOND, BEGAN);
        }
        assert_eq!(length(&packets), 2 * 48_000 / 4096 * 4096, "silent until a second ago");
        // More than there are pictures for.
        send(block(3000, 48_000, 0.5));
        packets.extend(t.finish(SECOND * 7 / 2, BEGAN));
        assert_eq!(length(&packets), 48_000 * 7 / 2);
    }
}
