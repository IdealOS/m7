//! NAL units: what kind each is, and finding them in a file's samples (each after its
//! length) or in a byte stream (each after a start code).

use std::ops::Range;

use crate::Error;

/// The kinds with names here; the rest go by number.
pub const RADL_N: u8 = 6;
pub const RASL_N: u8 = 8;
pub const RASL_R: u8 = 9;
pub const BLA_W_LP: u8 = 16;
pub const BLA_N_LP: u8 = 18;
pub const IDR_W_RADL: u8 = 19;
pub const IDR_N_LP: u8 = 20;
pub const CRA: u8 = 21;
pub const VPS: u8 = 32;
pub const SPS: u8 = 33;
pub const PPS: u8 = 34;
pub const EOS: u8 = 36;
pub const EOB: u8 = 37;

/// A NAL unit's header.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Header {
    pub kind: u8,
    pub layer: u8,
    pub temporal_id: u8,
}

impl Header {
    pub fn of(nal: &[u8]) -> Result<Header, Error> {
        let [a, b, ..] = *nal else { return Err(Error::Short) };
        if a & 0x80 != 0 || b & 7 == 0 {
            return Err(Error::Bad("a NAL unit's header"));
        }
        Ok(Header { kind: a >> 1 & 0x3f, layer: (a & 1) << 5 | b >> 3, temporal_id: (b & 7) - 1 })
    }

    /// A slice segment: some of a picture.
    pub fn is_slice(self) -> bool {
        self.kind <= 9 || self.is_irap()
    }

    /// A picture decoding can start from (IDR, BLA or CRA).
    pub fn is_irap(self) -> bool {
        (BLA_W_LP..=23).contains(&self.kind)
    }

    pub fn is_idr(self) -> bool {
        matches!(self.kind, IDR_W_RADL | IDR_N_LP)
    }

    /// A leading picture that refers to pictures before its random access point, so it
    /// can't be decoded when starting there.
    pub fn is_rasl(self) -> bool {
        matches!(self.kind, RASL_N | RASL_R)
    }

    /// Whether later pictures count their order from this one (8.3.1's prevTid0Pic):
    /// not a leading picture, nor one no other in its layer refers to.
    pub fn is_order_anchor(self) -> bool {
        self.temporal_id == 0
            && !(RADL_N..=RASL_R).contains(&self.kind)
            && !(self.kind <= 14 && self.kind.is_multiple_of(2))
    }
}

/// The units of a sample that has each after its length in `length_size` bytes, as MP4
/// and Matroska keep them. A length past the end is an error, after those before it.
pub fn in_sample(
    sample: &[u8],
    length_size: usize,
) -> impl Iterator<Item = Result<Range<usize>, Error>> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        if at >= sample.len() {
            return None;
        }
        let unit = (|| {
            let head = sample.get(at..at + length_size).ok_or(Error::Short)?;
            let len = head.iter().fold(0usize, |n, &b| n << 8 | usize::from(b));
            let start = at + length_size;
            let end = start.checked_add(len).filter(|&e| e <= sample.len()).ok_or(Error::Short)?;
            Ok(start..end)
        })();
        at = unit.as_ref().map_or(sample.len(), |u| u.end);
        Some(unit)
    })
}

/// The units of a byte stream (Annex B), without their start codes or the zero bytes
/// that may follow one.
pub fn in_stream(data: &[u8]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let end_at = |out: &mut Vec<Range<usize>>, end: usize| {
        if let Some(last) = out.last_mut() {
            last.end = end;
            while last.end > last.start && data[last.end - 1] == 0 {
                last.end -= 1;
            }
        }
    };
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i..i + 3] == [0, 0, 1] {
            end_at(&mut out, i);
            out.push(i + 3..data.len());
            i += 3;
        } else {
            i += 1;
        }
    }
    end_at(&mut out, data.len());
    out.retain(|r| !r.is_empty());
    out
}

/// A byte stream's units, those of each picture together (its access units, 7.4.2.4.4).
pub fn pictures(data: &[u8]) -> Vec<Vec<Range<usize>>> {
    let mut out: Vec<Vec<Range<usize>>> = Vec::new();
    // Whether the last has its slices, so that what may only come before them begins
    // the next.
    let mut full = true;
    for unit in in_stream(data) {
        let bytes = &data[unit.clone()];
        let Ok(header) = Header::of(bytes) else { continue };
        let first = header.is_slice() && bytes.get(2).is_some_and(|b| b & 0x80 != 0);
        let before = matches!(header.kind, VPS..=PPS | 35 | 39 | 41..=44 | 48..=55);
        if full && (first || before) || out.is_empty() {
            out.push(Vec::new());
            full = false;
        }
        full |= header.is_slice();
        if let Some(last) = out.last_mut() {
            last.push(unit);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers() {
        let h = Header::of(&[0x26, 0x01]).unwrap();
        assert_eq!(h, Header { kind: IDR_W_RADL, layer: 0, temporal_id: 0 });
        assert!(h.is_irap() && h.is_idr() && h.is_slice() && h.is_order_anchor());
        assert!(!Header::of(&[0x40, 0x01]).unwrap().is_slice());
        // TRAIL_N, one nothing refers to; RASL_N.
        assert!(!Header::of(&[0x00, 0x01]).unwrap().is_order_anchor());
        assert!(Header::of(&[0x02, 0x01]).unwrap().is_order_anchor());
        assert!(Header::of(&[0x10, 0x01]).unwrap().is_rasl());
        for bad in [&[][..], &[0x26], &[0xa6, 1], &[0x26, 0]] {
            assert!(Header::of(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn units_of_a_sample() {
        let s = [0, 0, 0, 2, 9, 9, 0, 0, 0, 1, 7];
        let units: Result<Vec<_>, _> = in_sample(&s, 4).collect();
        assert_eq!(units.unwrap(), [4..6, 10..11]);
        // Cut short: the first unit, then the error, then nothing.
        let units: Vec<_> = in_sample(&s[..10], 4).collect();
        assert_eq!(units, [Ok(4..6), Err(Error::Short)]);
        assert_eq!(in_sample(&[0xff; 8], 4).collect::<Vec<_>>(), [Err(Error::Short)]);
        assert_eq!(in_sample(&[1], 2).collect::<Vec<_>>(), [Err(Error::Short)]);
    }

    #[test]
    fn units_of_a_stream() {
        let s = [0, 0, 0, 1, 5, 6, 0, 0, 0, 1, 7, 0, 0, 1, 8, 0];
        assert_eq!(in_stream(&s), [4..6, 10..11, 14..15]);
        assert!(in_stream(&[1, 2, 3]).is_empty());
        assert!(in_stream(&[0, 0, 1]).is_empty());
    }
}
