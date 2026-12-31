//! Splitting an H.264 Annex B stream into access units: one coded picture each, with
//! the parameter sets, SEI and delimiters that come before it. The decoder gets one
//! access unit per input buffer, so each buffer's timestamp names one frame.
//!
//! The boundary rules are the common subset of H.264 7.4.1.2.3: a new access unit
//! starts at an access unit delimiter, SEI, SPS, PPS or prefix NAL unit, or at a
//! slice whose `first_mb_in_slice` is 0, once the current one has a slice. Field
//! pairs coded as two pictures come out as two units, which the decoder accepts.

use std::ops::Range;

/// Where each NAL unit starts (its start code, a leading zero byte included) and its
/// header byte.
fn nal_units(data: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let start = if i > 0 && data[i - 1] == 0 { i - 1 } else { i };
            if i + 3 < data.len() {
                out.push((start, i + 3));
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

/// The byte ranges of `data`'s access units, in stream order. Bytes before the first
/// start code are skipped.
pub fn access_units(data: &[u8]) -> Vec<Range<usize>> {
    let nals = nal_units(data);
    let mut out = Vec::new();
    let Some(&(first, _)) = nals.first() else { return out };
    let mut au_start = first;
    let mut seen_slice = false;
    for &(start, header) in &nals {
        let kind = data[header] & 0x1f;
        let slice = matches!(kind, 1 | 5);
        // first_mb_in_slice is ue(v), so it is 0 exactly when its first bit is 1.
        let first_slice = slice && data.get(header + 1).is_some_and(|b| b & 0x80 != 0);
        let opens = matches!(kind, 6..=9 | 14..=18) || first_slice;
        if seen_slice && opens {
            out.push(au_start..start);
            au_start = start;
            seen_slice = false;
        }
        seen_slice |= slice;
    }
    out.push(au_start..data.len());
    out
}

/// Whether access unit `unit` (as [`access_units`] cut it) is an IDR picture: one
/// the decoder can start from, nothing before it needed.
pub fn is_keyframe(unit: &[u8]) -> bool {
    nal_units(unit).iter().any(|&(_, header)| unit[header] & 0x1f == 5)
}

/// Whether `data` has any of a picture in it, not only what goes before one.
pub fn has_picture(data: &[u8]) -> bool {
    nal_units(data).iter().any(|&(_, header)| matches!(data[header] & 0x1f, 1 | 5))
}

/// The stream's sequence and picture parameter sets (SPS and PPS NAL units, start
/// codes included), in order, up to its first slice: what the decoder must read
/// again before a keyframe it seeks to, which needn't repeat them.
pub fn parameter_sets(data: &[u8]) -> Vec<u8> {
    let nals = nal_units(data);
    let mut out = Vec::new();
    for (i, &(start, header)) in nals.iter().enumerate() {
        match data[header] & 0x1f {
            7 | 8 => {
                let end = nals.get(i + 1).map_or(data.len(), |&(next, _)| next);
                out.extend_from_slice(&data[start..end]);
            }
            1 | 5 => break,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A NAL unit with a 4-byte start code: header byte, then payload.
    fn nal(header: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 1, header];
        v.extend_from_slice(payload);
        v
    }

    #[test]
    fn splits_on_parameter_sets_and_first_slices() {
        let sps = nal(0x67, &[0x64, 0x00, 0x28]);
        let pps = nal(0x68, &[0xee, 0x3c]);
        let idr = nal(0x65, &[0x88, 0x84]); // first_mb_in_slice = 0
        let idr2 = nal(0x65, &[0x40, 0x11]); // a second slice of the same picture
        let p = nal(0x41, &[0x9a, 0x02]); // a new picture
        let b = nal(0x01, &[0x9e, 0x03]); // and another, nal_ref_idc 0
        let stream = [&sps[..], &pps, &idr, &idr2, &p, &b].concat();
        let aus = access_units(&stream);
        let lens: Vec<usize> = aus.iter().map(|r| r.len()).collect();
        assert_eq!(lens, vec![sps.len() + pps.len() + idr.len() + idr2.len(), p.len(), b.len()]);
        assert_eq!(aus[0].start, 0);
        assert_eq!(aus.last().unwrap().end, stream.len());
    }

    #[test]
    fn a_delimiter_or_sei_opens_the_next_unit() {
        let aud = nal(0x09, &[0xf0]);
        let sei = nal(0x06, &[0x05, 0x01]);
        let p1 = nal(0x41, &[0x9a]);
        let p2 = nal(0x41, &[0x9b]);
        let stream = [&aud[..], &p1, &aud, &sei, &p2].concat();
        let lens: Vec<usize> = access_units(&stream).iter().map(|r| r.len()).collect();
        assert_eq!(lens, vec![aud.len() + p1.len(), aud.len() + sei.len() + p2.len()]);
    }

    #[test]
    fn three_byte_start_codes_and_leading_junk() {
        let stream = [0xff, 0xfe, 0, 0, 1, 0x65, 0x88, 0, 0, 1, 0x41, 0x9a];
        let aus = access_units(&stream);
        assert_eq!(aus, vec![2..7, 7..12]);
    }

    #[test]
    fn keyframes_and_parameter_sets_are_found() {
        let sps = nal(0x67, &[0x64, 0x00, 0x28]);
        let pps = nal(0x68, &[0xee, 0x3c]);
        let sei = nal(0x06, &[0x05]);
        let idr = nal(0x65, &[0x88, 0x84]);
        let p = nal(0x41, &[0x9a, 0x02]);
        let stream = [&sps[..], &pps, &sei, &idr, &p, &idr].concat();
        let aus = access_units(&stream);
        let keys: Vec<bool> = aus.iter().map(|r| is_keyframe(&stream[r.clone()])).collect();
        assert_eq!(keys, [true, false, true]);
        assert_eq!(parameter_sets(&stream), [&sps[..], &pps].concat(), "not the SEI, nothing after a slice");
        assert!(parameter_sets(&p).is_empty());
        assert!(has_picture(&p) && has_picture(&stream));
        assert!(!has_picture(&[&sps[..], &pps, &sei].concat()));
    }

    #[test]
    fn nothing_without_a_start_code() {
        assert!(access_units(&[1, 2, 3, 4]).is_empty());
        assert!(access_units(&[]).is_empty());
    }
}
