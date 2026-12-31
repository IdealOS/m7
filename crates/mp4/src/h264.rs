//! H.264 as an MP4 holds it: each picture's NAL units with their lengths in front, and
//! the parameter sets apart, in the track's sample entry. Encoders give Annex B, with
//! start codes between the units and the parameter sets among them.

use crate::boxes::make;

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
                p.data.extend_from_slice(&(unit.len() as u32).to_be_bytes());
                p.data.extend_from_slice(unit);
            }
        }
    }
    p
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
        assert!(!picture(&[0, 0, 1, 0x41, 9]).keyframe);
        assert_eq!(picture(&[1, 2, 3]), Picture::default(), "no start codes");
    }

    #[test]
    fn an_entry_needs_an_sps() {
        assert!(entry(64, 32, &[0x67], &[0x68]).is_none());
        let main = entry(64, 32, &[0x67, 77, 0, 30], &[0x68, 1]).unwrap();
        let high = entry(64, 32, &[0x67, 100, 0, 30], &[0x68, 1]).unwrap();
        assert_eq!(high.len(), main.len() + 4);
    }
}
