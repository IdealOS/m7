//! The headers of the H.264 that [`crate::encoder`] makes. The graphics code the
//! pictures, and take these from us: they have to say what the structures given to the
//! driver say.
//!
//! The streams are simple: whole frames, one slice each, CABAC, a frame referring only to
//! the one before it, and shown in the order they're coded.

/// `log2_max_frame_num` and `log2_max_pic_order_cnt_lsb`.
pub const FRAME_NUM_BITS: u32 = 8;
pub const ORDER_BITS: u32 = 8;
/// The quantizer that slices' own are relative to.
pub const QP: u8 = 26;

/// What every picture of a stream has in common.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The High profile, or Main.
    pub high: bool,
}

impl Shape {
    pub fn blocks(&self) -> (u32, u32) {
        (self.width.div_ceil(16), self.height.div_ceil(16))
    }

    /// What's cut off at the right and the bottom, in chroma samples.
    pub fn crop(&self) -> (u32, u32) {
        let (w, h) = self.blocks();
        ((w * 16 - self.width) / 2, (h * 16 - self.height) / 2)
    }

    /// `level_idc`: the least that 1080p at this rate fits.
    pub fn level(&self) -> u8 {
        let (w, h) = self.blocks();
        match w * h * self.fps {
            0..=245_760 => 40,
            245_761..=522_240 => 42,
            _ => 51,
        }
    }
}

/// Bits, the most significant of a byte first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    /// How many bits.
    len: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for i in (0..count).rev() {
            if self.len.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let bit = (value >> i & 1) as u8;
            *self.bytes.last_mut().expect("just made") |= bit << (7 - self.len % 8);
            self.len += 1;
        }
    }

    fn flag(&mut self, value: bool) {
        self.put(value.into(), 1);
    }

    /// `ue(v)`.
    fn ue(&mut self, value: u32) {
        let v = value + 1;
        let zeros = v.ilog2();
        self.put(0, zeros);
        self.put(v, zeros + 1);
    }

    /// `rbsp_trailing_bits`.
    fn end(&mut self) {
        self.put(1, 1);
        self.put(0, (8 - self.len % 8) % 8);
    }

    /// As a NAL unit whose first byte is `header`, in Annex B; and its length in bits.
    fn unit(self, header: u8) -> (Vec<u8>, u32) {
        let mut out = vec![0, 0, 0, 1, header];
        let mut zeros = 0;
        let mut added = 0;
        for byte in self.bytes {
            // Nothing in a unit may look like a start code.
            if zeros == 2 && byte <= 3 {
                out.push(3);
                added += 8;
                zeros = 0;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            out.push(byte);
        }
        (out, 40 + added + self.len)
    }
}

/// The sequence and picture parameter sets, in Annex B.
pub fn parameter_sets(shape: &Shape) -> Vec<u8> {
    let (w, h) = shape.blocks();
    let (right, bottom) = shape.crop();
    let mut b = Bits::default();
    b.put(if shape.high { 100 } else { 77 }, 8);
    b.put(0, 8); // constraints
    b.put(shape.level().into(), 8);
    b.ue(0); // seq_parameter_set_id
    if shape.high {
        b.ue(1); // chroma_format_idc: 4:2:0
        b.ue(0); // bit depths
        b.ue(0);
        b.flag(false); // qpprime_y_zero_transform_bypass
        b.flag(false); // seq_scaling_matrix_present
    }
    b.ue(FRAME_NUM_BITS - 4);
    b.ue(0); // pic_order_cnt_type
    b.ue(ORDER_BITS - 4);
    b.ue(1); // max_num_ref_frames
    b.flag(false); // gaps_in_frame_num_value_allowed
    b.ue(w - 1);
    b.ue(h - 1);
    b.flag(true); // frame_mbs_only
    b.flag(true); // direct_8x8_inference
    let cropped = (right, bottom) != (0, 0);
    b.flag(cropped);
    if cropped {
        b.ue(0);
        b.ue(right);
        b.ue(0);
        b.ue(bottom);
    }
    b.flag(true); // vui_parameters_present
    b.flag(false); // aspect_ratio_info
    b.flag(false); // overscan_info
    b.flag(true); // video_signal_type
    b.put(5, 3); // video_format: unspecified
    b.flag(false); // video_full_range
    b.flag(true); // colour_description: BT.709 throughout
    b.put(1, 8);
    b.put(1, 8);
    b.put(1, 8);
    b.flag(false); // chroma_loc_info
    b.flag(true); // timing_info
    b.put(1, 32);
    b.put(shape.fps * 2, 32);
    b.flag(true); // fixed_frame_rate
    b.flag(false); // nal_hrd_parameters
    b.flag(false); // vcl_hrd_parameters
    b.flag(false); // pic_struct
    b.flag(true); // bitstream_restriction
    b.flag(true); // motion_vectors_over_pic_boundaries
    b.ue(0); // no limit on a picture's bytes, or a block's bits
    b.ue(0);
    b.ue(15); // motion vectors' lengths
    b.ue(15);
    b.ue(0); // max_num_reorder_frames
    b.ue(1); // max_dec_frame_buffering
    b.end();
    let mut out = b.unit(0x67).0;

    let mut b = Bits::default();
    b.ue(0); // pic_parameter_set_id
    b.ue(0); // seq_parameter_set_id
    b.flag(true); // entropy_coding_mode: CABAC
    b.flag(false); // bottom_field_pic_order_in_frame_present
    b.ue(0); // one slice group
    b.ue(0); // one reference, in each list
    b.ue(0);
    b.flag(false); // weighted_pred
    b.put(0, 2); // weighted_bipred_idc
    b.ue(0); // pic_init_qp, less 26: QP
    b.ue(0); // pic_init_qs
    b.ue(0); // chroma_qp_index_offset
    b.flag(true); // deblocking_filter_control_present
    b.flag(false); // constrained_intra_pred
    b.flag(false); // redundant_pic_cnt_present
    if shape.high {
        b.flag(true); // transform_8x8_mode
        b.flag(false); // pic_scaling_matrix_present
        b.ue(0); // second_chroma_qp_index_offset
    }
    b.end();
    out.extend(b.unit(0x68).0);
    out
}

