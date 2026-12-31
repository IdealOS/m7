//! Reading a file's sample tables. The file may be anybody's: what it says is checked,
//! and how much is taken from it has a limit.

use std::io::{Read, Seek, SeekFrom};

use crate::boxes::{each, find, header, u32_at, u64_at};
use crate::{Format, Kind};

/// The most bytes of tables, and samples in a track: some 18 hours at 30 a second.
const MOST_MOOV: u64 = 64 * 1024 * 1024;
const MOST_SAMPLES: usize = 2_000_000;
/// Boxes at the top looked through for the movie's.
const TOP: usize = 64;

/// A coded picture, or a packet of sound: where it is in the file, and when it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub at: u64,
    pub size: u32,
    /// When it's decoded, in the track's ticks from its first sample.
    pub time: u64,
    /// How long it lasts, and how long after `time` it's shown.
    pub ticks: u32,
    pub after: i32,
    /// It can be decoded with none before it.
    pub sync: bool,
}

/// A picture or sound track.
#[derive(Debug, Clone)]
pub struct Track {
    pub format: Format,
    pub samples: Vec<Sample>,
    /// What of the track's own time the movie starts at, and nanoseconds into the
    /// movie that this is.
    start: i64,
    delay: i64,
}

impl Track {
    /// `ticks` of its clock, in nanoseconds.
    pub fn nanos(&self, ticks: i64) -> i64 {
        let scale = i128::from(self.format.timescale);
        (i128::from(ticks) * 1_000_000_000 / scale) as i64
    }

    /// When `s` is seen or heard, in nanoseconds into the movie.
    pub fn when(&self, s: &Sample) -> i64 {
        self.delay + self.nanos(s.time as i64 + i64::from(s.after) - self.start)
    }
}

/// What a file holds.
#[derive(Debug, Clone)]
pub struct Movie {
    pub tracks: Vec<Track>,
}

impl Movie {
    /// Read `file`'s tables. It's left anywhere.
    pub fn read(file: &mut (impl Read + Seek)) -> Result<Movie, String> {
        let moov = moov(file)?;
        if find(&moov, &[b"mvex"]).is_some() {
            return Err("it's a fragmented MP4".into());
        }
        let scale = find(&moov, &[b"mvhd"]).and_then(|b| u32_at(b, if b.first()? == &1 { 20 } else { 12 }));
        let scale = scale.filter(|&s| s > 0).ok_or("its header is broken")?;
        let mut tracks = Vec::new();
        for (_, _, trak) in each(&moov).filter(|b| b.0 == *b"trak") {
            let kind = match find(trak, &[b"mdia", b"hdlr"]).and_then(|h| h.get(8..12)) {
                Some(b"vide") => Kind::Picture,
                Some(b"soun") => Kind::Sound,
                _ => continue,
            };
            tracks.push(track(trak, kind, scale)?);
        }
        Ok(Movie { tracks })
    }

    /// The first track of pictures.
    pub fn picture(&self) -> Option<&Track> {
        self.tracks.iter().find(|t| t.format.kind == Kind::Picture)
    }
}

fn moov(file: &mut (impl Read + Seek)) -> Result<Vec<u8>, String> {
    let io = |e: std::io::Error| format!("reading it: {e}");
    file.seek(SeekFrom::Start(0)).map_err(io)?;
    for n in 0..TOP {
        let at = file.stream_position().map_err(io)?;
        let Some((kind, size, head)) = header(file) else { break };
        if n == 0 && kind != *b"ftyp" {
            break;
        }
        if kind == *b"moov" {
            let size = size.and_then(|s| s.checked_sub(head)).ok_or("its header is broken")?;
            if size > MOST_MOOV {
                return Err("its tables are too big".into());
            }
            let mut b = Vec::new();
            file.take(size).read_to_end(&mut b).map_err(io)?;
            return Ok(b);
        }
        let Some(next) = size.filter(|&s| s >= head).and_then(|s| at.checked_add(s)) else { break };
        file.seek(SeekFrom::Start(next)).map_err(io)?;
    }
    Err("it isn't an MP4 file".into())
}

fn track(trak: &[u8], kind: Kind, movie: u32) -> Result<Track, String> {
    let broken = || "a track of it is broken".to_string();
    let mdhd = find(trak, &[b"mdia", b"mdhd"]).ok_or_else(broken)?;
    let timescale = u32_at(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 });
    let timescale = timescale.filter(|&s| s > 0).ok_or_else(broken)?;
    let tkhd = find(trak, &[b"tkhd"]).ok_or_else(broken)?;
    // The matrix, the width and the height end it.
    let turned = if tkhd.first() == Some(&1) { 52 } else { 40 };
    let matrix = tkhd.get(turned..turned + 36).and_then(|m| m.try_into().ok()).ok_or_else(broken)?;
    let side = |at| u32_at(tkhd, at).map(|n| n >> 16).ok_or_else(broken);
    let stbl = find(trak, &[b"mdia", b"minf", b"stbl"]).ok_or_else(broken)?;
    let stsd = find(stbl, &[b"stsd"]).and_then(|b| b.get(8..)).ok_or_else(broken)?;
    let mut entries = each(stsd);
    let entry = entries.next().ok_or_else(broken)?.1.to_vec();
    if entries.next().is_some() {
        return Err("its coding changes partway".into());
    }
    let samples = samples(stbl)?;
    let (start, delay) = edits(trak);
    Ok(Track {
        format: Format {
            kind,
            timescale,
            entry,
            width: side(turned + 36)?,
            height: side(turned + 40)?,
            matrix: Some(matrix),
        },
        samples,
        start,
        delay: (i128::from(delay) * 1_000_000_000 / i128::from(movie)) as i64,
    })
}

