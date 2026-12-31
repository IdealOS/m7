//! Parts of a file made into a new one.
//!
//! The pictures copied for a part start at a keyframe, as only that can be decoded with
//! none before it; for a part that starts elsewhere, the caller codes those up to the next
//! one again ([`Run::Made`]). Then the film has pictures coded with other parameter sets
//! than its sample entry's, and as many readers take only one entry for a track, the sets
//! go in front of each keyframe from there on.
//!
//! Packets of sound are as they're coded
//! too, some 20 ms each, and don't end where pictures do. So the sound's own length is
//! kept to the picture's: each part starts with the packet nearest to what's to be
//! heard then, and it's never further out than half a packet, however many parts.

use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::read::{Movie, Track};
use crate::write::Writer;
use crate::{Format, Kind, Sample, h264};

/// Picture and sound take turns in the file, this many nanoseconds of each.
const TURN: i64 = 500_000_000;
/// The most bytes in a sample.
const MOST: u32 = 256 * 1024 * 1024;

/// What a part's pictures are, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Run {
    /// The film's own, a range of its samples: from a keyframe, up to any that only
    /// pictures shown later come after.
    Copied(Range<usize>),
    /// Coded anew, H.264 as [`h264::with_sets`] has it, a keyframe first. Their `at` is in
    /// the file of them, and their `time` doesn't matter.
    Made(Vec<Sample>),
}

/// A part to keep.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// When it starts in the old film ([`Track::when`]), for its sound.
    pub from: i64,
    pub runs: Vec<Run>,
    /// With no sound.
    pub silent: bool,
}

/// A sample to copy: when it's to start in the new file, and which it is.
struct Copy {
    when: i64,
    track: usize,
    sample: Sample,
    from: From,
    /// Silence before it, in its track's ticks.
    wait: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum From {
    Old,
    /// The old film, with the parameter sets to go in front.
    OldWithSets,
    Made,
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
    if !parts.iter().all(whole) {
        return Err("a part must go from one keyframe to another".into());
    }
    let parts: Vec<Part> = parts
        .iter()
        .map(|p| Part {
            from: picture.when(&samples[p.start]),
            runs: vec![Run::Copied(p.clone())],
            silent: false,
        })
        .collect();
    join(file, movie, &mut std::io::empty(), &parts, out)
}

/// Whether the pictures copied in `r` can be decoded without any others, and all those
/// left out of its last group are shown after them.
fn stands_alone(t: &Track, r: &Range<usize>) -> bool {
    let samples = &t.samples;
    if r.start >= r.end || r.end > samples.len() || !samples[r.start].sync {
        return false;
    }
    let group = (r.start..r.end).rfind(|&i| samples[i].sync).unwrap_or(r.start);
    let last = samples[group..r.end].iter().map(|s| t.when(s)).max();
    let rest = samples[r.end..].iter().take_while(|s| !s.sync).map(|s| t.when(s)).min();
    rest.is_none_or(|rest| last.is_some_and(|last| last < rest))
}

/// As [`cut`], with parts that needn't start or end at keyframes: `made` holds the pictures
/// coded anew for them.
pub fn join<W: Write + Seek>(
    file: &mut (impl Read + Seek),
    movie: &Movie,
    made: &mut (impl Read + Seek),
    parts: &[Part],
    out: W,
) -> Result<W, String> {
    let picture = movie.picture().ok_or("it has no picture")?;
    let samples = &picture.samples;
    let mut runs = parts.iter().flat_map(|p| &p.runs);
    let whole = |r: &Run| match r {
        Run::Copied(r) => stands_alone(picture, r),
        Run::Made(m) => m.first().is_some_and(|s| s.sync),
    };
    if parts.is_empty() || parts.iter().any(|p| p.runs.is_empty()) || !runs.all(whole) {
        return Err("a part must start at a keyframe".into());
    }

    let sounds = movie.tracks.iter().filter(|t| t.format.kind == Kind::Sound && !t.samples.is_empty());
    let tracks: Vec<&Track> = std::iter::once(picture).chain(sounds).collect();
    let mut copies = Vec::new();
    let mut spans = Vec::new();
    let mut ticks = 0i64;
    // Whether any picture so far is a new one.
    let mut mixed = false;
    for p in parts {
        let starts = picture.nanos(ticks);
        for run in &p.runs {
            let new = matches!(run, Run::Made(_));
            mixed |= new;
            let samples = match run {
                Run::Copied(r) => &samples[r.clone()],
                Run::Made(m) => m,
            };
            for &sample in samples {
                let from = match sample.sync && mixed {
                    _ if new => From::Made,
                    true => From::OldWithSets,
                    false => From::Old,
                };
                copies.push(Copy { when: picture.nanos(ticks), track: 0, sample, from, wait: 0 });
                ticks += i64::from(sample.ticks);
            }
        }
        spans.push(Span { from: p.from, starts, ends: picture.nanos(ticks), silent: p.silent });
    }
    for (track, t) in tracks.iter().enumerate().skip(1) {
        copies.extend(sound(t, track, &spans));
    }
    copies.sort_by_key(|c| (c.when / TURN, c.track));
    let sets = if mixed {
        h264::sets(&picture.format.entry).ok_or("its parameter sets can't be told")?
    } else {
        Vec::new()
    };

    let io = |e: std::io::Error| format!("writing the new file: {e}");
    let formats: Vec<Format> = tracks.iter().map(|t| t.format.clone()).collect();
    let mut w = Writer::new(out, formats).map_err(io)?;
    let mut begun = vec![false; tracks.len()];
    let (mut data, mut at, mut made_at) = (Vec::new(), None, None);
    for c in copies {
        let s = c.sample;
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
        data.clear();
        if c.from == From::OldWithSets {
            data.extend_from_slice(&sets);
        }
        if c.from == From::Made {
            read(made, &s, &mut made_at, &mut data)?;
        } else {
            read(file, &s, &mut at, &mut data)?;
        }
        w.add(c.track, &data, s.ticks, s.after, s.sync).map_err(io)?;
    }
    w.finish().map_err(io)
}

/// Add sample `s` of `file`, which is at `at` if that's known, to `data`.
fn read(
    file: &mut (impl Read + Seek),
    s: &Sample,
    at: &mut Option<u64>,
    data: &mut Vec<u8>,
) -> Result<(), String> {
    let io = |e: std::io::Error| format!("reading it: {e}");
    if *at != Some(s.at) {
        file.seek(SeekFrom::Start(s.at)).map_err(io)?;
    }
    if file.take(u64::from(s.size)).read_to_end(data).map_err(io)? < s.size as usize {
        return Err("it's cut short".into());
    }
    *at = Some(s.at + u64::from(s.size));
    Ok(())
}

/// A part, in nanoseconds: when it starts in the old file, and in the new its start and end.
struct Span {
    from: i64,
    starts: i64,
    ends: i64,
    silent: bool,
}

/// The packets of `t` heard in the parts.
fn sound(t: &Track, track: usize, spans: &[Span]) -> Vec<Copy> {
    let mut out = Vec::new();
    // How much of the new track there is.
    let mut ticks = 0i64;
    // After a silent part the sound has run out, as far as the next one's concerned.
    for span in spans.iter().filter(|s| !s.silent) {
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
            let wait = std::mem::take(&mut wait);
            out.push(Copy { when, track, sample: t.samples[i], from: From::Old, wait });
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
