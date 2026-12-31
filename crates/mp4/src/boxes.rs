//! The boxes an MP4 file is made of: a length, four letters, and a body.

use std::io::Read;

/// The box `kind` with `body`'s parts in it, one after another.
pub fn make(kind: &[u8; 4], body: &[&[u8]]) -> Vec<u8> {
    let size = 8 + body.iter().map(|b| b.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    // Only `mdat` can outgrow this, and Writer writes that one itself.
    out.extend_from_slice(&u32::try_from(size).expect("a box under 4 GB").to_be_bytes());
    out.extend_from_slice(kind);
    for b in body {
        out.extend_from_slice(b);
    }
    out
}

/// 32-bit numbers as they're stored.
pub fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

pub fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

pub fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// A box's letters, its whole size (`None`: to the end) and its header's.
pub fn header(r: &mut impl Read) -> Option<([u8; 4], Option<u64>, u64)> {
    let mut h = [0u8; 8];
    r.read_exact(&mut h).ok()?;
    let kind = h[4..8].try_into().ok()?;
    match u32::from_be_bytes(h[..4].try_into().ok()?) {
        0 => Some((kind, None, 8)),
        1 => {
            let mut big = [0u8; 8];
            r.read_exact(&mut big).ok()?;
            Some((kind, Some(u64::from_be_bytes(big)), 16))
        }
        n => Some((kind, Some(u64::from(n)), 8)),
    }
}

/// The boxes in a body, as far as they're whole: letters, the whole box, its body.
pub fn each(mut b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8], &[u8])> {
    std::iter::from_fn(move || {
        let mut r = b;
        let (kind, size, head) = header(&mut r)?;
        let size = usize::try_from(size.unwrap_or(b.len() as u64)).ok()?;
        let whole = b.get(..size)?;
        let body = whole.get(usize::try_from(head).ok()?..)?;
        b = &b[size..];
        Some((kind, whole, body))
    })
}

/// The body of the box at `path`, each in the one before.
pub fn find<'a>(b: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(b, |b, kind| each(b).find(|c| c.0 == **kind).map(|c| c.2))
}
