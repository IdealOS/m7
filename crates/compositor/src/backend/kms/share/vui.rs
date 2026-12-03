//! Say in the stream what colours the pixels are.
//!
//! `bcm2835-codec` makes BT.601 YUV whichever way the RGB is converted, and says
//! otherwise or nothing:
//!
//! - The ISP writes full range (JFIF's), whatever colorimetry V4L2 asks it for, and
//!   the encoder's SPS then has no video signal type. A player assumes limited range
//!   and shows darks too dark and lights too bright.
//! - When the encoder reads RGB itself (a screen that fits, no ISP), it converts to
//!   limited-range BT.601 but its SPS says BT.709, which shifts saturated colours.
//!
//! [`signal_bt601`] rewrites each SPS in a coded frame to say what the pixels are:
//! BT.601 matrix, full or limited range, sRGB primaries and transfer. Both were
//! measured on a Pi 4 against the scanout buffer's own pixels.
//!
//! The rewrite puts the video signal type into the SPS's VUI, in place of any that
//! is there, and copies every other bit unchanged. It handles what this encoder
//! writes: an SPS with a VUI and no scaling matrices. Anything else is left as it is.

const VIDEO_FORMAT_UNSPECIFIED: u32 = 5;
/// ITU-T H.273 codes: BT.709 primaries (sRGB's), sRGB transfer, BT.601 matrix.
const PRIMARIES_BT709: u32 = 1;
const TRANSFER_SRGB: u32 = 13;
const MATRIX_BT601: u32 = 6;

const NAL_SPS: u8 = 7;

/// `data` (Annex B) with each SPS rewritten to signal BT.601 in full or limited
/// range, or `None` if there was no SPS this could rewrite.
pub fn signal_bt601(data: &[u8], full_range: bool) -> Option<Vec<u8>> {
    let nals = nal_spans(data);
    let mut out = Vec::with_capacity(data.len() + 8);
    let mut copied = 0;
    let mut changed = false;
    for (start, end) in nals {
        if data[start] & 0x1f != NAL_SPS {
            continue;
        }
        let Some(sps) = rewrite_sps(&data[start..end], full_range) else { continue };
        out.extend_from_slice(&data[copied..start]);
        out.extend_from_slice(&sps);
        copied = end;
        changed = true;
    }
    if !changed {
        return None;
    }
    out.extend_from_slice(&data[copied..]);
    Some(out)
}

/// Each NAL unit's bytes (header included, start code and trailing zeros not).
fn nal_spans(data: &[u8]) -> Vec<(usize, usize)> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut spans = Vec::new();
    for (k, &(_, start)) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map_or(data.len(), |&(code, _)| code);
        // A NAL unit ends with its stop bit, never a zero byte: zeros before the
        // next start code are a 4-byte start code's first byte, or padding.
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            spans.push((start, end));
        }
    }
    spans
}

/// The RBSP inside a NAL unit's payload: emulation prevention bytes removed.
fn unescape(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len());
    let mut zeros = 0;
    for &b in payload {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// An RBSP made safe to put in a NAL unit: 0x03 after two zeros before 0..=3.
fn escape(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + 4);
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn at(data: &[u8], pos: usize) -> u32 {
        (data[pos / 8] >> (7 - pos % 8)) as u32 & 1
    }

    fn bit(&mut self) -> Option<u32> {
        (self.pos < self.data.len() * 8).then(|| {
            self.pos += 1;
            Self::at(self.data, self.pos - 1)
        })
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some(v << 1 | self.bit()?))
    }

    /// An Exp-Golomb code (`ue(v)`; `se(v)` takes the same bits).
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    bits: usize,
}

impl Writer {
    fn bit(&mut self, b: u32) {
        if self.bits.is_multiple_of(8) {
            self.bytes.push(0);
        }
        if let Some(last) = self.bytes.last_mut().filter(|_| b != 0) {
            *last |= 0x80 >> (self.bits % 8);
        }
        self.bits += 1;
    }

    fn bits(&mut self, value: u32, n: u32) {
        for i in (0..n).rev() {
            self.bit(value >> i & 1);
        }
    }
}

