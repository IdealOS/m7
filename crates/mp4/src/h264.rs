//! H.264 as an MP4 holds it: each picture's NAL units with their lengths in front, and
//! the parameter sets apart, in the track's sample entry. Encoders give Annex B, with
//! start codes between the units and the parameter sets among them.

use crate::boxes::{find, make};

const IDR: u8 = 5;
const SPS: u8 = 7;
const PPS: u8 = 8;
/// Marks where a picture starts: an MP4's samples say that.
const DELIMITER: u8 = 9;

/// One access unit, taken apart.
#[derive(Debug, Default, PartialEq)]
pub struct Picture {
    /// The sample to give to [`crate::Writer::add`], without parameter sets.
    pub data: Vec<u8>,
    /// It can be decoded with none before it.
    pub keyframe: bool,
    /// Its parameter sets, if they came with it.
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
}

/// An Annex B access unit as an MP4's sample.
pub fn picture(annex_b: &[u8]) -> Picture {
    let mut p = Picture::default();
    for unit in units(annex_b) {
        match unit[0] & 0x1f {
            SPS => p.sps = Some(unit.to_vec()),
            PPS => p.pps = Some(unit.to_vec()),
            DELIMITER => {}
            kind => {
                p.keyframe |= kind == IDR;
                put(&mut p.data, unit);
            }
        }
    }
    p
}

/// An Annex B access unit as an MP4's sample, its parameter sets left in: for a film
/// whose pictures aren't all coded with the ones in its sample entry.
pub fn with_sets(annex_b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(annex_b.len() + 16);
    for unit in units(annex_b).filter(|u| u[0] & 0x1f != DELIMITER) {
        put(&mut out, unit);
    }
    out
}

fn put(out: &mut Vec<u8>, unit: &[u8]) {
    out.extend_from_slice(&(unit.len() as u32).to_be_bytes());
    out.extend_from_slice(unit);
}

/// The parameter sets in sample entry `entry` (an `avc1`), as they go in front of a
/// keyframe's sample. `None` if it isn't one whose samples have lengths of four bytes, as
/// nearly all do.
pub fn sets(entry: &[u8]) -> Option<Vec<u8>> {
    // The entry's own fields come before the boxes in it.
    let avcc = find(entry.get(8 + 78..)?, &[b"avcC"])?;
    if entry.get(4..8)? != b"avc1" || avcc.get(4)? & 3 != 3 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 5;
    // Five bits say how many SPS there are, then a byte how many PPS.
    for mask in [0x1f, 0xff] {
        let count = avcc.get(at)? & mask;
        at += 1;
        for _ in 0..count {
            let len = usize::from(u16::from_be_bytes(avcc.get(at..at + 2)?.try_into().ok()?));
            put(&mut out, avcc.get(at + 2..at + 2 + len)?);
            at += 2 + len;
        }
    }
    Some(out)
}

/// The units between start codes, without the zeros that may follow each.
fn units(b: &[u8]) -> impl Iterator<Item = &[u8]> {
    let starts: Vec<usize> =
        b.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i + 3).collect();
    (0..starts.len()).filter_map(move |i| {
        let end = starts.get(i + 1).map_or(b.len(), |next| next - 3);
        let unit = &b[starts[i]..end];
        // A unit's own last byte is never zero.
        let len = unit.iter().rposition(|&x| x != 0)? + 1;
        Some(&unit[..len])
    })
}

/// The sample entry (`avc1`) of an H.264 track `width` x `height`, 8-bit 4:2:0, with
/// these parameter sets for all of it. `None` if they can't be H.264's.
pub fn entry(width: u16, height: u16, sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    let [_, profile, compatible, level, ..] = *sps else { return None };
    let (sps_len, pps_len) = (u16::try_from(sps.len()).ok()?, u16::try_from(pps.len()).ok()?);
    // Lengths of four bytes; one SPS; one PPS.
    let head = [1, profile, compatible, level, 0xff, 0xe1];
    // The profiles from High up say the chroma and bit depth again: 4:2:0, 8 and 8.
    let high: &[u8] = if matches!(profile, 66 | 77 | 88) { &[] } else { &[0xfd, 0xf8, 0xf8, 0] };
    let avcc = make(b"avcC", &[&head, &sps_len.to_be_bytes(), sps, &[1], &pps_len.to_be_bytes(), pps, high]);
    let mut fixed = [0u8; 78];
    fixed[7] = 1; // the data reference
    fixed[24..26].copy_from_slice(&width.to_be_bytes());
    fixed[26..28].copy_from_slice(&height.to_be_bytes());
    fixed[28..32].copy_from_slice(&0x0048_0000u32.to_be_bytes()); // 72 dpi
    fixed[32..36].copy_from_slice(&0x0048_0000u32.to_be_bytes());
    fixed[41] = 1; // a picture a sample
    fixed[75] = 24; // the depth
    fixed[76..78].copy_from_slice(&[0xff, 0xff]);
    Some(make(b"avc1", &[&fixed, &avcc]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_access_unit_is_taken_apart() {
        let unit = [
            &[0, 0, 0, 1, 9, 0x10][..],
            &[0, 0, 0, 1, 0x67, 77, 0, 30, 5],
            &[0, 0, 1, 0x68, 1],
            &[0, 0, 0, 1, 0x65, 0, 0, 3, 7],
            &[0, 0, 1, 0x65, 9],
        ]
        .concat();
        let p = picture(&unit);
        assert_eq!(p.sps.as_deref(), Some(&[0x67, 77, 0, 30, 5][..]));
        assert_eq!(p.pps.as_deref(), Some(&[0x68, 1][..]));
        assert!(p.keyframe);
        assert_eq!(p.data, [0, 0, 0, 5, 0x65, 0, 0, 3, 7, 0, 0, 0, 2, 0x65, 9]);
        let whole = with_sets(&unit);
        assert_eq!(whole[..13], [0, 0, 0, 5, 0x67, 77, 0, 30, 5, 0, 0, 0, 2]);
        assert_eq!(whole[15..], p.data);
        assert!(!picture(&[0, 0, 1, 0x41, 9]).keyframe);
        assert_eq!(picture(&[1, 2, 3]), Picture::default(), "no start codes");
    }

    #[test]
    fn an_entry_needs_an_sps() {
        assert!(entry(64, 32, &[0x67], &[0x68]).is_none());
        let main = entry(64, 32, &[0x67, 77, 0, 30], &[0x68, 1]).unwrap();
        let high = entry(64, 32, &[0x67, 100, 0, 30], &[0x68, 1]).unwrap();
        assert_eq!(high.len(), main.len() + 4);
        for entry in [main, high] {
            let got = sets(&entry).unwrap();
            assert_eq!(got[..5], [0, 0, 0, 4, 0x67]);
            assert_eq!(got[8..], [0, 0, 0, 2, 0x68, 1][..], "{got:?}");
            assert!((0..entry.len()).all(|n| sets(&entry[..n]).is_none()), "cut short");
        }
    }
}
