//! Parts of a file made into a new one.
//!
//! The pictures of a part go from a keyframe up to another (or the end), as only a
//! keyframe can be decoded with none before it. Packets of sound are as they're coded
//! too, some 20 ms each, and don't end where pictures do. So the sound's own length is
//! kept to the picture's: each part starts with the packet nearest to what's to be
//! heard then, and it's never further out than half a packet, however many parts.

use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::read::{Movie, Track};
use crate::write::Writer;
use crate::{Format, Kind};

/// Picture and sound take turns in the file, this many nanoseconds of each.
const TURN: i64 = 500_000_000;
/// The most bytes in a sample.
const MOST: u32 = 256 * 1024 * 1024;

/// A sample to copy: when it's to start in the new file, and which it is.
struct Copy {
    when: i64,
    track: usize,
    sample: usize,
    /// Silence before it, in its track's ticks.
    wait: u64,
}

/// Write `parts` of `file`, whose tables are `movie`, to `out`, one after another. Each is
/// a range of the first picture track's samples, starting at a keyframe and ending before
/// another or at the end. Its sound tracks come too.
pub fn cut<W: Write + Seek>(
    file: &mut (impl Read + Seek),
    movie: &Movie,
    parts: &[Range<usize>],
    out: W,
) -> Result<W, String> {
    let picture = movie.picture().ok_or("it has no picture")?;
    let samples = &picture.samples;
    let whole = |p: &Range<usize>| {
        p.start < p.end
            && samples.get(p.start).is_some_and(|s| s.sync)
            && (p.end == samples.len() || samples.get(p.end).is_some_and(|s| s.sync))
    };
    if parts.is_empty() || !parts.iter().all(whole) {
        return Err("a part must go from one keyframe to another".into());
    }

    let sounds = movie.tracks.iter().filter(|t| t.format.kind == Kind::Sound && !t.samples.is_empty());
    let tracks: Vec<&Track> = std::iter::once(picture).chain(sounds).collect();
    let mut copies = Vec::new();
    let mut spans = Vec::new();
    let mut ticks = 0i64;
    for p in parts {
        let starts = picture.nanos(ticks);
        for sample in p.clone() {
            copies.push(Copy { when: picture.nanos(ticks), track: 0, sample, wait: 0 });
            ticks += i64::from(samples[sample].ticks);
        }
        spans.push(Span { from: picture.when(&samples[p.start]), starts, ends: picture.nanos(ticks) });
    }
    for (track, t) in tracks.iter().enumerate().skip(1) {
        copies.extend(sound(t, track, &spans));
    }
    copies.sort_by_key(|c| (c.when / TURN, c.track));

    let io = |e: std::io::Error| format!("writing the new file: {e}");
    let formats: Vec<Format> = tracks.iter().map(|t| t.format.clone()).collect();
    let mut w = Writer::new(out, formats).map_err(io)?;
    let mut begun = vec![false; tracks.len()];
    let (mut data, mut at) = (Vec::new(), None);
    for c in copies {
        let s = tracks[c.track].samples[c.sample];
        if c.wait > 0 {
            if begun[c.track] {
                w.stretch(c.track, u32::try_from(c.wait).unwrap_or(u32::MAX));
            } else {
                w.delay(c.track, c.wait);
            }
        }
        begun[c.track] = true;
        if s.size > MOST {
            return Err("its tables are broken".into());
        }
        if at != Some(s.at) {
            file.seek(SeekFrom::Start(s.at)).map_err(|e| format!("reading it: {e}"))?;
        }
        data.clear();
        let got = file.take(u64::from(s.size)).read_to_end(&mut data);
        if got.map_err(|e| format!("reading it: {e}"))? < s.size as usize {
            return Err("it's cut short".into());
        }
        at = Some(s.at + u64::from(s.size));
        w.add(c.track, &data, s.ticks, s.after, s.sync).map_err(io)?;
    }
    w.finish().map_err(io)
}

/// A part, in nanoseconds: when it starts in the old file, and in the new its start and end.
struct Span {
    from: i64,
    starts: i64,
    ends: i64,
}

/// The packets of `t` heard in the parts.
fn sound(t: &Track, track: usize, spans: &[Span]) -> Vec<Copy> {
    let mut out = Vec::new();
    // How much of the new track there is.
    let mut ticks = 0i64;
    for span in spans {
        let mut wait = 0u64;
        let mut lead = t.nanos(ticks) - span.starts;
        let half = |i: usize| t.nanos(i64::from(t.samples[i].ticks)) / 2;
        let hear = |lead: i64| {
            t.samples.partition_point(|s| t.when(s) + t.nanos(i64::from(s.ticks)) / 2 <= span.from + lead)
        };
        let mut i = hear(lead);
        let Some(first) = t.samples.get(i.min(t.samples.len() - 1)) else { continue };
        let packet = t.nanos(i64::from(first.ticks));
        // The sound ran out in the part before: this one's starts where its picture does.
        if lead < -packet {
            wait = behind(t, span.starts, ticks);
            lead = 0;
            i = hear(0);
        }
        // It starts late itself.
        if let Some(s) = t.samples.get(i) {
            let late = t.when(s) - (span.from + lead);
            if late > packet {
                wait += (i128::from(late) * i128::from(t.format.timescale) / 1_000_000_000) as u64;
            }
        }
        while i < t.samples.len() {
            let when = t.nanos(ticks + wait as i64);
            if when + half(i) > span.ends {
                break;
            }
            ticks += wait as i64 + i64::from(t.samples[i].ticks);
            out.push(Copy { when, track, sample: i, wait: std::mem::take(&mut wait) });
            i += 1;
        }
    }
    out
}

/// How many ticks `ticks` is short of `nanos`.
fn behind(t: &Track, nanos: i64, ticks: i64) -> u64 {
    let want = (i128::from(nanos) * i128::from(t.format.timescale) / 1_000_000_000) as i64;
    u64::try_from(want - ticks).unwrap_or(0)
}