/// Where `video_signal_type_present_flag` is in an SPS's RBSP (bit 0 is the first
/// bit after the NAL header), and how many bits the video signal type takes there
/// (the flag and what it introduces), if this SPS is one [`rewrite_sps`] handles.
fn signal_type(rbsp: &[u8]) -> Option<(usize, usize)> {
    let mut r = Bits { data: rbsp, pos: 0 };
    let profile = r.bits(8)?;
    r.bits(16)?; // constraint flags and level
    r.ue()?; // seq_parameter_set_id
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        if r.ue()? == 3 {
            r.bit()?; // separate_colour_plane_flag
        }
        r.ue()?; // bit depths
        r.ue()?;
        r.bit()?; // qpprime_y_zero_transform_bypass_flag
        if r.bit()? == 1 {
            return None; // scaling matrices: not parsed
        }
    }
    r.ue()?; // log2_max_frame_num_minus4
    match r.ue()? {
        0 => {
            r.ue()?;
        }
        1 => {
            r.bit()?;
            r.ue()?;
            r.ue()?;
            for _ in 0..r.ue()? {
                r.ue()?;
            }
        }
        _ => {}
    }
    r.ue()?; // max_num_ref_frames
    r.bit()?; // gaps_in_frame_num_value_allowed_flag
    r.ue()?; // size in macroblocks
    r.ue()?;
    if r.bit()? == 0 {
        r.bit()?; // mb_adaptive_frame_field_flag
    }
    r.bit()?; // direct_8x8_inference_flag
    if r.bit()? == 1 {
        for _ in 0..4 {
            r.ue()?; // cropping
        }
    }
    if r.bit()? == 0 {
        return None; // no VUI
    }
    if r.bit()? == 1 && r.bits(8)? == 255 {
        r.bits(32)?; // sar_width, sar_height
    }
    if r.bit()? == 1 {
        r.bit()?; // overscan_appropriate_flag
    }
    let at = r.pos;
    if r.bit()? == 1 {
        r.bits(4)?; // video_format, video_full_range_flag
        if r.bit()? == 1 {
            r.bits(24)?; // primaries, transfer, matrix
        }
    }
    Some((at, r.pos - at))
}