/// Where in the track's time the movie starts, and how long into the movie (in its
/// ticks) that is, from the track's first edits. Any after those aren't followed.
fn edits(trak: &[u8]) -> (i64, i64) {
    let Some(b) = find(trak, &[b"edts", b"elst"]) else { return (0, 0) };
    let long = b.first() == Some(&1);
    let mut delay = 0i64;
    for i in 0..8 {
        let edit = if long {
            u64_at(b, 8 + 20 * i).zip(u64_at(b, 16 + 20 * i)).map(|(d, t)| (d as i64, t as i64))
        } else {
            u32_at(b, 8 + 12 * i)
                .zip(u32_at(b, 12 + 12 * i))
                .map(|(d, t)| (i64::from(d), i64::from(t as i32)))
        };
        match edit {
            Some((lasts, -1)) => delay = delay.saturating_add(lasts.max(0)),
            // Past any track's own end, it's nonsense.
            Some((_, time)) if (0..1 << 48).contains(&time) => return (time, delay.min(1 << 40)),
            _ => break,
        }
    }
    (0, 0)
}

/// A table's entries, `width` numbers each, after `skip` bytes of its own.
fn table(b: &[u8], skip: usize, width: usize) -> Option<impl Iterator<Item = &[u8]>> {
    let count = usize::try_from(u32_at(b, skip)?).ok()?;
    let body = b.get(skip + 4..)?.get(..count.checked_mul(4 * width)?)?;
    Some(body.chunks_exact(4 * width))
}

/// Every sample, from the tables that each say something of them.
fn samples(stbl: &[u8]) -> Result<Vec<Sample>, String> {
    let broken = || "its tables are broken".to_string();
    let get = |kind| find(stbl, &[kind]);
    let word = |e: &[u8], i: usize| u32_at(e, 4 * i).unwrap_or(0);

    // Sizes: one for all, or one each.
    let stsz = get(b"stsz").ok_or_else(broken)?;
    let (same, count) = u32_at(stsz, 4).zip(u32_at(stsz, 8)).ok_or_else(broken)?;
    let count = count as usize;
    if count > MOST_SAMPLES {
        return Err("it's too long".into());
    }
    let empty = Sample { at: 0, size: same, time: 0, ticks: 0, after: 0, sync: true };
    let mut out = vec![empty; count];
    if same == 0 {
        for (s, e) in out.iter_mut().zip(table(stsz, 8, 1).ok_or_else(broken)?) {
            s.size = word(e, 0);
        }
    }

    // Times: runs of samples that last as long.
    let (mut i, mut time) = (0, 0u64);
    for e in table(get(b"stts").ok_or_else(broken)?, 4, 2).ok_or_else(broken)? {
        for s in out.iter_mut().skip(i).take(word(e, 0) as usize) {
            (s.time, s.ticks) = (time, word(e, 1));
            time += u64::from(s.ticks);
            i += 1;
        }
    }
    if i < count {
        return Err(broken());
    }
    if let Some(ctts) = get(b"ctts") {
        let mut i = 0;
        for e in table(ctts, 4, 2).ok_or_else(broken)? {
            for s in out.iter_mut().skip(i).take(word(e, 0) as usize) {
                s.after = word(e, 1) as i32;
                i += 1;
            }
        }
    }
    if let Some(stss) = get(b"stss") {
        out.iter_mut().for_each(|s| s.sync = false);
        for e in table(stss, 4, 1).ok_or_else(broken)? {
            if let Some(s) = (word(e, 0) as usize).checked_sub(1).and_then(|i| out.get_mut(i)) {
                s.sync = true;
            }
        }
    }

    // Places: chunks, each of samples one after another.
    let chunks: Vec<u64> = match (get(b"stco"), get(b"co64")) {
        (Some(b), _) => table(b, 4, 1).ok_or_else(broken)?.map(|e| u64::from(word(e, 0))).collect(),
        (None, Some(b)) => table(b, 4, 2).ok_or_else(broken)?.filter_map(|e| u64_at(e, 0)).collect(),
        _ => return Err(broken()),
    };
    let runs = table(get(b"stsc").ok_or_else(broken)?, 4, 3).ok_or_else(broken)?;
    let mut runs = runs.map(|e| (word(e, 0) as usize, word(e, 1))).peekable();
    let (mut i, mut each) = (0, 0);
    for (n, &chunk) in chunks.iter().enumerate() {
        while let Some((_, now)) = runs.next_if(|r| r.0 <= n + 1) {
            each = now;
        }
        let mut at = chunk;
        for s in out.iter_mut().skip(i).take(each as usize) {
            s.at = at;
            at = at.checked_add(u64::from(s.size)).ok_or_else(broken)?;
            i += 1;
        }
    }
    if i < count { Err(broken()) } else { Ok(out) }
}
