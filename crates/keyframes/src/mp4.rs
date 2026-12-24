//! An MP4 file's keyframes, from its sample tables: which samples are sync
//! samples (`stss`), and when each sample is decoded (`stts`). symphonia's MP4
//! reader times a picture by when it's decoded too (it doesn't apply the
//! composition offsets), so these are the times it gives its keyframes.

use std::io::{Read, Seek, SeekFrom};

use crate::MOST;

/// Boxes at the top looked through for the movie's.
const TOP: usize = 64;
/// The most of an H.265 track's settings (`hvcC`) symphonia takes: it refuses the
/// whole file for more, sound too.
const MOST_HVCC: usize = 1024;
/// A video sample entry's own fields, before the boxes in it.
const VIDEO_ENTRY: usize = 78;
/// NAL units of messages (SEI), before a picture and after: nothing decoding needs.
const SEI: [u8; 2] = [39, 40];

/// What an MP4 file's tables say, and the tables.
pub struct Tables {
    /// The keyframes' times, in nanoseconds and in order, of each video track with a
    /// list of its sync samples: (track, time).
    pub times: Vec<(u64, u64)>,
    /// The body of its `moov` box, and where that is in the file.
    pub moov: Vec<u8>,
    pub at: u64,
    /// Bytes to read as others: where in the file, and what, in order. x265 puts a
    /// message with all its options in a track's settings, too much for symphonia.
    pub over: Vec<(u64, Vec<u8>)>,
}

/// `file`'s tables, or `None` if it isn't MP4 or they're too big. It's left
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
            let at = at.checked_add(head)?;
            let mut over: Vec<_> = boxes(&moov)
                .filter(|b| b.0 == *b"trak")
                .filter_map(|t| settings(t.1))
                .filter_map(|hvcc| {
                    let start = (hvcc.as_ptr() as usize - moov.as_ptr() as usize).checked_sub(8)?;
                    // Its header may be a long one, with the size after the type.
                    if moov.get(start + 4..start + 8)? != b"hvcC" {
                        return None;
                    }
                    Some((at + start as u64, without_messages(hvcc)?))
                })
                .collect();
            over.sort_by_key(|o| o.0);
            return Some(Tables { times: out, moov, at, over });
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

/// The body of an H.265 track's settings, `hvcC`.
fn settings(trak: &[u8]) -> Option<&[u8]> {
    let stbl = child(child(child(trak, b"mdia")?, b"minf")?, b"stbl")?;
    let (_, entry) = boxes(child(stbl, b"stsd")?.get(8..)?).find(|e| matches!(&e.0, b"hvc1" | b"hev1"))?;
    child(entry.get(VIDEO_ENTRY..)?, b"hvcC")
}

/// The whole `hvcC` box with `body`, without its messages and with a `free` box in their
/// place, so nothing after it moves. `None` if it's small enough as it is, too big even
/// so, or not what it should be: then it's read as it is.
fn without_messages(body: &[u8]) -> Option<Vec<u8>> {
    if body.len() <= MOST_HVCC {
        return None;
    }
    let mut kept = body.get(..23)?.to_vec();
    let (mut rest, mut arrays) = (&body[23..], 0u8);
    for _ in 0..body[22] {
        // An array: its units' type, how many, and each after its length.
        let kind = rest.first()? & 0x3f;
        let count = u16::from_be_bytes(rest.get(1..3)?.try_into().ok()?);
        let mut len = 3;
        for _ in 0..count {
            let unit = u16::from_be_bytes(rest.get(len..len + 2)?.try_into().ok()?);
            len += 2 + usize::from(unit);
        }
        let array = rest.get(..len)?;
        if !SEI.contains(&kind) {
            kept.extend_from_slice(array);
            arrays += 1;
        }
        rest = &rest[len..];
    }
    kept[22] = arrays;
    let free = body.len() - kept.len();
    if kept.len() > MOST_HVCC || free < 8 {
        return None;
    }
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&u32::try_from(8 + kept.len()).ok()?.to_be_bytes());
    out.extend_from_slice(b"hvcC");
    out.extend_from_slice(&kept);
    out.extend_from_slice(&u32::try_from(free).ok()?.to_be_bytes());
    out.extend_from_slice(b"free");
    out.resize(8 + body.len(), 0);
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