/// The header of a picture's slice, in Annex B up to where the coded blocks begin; and how
/// many bits that is. `since` is how many pictures it comes after a keyframe, 0 being one;
/// `keyframe` tells one keyframe from the next.
pub fn slice(since: u32, keyframe: u16) -> (Vec<u8>, u32) {
    let idr = since == 0;
    let mut b = Bits::default();
    b.ue(0); // first_mb_in_slice
    b.ue(if idr { 7 } else { 5 }); // I or P, as every slice of the picture is
    b.ue(0); // pic_parameter_set_id
    b.put(frame_num(since).into(), FRAME_NUM_BITS);
    if idr {
        b.ue(keyframe.into()); // idr_pic_id
    }
    b.put(order(since).into(), ORDER_BITS);
    if idr {
        b.flag(false); // no_output_of_prior_pics
        b.flag(false); // long_term_reference
    } else {
        b.flag(false); // num_ref_idx_active_override
        b.flag(false); // ref_pic_list_modification
        b.flag(false); // adaptive_ref_pic_marking_mode
        b.ue(0); // cabac_init_idc
    }
    b.ue(0); // slice_qp_delta
    b.ue(0); // disable_deblocking_filter_idc
    b.ue(0); // its offsets
    b.ue(0);
    b.unit(if idr { 0x65 } else { 0x61 })
}

pub fn frame_num(since: u32) -> u16 {
    (since % (1 << FRAME_NUM_BITS)) as u16
}

/// `pic_order_cnt_lsb`: two to a frame.
pub fn order(since: u32) -> u16 {
    (since * 2 % (1 << ORDER_BITS)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sets(shape: &Shape) -> (h264::params::Sps, h264::params::Pps) {
        let data = parameter_sets(shape);
        let second = data.windows(5).rposition(|w| w == [0, 0, 0, 1, 0x68]).unwrap();
        let sps = h264::params::Sps::read(&data[4..second]).unwrap();
        let pps = h264::params::Pps::read(&data[second + 4..], |_| Some(&sps)).unwrap();
        (sps, pps)
    }

    #[test]
    fn the_parameter_sets_say_what_was_asked() {
        for (size, level, high) in [
            ((1920, 1080), 40, true),
            ((1366, 768), 40, false),
            ((1080, 1920), 40, true),
            ((320, 200), 40, true),
        ] {
            let shape = Shape { width: size.0, height: size.1, fps: 30, high };
            let (sps, _) = sets(&shape);
            assert_eq!(sps.visible(), (0, 0, size.0 as u16, size.1 as u16));
            assert_eq!((sps.max_kept(), sps.max_reorder()), (1, 0), "shown as soon as it's decoded");
            assert_eq!(shape.level(), level);
        }
        assert_eq!(Shape { width: 1920, height: 1080, fps: 60, high: true }.level(), 42);
    }

    #[test]
    fn slices_read_back() {
        let (sps, pps) = sets(&Shape { width: 1920, height: 1080, fps: 30, high: true });
        for since in [0, 1, 2, 127, 128, 255, 256, 300] {
            let (unit, bits) = slice(since, 3);
            assert_eq!(unit.len(), bits.div_ceil(8) as usize);
            // The blocks would follow.
            let whole = [&unit[4..], &[0x80; 8]].concat();
            let s = h264::slice::read(&whole, |_| Some((&sps, &pps))).unwrap();
            let idr = since == 0;
            assert_eq!(s.kind, if idr { h264::slice::Kind::I } else { h264::slice::Kind::P });
            assert_eq!(s.frame_num, u32::from(frame_num(since)), "{since}");
            assert_eq!((s.order_lsb, s.idr_id), (order(since).into(), if idr { 3 } else { 0 }));
            assert_eq!((s.first, s.qp_delta, s.deblocking_off), (0, 0, 0));
            assert_eq!(s.data, bits - 32, "no byte needed hiding, and the blocks begin here");
        }
    }

    #[test]
    fn nothing_in_a_unit_looks_like_a_start_code() {
        let mut b = Bits::default();
        b.put(0, 24);
        b.put(1, 8);
        assert_eq!(b.unit(0x67), (vec![0, 0, 0, 1, 0x67, 0, 0, 3, 0, 1], 80));
    }
}