/// One SPS NAL unit (header and escaped payload) with the video signal type set.
fn rewrite_sps(nal: &[u8], full_range: bool) -> Option<Vec<u8>> {
    let rbsp = unescape(&nal[1..]);
    let (flag, old) = signal_type(&rbsp)?;
    // The stop bit: the last 1. Everything after it is alignment, redone below.
    let stop = (0..rbsp.len() * 8).rev().find(|&i| Bits::at(&rbsp, i) == 1)?;
    let mut w = Writer::default();
    for i in 0..flag {
        w.bit(Bits::at(&rbsp, i));
    }
    w.bit(1); // video_signal_type_present_flag
    w.bits(VIDEO_FORMAT_UNSPECIFIED, 3);
    w.bit(full_range as u32); // video_full_range_flag
    w.bit(1); // colour_description_present_flag
    w.bits(PRIMARIES_BT709, 8);
    w.bits(TRANSFER_SRGB, 8);
    w.bits(MATRIX_BT601, 8);
    for i in flag + old..stop {
        w.bit(Bits::at(&rbsp, i));
    }
    w.bit(1);
    while !w.bits.is_multiple_of(8) {
        w.bit(0);
    }
    let mut out = vec![nal[0]];
    out.extend(escape(&w.bytes));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SPS bcm2835-codec wrote on a Pi 4 (6.12 kernel) for 1920x800 High 4.2,
    /// fed by the ISP.
    const PI_SPS: &str = "2764002aac2b403c032d08000003000800000301e7160001e8480003b9af7bdc03c489a8";
    /// The SPS it wrote for 1920x1080, reading the scanout buffers itself.
    const ENCODER_SPS: &str =
        "2764002aac2b403c0113f2cd40404050000003001000000303ce2c0003d0900007735ef7b807891350";
    const PPS: &[u8] = &[0x28, 0xee, 0x02, 0x5c, 0xb0];
    const IDR: &[u8] = &[0x25, 0x88, 0x80, 0x40];

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn annex_b(nals: &[&[u8]]) -> Vec<u8> {
        nals.iter().flat_map(|n| [&[0, 0, 0, 1][..], n].concat()).collect()
    }

    #[test]
    fn escaping_round_trips() {
        let rbsp = [0, 0, 0, 0, 1, 0, 0, 2, 0, 0, 3, 0, 0, 4, 7];
        let escaped = escape(&rbsp);
        assert_eq!(escaped, [0, 0, 3, 0, 0, 3, 1, 0, 0, 3, 2, 0, 0, 3, 3, 0, 0, 4, 7]);
        assert_eq!(unescape(&escaped), rbsp);
    }

    #[test]
    fn exp_golomb() {
        // 1, 010, 011, 00100: 0, 1, 2, 3.
        let data = [0b1010_0110, 0b0100_0000];
        let mut r = Bits { data: &data, pos: 0 };
        assert_eq!([r.ue(), r.ue(), r.ue(), r.ue()], [Some(0), Some(1), Some(2), Some(3)]);
    }

    /// What `rbsp` says from its video signal type flag on: present, format, full
    /// range, colour description, primaries, transfer, matrix.
    fn signal_of(rbsp: &[u8]) -> [Option<u32>; 7] {
        let (at, _) = signal_type(rbsp).unwrap();
        let mut r = Bits { data: rbsp, pos: at };
        [r.bit(), r.bits(3), r.bit(), r.bit(), r.bits(8), r.bits(8), r.bits(8)]
    }

    /// The stop bit of an RBSP.
    fn stop_bit(rbsp: &[u8]) -> usize {
        (0..rbsp.len() * 8).rev().find(|&i| Bits::at(rbsp, i) == 1).unwrap()
    }

    #[test]
    fn adds_the_video_signal_type_to_the_isp_sps() {
        let sps = hex(PI_SPS);
        let rbsp = unescape(&sps[1..]);
        let (flag, old) = signal_type(&rbsp).expect("the Pi's SPS has a VUI");
        assert_eq!(old, 1, "no video signal type yet");
        let new = rewrite_sps(&sps, true).unwrap();
        let new_rbsp = unescape(&new[1..]);
        assert_eq!(signal_of(&new_rbsp), [Some(1), Some(5), Some(1), Some(1), Some(1), Some(13), Some(6)]);
        // Every bit after the inserted ones is the old SPS's, up to its stop bit.
        let old_stop = stop_bit(&rbsp);
        for i in flag + 1..=old_stop {
            assert_eq!(Bits::at(&new_rbsp, i + 29), Bits::at(&rbsp, i), "bit {i}");
        }
        assert_eq!(new_rbsp.len(), (old_stop + 29 + 1).div_ceil(8));
        // Doing it again changes nothing.
        assert_eq!(rewrite_sps(&new, true).unwrap(), new);
    }

    #[test]
    fn replaces_the_encoders_own_signal_type() {
        // The encoder reading RGB itself says limited-range BT.709 (all three codes 1).
        let sps = hex(ENCODER_SPS);
        let rbsp = unescape(&sps[1..]);
        assert_eq!(signal_of(&rbsp), [Some(1), Some(5), Some(0), Some(1), Some(1), Some(1), Some(1)]);
        let (flag, old) = signal_type(&rbsp).unwrap();
        assert_eq!(old, 30);
        let new = rewrite_sps(&sps, false).unwrap();
        let new_rbsp = unescape(&new[1..]);
        assert_eq!(signal_of(&new_rbsp), [Some(1), Some(5), Some(0), Some(1), Some(1), Some(13), Some(6)]);
        // Same length, and only the transfer and matrix codes differ.
        assert_eq!(new_rbsp.len(), rbsp.len());
        for i in (0..flag + 14).chain(flag + 30..=stop_bit(&rbsp)) {
            assert_eq!(Bits::at(&new_rbsp, i), Bits::at(&rbsp, i), "bit {i}");
        }
    }

    #[test]
    fn rewrites_only_the_sps_in_a_keyframe() {
        let sps = hex(PI_SPS);
        let frame = annex_b(&[&sps, PPS, IDR]);
        let out = signal_bt601(&frame, true).unwrap();
        let spans = nal_spans(&out);
        assert_eq!(spans.len(), 3);
        assert_eq!(&out[spans[0].0..spans[0].1], rewrite_sps(&sps, true).unwrap().as_slice());
        assert_eq!(&out[spans[1].0..spans[1].1], PPS);
        assert_eq!(&out[spans[2].0..spans[2].1], IDR);
        // A P frame has no SPS: nothing to do.
        assert_eq!(signal_bt601(&annex_b(&[&[0x21, 0x9a, 0x01]]), true), None);
    }
}
