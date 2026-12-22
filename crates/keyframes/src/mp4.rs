//! An MP4 file's keyframes, from its sample tables: which samples are sync
//! samples (`stss`), and when each sample is decoded (`stts`). symphonia's MP4
//! reader times a picture by when it's decoded too (it doesn't apply the
//! composition offsets), so these are the times it gives its keyframes.

use std::io::{Read, Seek, SeekFrom};

use crate::MOST;

/// Boxes at the top looked through for the movie's.
const TOP: usize = 64;

/// What an MP4 file's tables say, and the tables.
pub struct Tables {
    /// The keyframes' times, in nanoseconds and in order, of each video track with a
    /// list of its sync samples: (track, time).
    pub times: Vec<(u64, u64)>,
    /// The body of its `moov` box, and where that is in the file.
    pub moov: Vec<u8>,
    pub at: u64,
}

/// `file`'s tables, or `None` if it isn't MP4 or says no keyframes. It's left
/// anywhere.
pub fn tables(file: &mut (impl Read + Seek)) -> Option<Tables> {
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut first = true;
    for _ in 0..TOP {
        let at = file.stream_position().ok()?;
        let (kind, size, head) = header(file)?;
        if first && kind != *b"ftyp" {
            return None;
        }
        first = false;
        if kind == *b"moov" {
            let size = size?.checked_sub(head)?;
            if size > MOST {
                return None;
            }
            let mut moov = Vec::new();
            file.take(size).read_to_end(&mut moov).ok()?;
            let mut out: Vec<(u64, u64)> =
                boxes(&moov).filter(|b| b.0 == *b"trak").filter_map(|t| track(t.1)).flatten().collect();
            out.sort_by_key(|&(_, time)| time);
            return (!out.is_empty()).then_some(Tables { times: out, moov, at: at.checked_add(head)? });
        }
        file.seek(SeekFrom::Start(at.checked_add(size?)?)).ok()?;
    }
    None
}

/// A video track's keyframes: (track, time in nanoseconds).
fn track(trak: &[u8]) -> Option<Vec<(u64, u64)>> {
    let tkhd = child(trak, b"tkhd")?;
    let id = u32_at(tkhd, if tkhd.first()? == &1 { 20 } else { 12 })?;
    let mdia = child(trak, b"mdia")?;
    if child(mdia, b"hdlr")?.get(8..12)? != b"vide" {
        return None;
    }
    let mdhd = child(mdia, b"mdhd")?;
    let scale = u64::from(u32_at(mdhd, if mdhd.first()? == &1 { 20 } else { 12 })?);
    let stbl = child(child(mdia, b"minf")?, b"stbl")?;
    let sync = table(child(stbl, b"stss")?, 1)?;
    let runs = table(child(stbl, b"stts")?, 2)?;
    if scale == 0 {
        return None;
    }
    // Walk the runs of equal durations alongside the sync samples, in order.
    let (mut sample, mut ticks, mut out) = (1u64, 0u64, Vec::with_capacity(sync.len()));
    let mut sync = sync.into_iter().map(|s| u64::from(s[0])).peekable();
    for run in runs {
        let (count, delta) = (u64::from(run[0]), u64::from(run[1]));
        while let Some(&s) = sync.peek().filter(|&&s| s < sample + count) {
            let t = ticks + s.checked_sub(sample)? * delta;
            out.push((u64::from(id), u64::try_from(u128::from(t) * 1_000_000_000 / u128::from(scale)).ok()?));
            sync.next();
        }
        sample += count;
        ticks += count * delta;
    }
    Some(out)
}

/// A full box's table: its entries of `width` 32-bit numbers.
fn table(b: &[u8], width: usize) -> Option<Vec<Vec<u32>>> {
    let count = usize::try_from(u32_at(b, 4)?).ok()?;
    let body = b.get(8..8 + count.checked_mul(4 * width)?)?;
    Some(
        body.chunks_exact(4 * width)
            .map(|e| (0..width).map(|i| u32_at(e, 4 * i).unwrap_or(0)).collect())
            .collect(),
    )
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A box's type, its whole size (`None`: to the end) and its header's.
fn header(file: &mut impl Read) -> Option<([u8; 4], Option<u64>, u64)> {
    let mut h = [0u8; 8];
    file.read_exact(&mut h).ok()?;
    let kind = h[4..8].try_into().ok()?;
    match u32::from_be_bytes(h[..4].try_into().ok()?) {
        0 => Some((kind, None, 8)),
        1 => {
            let mut big = [0u8; 8];
            file.read_exact(&mut big).ok()?;
            Some((kind, Some(u64::from_be_bytes(big)), 16))
        }
        n => Some((kind, Some(u64::from(n)), 8)),
    }
}

/// The boxes in a box's body, as far as they're whole: type and body.
fn boxes(mut b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let mut r = b;
        let (kind, size, head) = header(&mut r)?;
        let size = usize::try_from(size.unwrap_or(b.len() as u64)).ok()?;
        let body = b.get(usize::try_from(head).ok()?..size)?;
        b = b.get(size..)?;
        Some((kind, body))
    })
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).find(|c| c.0 == *kind).map(|c| c.1)
}
