//! What the kernel's stateless HEVC decoders are told about each picture: the
//! `v4l2_ctrl_hevc_*` structures of `<linux/v4l2-controls.h>`, filled from the `hevc`
//! crate's reading of the stream.

use hevc::params::ScalingLists;
use hevc::slice::{Kind, Weight};
use hevc::{Error, Picture, Pps, Slice, Sps};

/// `V4L2_CID_CODEC_STATELESS_BASE`, from its class's.
const BASE: u32 = 0x00a4_0900;
pub const CID_SPS: u32 = BASE + 400;
pub const CID_PPS: u32 = BASE + 401;
pub const CID_SLICE_PARAMS: u32 = BASE + 402;
pub const CID_SCALING_MATRIX: u32 = BASE + 403;
pub const CID_DECODE_PARAMS: u32 = BASE + 404;

/// Slices the Pi's driver takes in a picture.
const MAX_SLICES: usize = 600;

/// Bits of `PpsControl::flags` and `SliceControl::flags`.
const PPS_TILES: u64 = 1 << 11;
const PPS_WAVEFRONT: u64 = 1 << 12;
const SLICE_TEMPORAL_MOTION: u64 = 1 << 2;
const SLICE_COLLOCATED_FROM_L0: u64 = 1 << 5;

/// `v4l2_ctrl_hevc_sps`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpsControl {
    pub vps_id: u8,
    pub sps_id: u8,
    pub width: u16,
    pub height: u16,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub log2_max_order_lsb_minus4: u8,
    pub max_dec_pic_buffering_minus1: u8,
    pub max_num_reorder_pics: u8,
    pub max_latency_increase_plus1: u8,
    pub log2_min_coding_minus3: u8,
    pub log2_coding_range: u8,
    pub log2_min_transform_minus2: u8,
    pub log2_transform_range: u8,
    pub max_transform_depth_inter: u8,
    pub max_transform_depth_intra: u8,
    pub pcm_depth_luma_minus1: u8,
    pub pcm_depth_chroma_minus1: u8,
    pub log2_min_pcm_minus3: u8,
    pub log2_pcm_range: u8,
    pub num_short_term_sets: u8,
    pub num_long_term_pics: u8,
    pub chroma_format_idc: u8,
    pub max_sub_layers_minus1: u8,
    reserved: [u8; 6],
    pub flags: u64,
}

/// `v4l2_ctrl_hevc_pps`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PpsControl {
    pub pps_id: u8,
    pub num_extra_slice_header_bits: u8,
    pub num_ref_idx_default_minus1: [u8; 2],
    pub init_qp_minus26: i8,
    pub diff_cu_qp_delta_depth: u8,
    pub cb_qp_offset: i8,
    pub cr_qp_offset: i8,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub column_width_minus1: [u8; 20],
    pub row_height_minus1: [u8; 22],
    pub beta_offset_div2: i8,
    pub tc_offset_div2: i8,
    pub log2_parallel_merge_minus2: u8,
    reserved: u8,
    pub flags: u64,
}

/// `v4l2_hevc_dpb_entry`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DpbEntry {
    /// Nanoseconds: the stamp its data was queued with, which is how the driver finds
    /// the buffer it was decoded into.
    pub timestamp: u64,
    pub flags: u8,
    pub field_pic: u8,
    reserved: u16,
    pub order: i32,
}

/// Half of `v4l2_hevc_pred_weight_table`: one list's.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ListWeights {
    pub delta_luma_weight: [i8; 16],
    pub luma_offset: [i8; 16],
    pub delta_chroma_weight: [[i8; 2]; 16],
    pub chroma_offset: [[i8; 2]; 16],
}

/// `v4l2_ctrl_hevc_slice_params`, its weights included.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SliceControl {
    pub bit_size: u32,
    pub data_byte_offset: u32,
    pub num_entry_point_offsets: u32,
    pub nal_unit_type: u8,
    pub temporal_id_plus1: u8,
    pub slice_type: u8,
    pub colour_plane_id: u8,
    pub order: i32,
    pub num_ref_idx_minus1: [u8; 2],
    pub collocated_ref_idx: u8,
    pub five_minus_max_merge: u8,
    pub qp_delta: i8,
    pub cb_qp_offset: i8,
    pub cr_qp_offset: i8,
    act_qp_offsets: [i8; 3],
    pub beta_offset_div2: i8,
    pub tc_offset_div2: i8,
    pic_struct: u8,
    reserved0: [u8; 3],
    pub segment_addr: u32,
    pub ref_idx: [[u8; 16]; 2],
    pub short_term_bits: u16,
    pub long_term_bits: u16,
    pub weights: [ListWeights; 2],
    pub luma_log2_weight_denom: u8,
    pub delta_chroma_log2_weight_denom: i8,
    reserved1: [u8; 2],
    pub flags: u64,
}

/// `v4l2_ctrl_hevc_decode_params`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DecodeControl {
    pub order: i32,
    pub short_term_bits: u16,
    pub long_term_bits: u16,
    pub num_active_dpb_entries: u8,
    pub num_before: u8,
    pub num_after: u8,
    pub num_long_term: u8,
    pub before: [u8; 16],
    pub after: [u8; 16],
    pub long_term: [u8; 16],
    pub num_delta_pocs_of_ref_rps_idx: u8,
    reserved: [u8; 3],
    pub dpb: [DpbEntry; 16],
    pub flags: u64,
}

/// `v4l2_ctrl_hevc_scaling_matrix`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScalingControl {
    pub s4: [[u8; 16]; 6],
    pub s8: [[u8; 64]; 6],
    pub s16: [[u8; 64]; 6],
    pub s32: [[u8; 64]; 2],
    pub dc16: [u8; 6],
    pub dc32: [u8; 2],
}

/// Each flag that's set, as its bit.
fn flags<const N: usize>(set: [bool; N]) -> u64 {
    set.iter().enumerate().fold(0, |f, (i, &on)| f | u64::from(on) << i)
}

/// `from`'s entries at the start of an array of its own.
fn padded<const N: usize>(from: &[u8]) -> [u8; N] {
    std::array::from_fn(|i| from.get(i).copied().unwrap_or(0))
}

impl From<&Sps> for SpsControl {
    fn from(s: &Sps) -> SpsControl {
        SpsControl {
            vps_id: s.vps_id,
            sps_id: s.id,
            width: s.width,
            height: s.height,
            bit_depth_luma_minus8: s.depth_luma - 8,
            bit_depth_chroma_minus8: s.depth_chroma - 8,
            log2_max_order_lsb_minus4: s.log2_max_order_lsb - 4,
            max_dec_pic_buffering_minus1: s.max_kept - 1,
            max_num_reorder_pics: s.max_reorder,
            max_latency_increase_plus1: s.max_latency_plus1.min(255) as u8,
            log2_min_coding_minus3: s.log2_min_coding - 3,
            log2_coding_range: s.log2_coding_range,
            log2_min_transform_minus2: s.log2_min_transform - 2,
            log2_transform_range: s.log2_transform_range,
            max_transform_depth_inter: s.max_transform_depth_inter,
            max_transform_depth_intra: s.max_transform_depth_intra,
            pcm_depth_luma_minus1: s.pcm.map_or(0, |p| p.depth_luma - 1),
            pcm_depth_chroma_minus1: s.pcm.map_or(0, |p| p.depth_chroma - 1),
            log2_min_pcm_minus3: s.pcm.map_or(0, |p| p.log2_min_size - 3),
            log2_pcm_range: s.pcm.map_or(0, |p| p.log2_size_range),
            num_short_term_sets: s.short_term_sets.len() as u8,
            num_long_term_pics: s.long_term_sets.len() as u8,
            chroma_format_idc: s.chroma_format,
            max_sub_layers_minus1: s.max_sub_layers - 1,
            flags: flags([
                s.separate_planes,
                s.scaling.is_some(),
                s.asymmetric_partitions,
                s.sample_adaptive_offset,
                s.pcm.is_some(),
                s.pcm.is_some_and(|p| p.no_loop_filter),
                s.long_term,
                s.temporal_motion,
                s.strong_intra_smoothing,
            ]),
            ..Default::default()
        }
    }
}

impl PpsControl {
    /// `ctbs` is the picture's size in coding tree units.
    fn new(p: &Pps, ctbs: (u32, u32)) -> Result<PpsControl, Error> {
        // Tiles wider than these can say don't occur in what the Pi can decode.
        let less_one = |sizes: &[u16]| -> Vec<u8> { sizes.iter().map(|&s| (s - 1).min(255) as u8).collect() };
        let layout = p.tiles.as_ref().map(|t| t.layout(ctbs)).transpose()?.unwrap_or_default();
        Ok(PpsControl {
            pps_id: p.id,
            num_extra_slice_header_bits: p.extra_slice_bits,
            num_ref_idx_default_minus1: p.default_refs.map(|n| n - 1),
            init_qp_minus26: p.init_qp - 26,
            diff_cu_qp_delta_depth: p.qp_delta_depth.unwrap_or(0),
            cb_qp_offset: p.cb_qp_offset,
            cr_qp_offset: p.cr_qp_offset,
            num_tile_columns_minus1: p.tiles.as_ref().map_or(0, |t| t.columns - 1),
            num_tile_rows_minus1: p.tiles.as_ref().map_or(0, |t| t.rows - 1),
            column_width_minus1: padded(&less_one(&layout.0)),
            row_height_minus1: padded(&less_one(&layout.1)),
            beta_offset_div2: p.beta_offset_div2,
            tc_offset_div2: p.tc_offset_div2,
            log2_parallel_merge_minus2: p.log2_parallel_merge - 2,
            reserved: 0,
            flags: flags([
                p.dependent_slices,
                p.output_flag_present,
                p.sign_hiding,
                p.cabac_init_present,
                p.constrained_intra,
                p.transform_skip,
                p.qp_delta_depth.is_some(),
                p.slice_chroma_qp_offsets,
                p.weighted_pred,
                p.weighted_bipred,
                p.transquant_bypass,
                p.tiles.is_some(),
                p.wavefront,
                p.tiles.as_ref().is_some_and(|t| t.filter_across),
                p.filter_across_slices,
                p.deblocking_override,
                p.no_deblocking,
                p.lists_modification,
                p.slice_extension,
                p.deblocking_control,
                p.tiles.as_ref().is_some_and(|t| t.sizes.is_none()),
            ]),
        })
    }
}

impl From<&ScalingLists> for ScalingControl {
    fn from(s: &ScalingLists) -> ScalingControl {
        ScalingControl { s4: s.s4, s8: s.s8, s16: s.s16, s32: s.s32, dc16: s.dc16, dc32: s.dc32 }
    }
}

impl ListWeights {
    fn new(list: &[Weight]) -> ListWeights {
        let mut out = ListWeights::default();
        for (i, w) in list.iter().take(16).enumerate() {
            out.delta_luma_weight[i] = w.delta[0];
            out.luma_offset[i] = w.offset[0];
            out.delta_chroma_weight[i] = [w.delta[1], w.delta[2]];
            out.chroma_offset[i] = [w.offset[1], w.offset[2]];
        }
        out
    }
}

impl SliceControl {
    /// A slice whose NAL unit is `len` bytes at `at` in what the decoder reads.
    fn new(s: &Slice, order: i32, at: usize, len: usize) -> SliceControl {
        let h = &s.header;
        let weights = h.weights.clone().unwrap_or_default();
        let (luma, chroma) = (weights.log2_denominator_luma as i8, weights.log2_denominator_chroma as i8);
        SliceControl {
            // For the formats used here, the driver counts from the start of the
            // buffer to the slice's end.
            bit_size: ((at + len) * 8) as u32,
            data_byte_offset: (at + s.data) as u32,
            num_entry_point_offsets: h.entry_points,
            nal_unit_type: s.nal.kind,
            temporal_id_plus1: s.nal.temporal_id + 1,
            slice_type: match h.kind {
                Kind::B => 0,
                Kind::P => 1,
                Kind::I => 2,
            },
            colour_plane_id: h.colour_plane,
            order,
            num_ref_idx_minus1: h.refs.map(|n| n.saturating_sub(1)),
            collocated_ref_idx: h.collocated,
            five_minus_max_merge: if h.kind == Kind::I { 0 } else { 5 - h.max_merge },
            qp_delta: h.qp_delta,
            cb_qp_offset: h.cb_qp_offset,
            cr_qp_offset: h.cr_qp_offset,
            beta_offset_div2: h.beta_offset_div2,
            tc_offset_div2: h.tc_offset_div2,
            segment_addr: h.address,
            ref_idx: [padded(&s.lists[0]), padded(&s.lists[1])],
            short_term_bits: h.short_term_bits,
            long_term_bits: h.long_term_bits,
            weights: [ListWeights::new(&weights.lists[0]), ListWeights::new(&weights.lists[1])],
            luma_log2_weight_denom: luma as u8,
            delta_chroma_log2_weight_denom: chroma - luma,
            flags: flags([
                h.sao[0],
                h.sao[1],
                h.temporal_motion,
                h.mvd_l1_zero,
                h.cabac_init,
                h.collocated_from_l0,
                false,
                h.no_deblocking,
                h.filter_across_slices,
                h.dependent,
            ]),
            ..Default::default()
        }
    }
}

/// Everything the decoder is told about a picture.
#[derive(Clone, Debug)]
pub struct Controls {
    pub sps: SpsControl,
    pub pps: PpsControl,
    pub scaling: Option<ScalingControl>,
    pub decode: DecodeControl,
    pub slices: Vec<SliceControl>,
}

/// Tile columns and rows that `v4l2_ctrl_hevc_pps` has room for.
const MAX_TILES: (usize, usize) = (20, 22);
/// Pictures a slice may refer to in each list, as the Pi's driver has it.
const MAX_REFS: u8 = 15;

/// Where tiles start, one after another, from their sizes less one. The last takes what's left.
fn tile_starts(less_one: &[u8], total: u32) -> Option<Vec<u32>> {
    let mut starts = vec![0];
    for &s in less_one {
        starts.push(starts[starts.len() - 1] + u32::from(s) + 1);
    }
    (starts[starts.len() - 1] < total).then_some(starts)
}

impl Controls {
    /// Whether all of it is within what the decoder takes, `bytes` being the length of the
    /// picture's data. The driver checks some of this itself but not all, and the hardware
    /// does what it's told, so nothing goes to it that hasn't passed here.
    pub fn check(&self, bytes: u32) -> Result<(), Error> {
        let need = |ok: bool, why: &'static str| if ok { Ok(()) } else { Err(Error::Bad(why)) };
        let (s, p, d) = (&self.sps, &self.pps, &self.decode);

        let sizes = 16..=4096;
        need(sizes.contains(&s.width) && sizes.contains(&s.height), "a size the decoder can't take")?;
        need(s.chroma_format_idc == 1, "colour that isn't 4:2:0")?;
        need(
            matches!((s.bit_depth_luma_minus8, s.bit_depth_chroma_minus8), (0, 0) | (2, 2)),
            "a depth the decoder can't take",
        )?;
        let ctb = u32::from(s.log2_min_coding_minus3) + 3 + u32::from(s.log2_coding_range);
        let small = u32::from(s.log2_min_transform_minus2) + 2;
        let large = small + u32::from(s.log2_transform_range);
        need((4..=6).contains(&ctb), "a coding tree unit's size out of range")?;
        need(
            large <= ctb.min(5) && small < u32::from(s.log2_min_coding_minus3) + 3,
            "a transform's size out of range",
        )?;
        let deepest = s.max_transform_depth_inter.max(s.max_transform_depth_intra);
        need(u32::from(deepest) <= ctb - small, "transforms split too far")?;
        need(s.max_dec_pic_buffering_minus1 <= 15, "too many pictures kept")?;
        need(s.max_num_reorder_pics <= s.max_dec_pic_buffering_minus1, "too many pictures out of order")?;
        need(s.log2_max_order_lsb_minus4 <= 12, "an order's bits out of range")?;
        need(s.num_short_term_sets <= 64 && s.num_long_term_pics <= 32, "too many reference sets")?;

        let in_ctbs = |size: u16| u32::from(size).div_ceil(1 << ctb);
        let (across, down) = (in_ctbs(s.width), in_ctbs(s.height));
        need(p.diff_cu_qp_delta_depth <= s.log2_coding_range, "a quantizer's depth out of range")?;
        need(u32::from(p.log2_parallel_merge_minus2) + 2 <= ctb, "a merge level out of range")?;
        let offsets = [p.cb_qp_offset, p.cr_qp_offset];
        need(offsets.iter().all(|o| (-12..=12).contains(o)), "a colour quantizer out of range")?;
        let tiled = p.flags & PPS_TILES != 0;
        let (columns, rows) = (usize::from(p.num_tile_columns_minus1), usize::from(p.num_tile_rows_minus1));
        need(tiled || (columns, rows) == (0, 0), "tiles in a picture without them")?;
        need(columns < MAX_TILES.0 && rows < MAX_TILES.1, "too many tiles")?;
        need(!(tiled && p.flags & PPS_WAVEFRONT != 0), "tiles and wavefronts at once")?;
        let bad_tiles = Error::Bad("tiles bigger than the picture");
        let lefts = tile_starts(&p.column_width_minus1[..columns], across).ok_or(bad_tiles)?;
        let bad_tiles = Error::Bad("tiles bigger than the picture");
        let tops = tile_starts(&p.row_height_minus1[..rows], down).ok_or(bad_tiles)?;

        let kept = d.num_active_dpb_entries;
        need(kept <= 16, "too many reference pictures")?;
        for (list, n) in [(&d.before, d.num_before), (&d.after, d.num_after), (&d.long_term, d.num_long_term)]
        {
            let used = list.get(..n.into()).ok_or(Error::Bad("too many reference pictures"))?;
            need(used.iter().all(|&i| i < kept), "a reference to a picture that isn't kept")?;
        }

        need(!self.slices.is_empty() && self.slices.len() <= MAX_SLICES, "no slices, or too many")?;
        need(self.slices[0].segment_addr == 0, "a picture without its first slice")?;
        let mut last = None;
        for x in &self.slices {
            need(x.segment_addr < across * down, "a slice outside the picture")?;
            // Slices come in the order they're decoded: tile by tile, then row by row.
            let (cx, cy) = (x.segment_addr % across, x.segment_addr / across);
            let tile = |starts: &[u32], at: u32| starts.iter().rposition(|&s| s <= at);
            let place = Some((tile(&tops, cy), tile(&lefts, cx), cy, cx));
            need(place > last, "slices out of order")?;
            last = place;
            need(
                u64::from(x.data_byte_offset) * 8 < x.bit_size.into()
                    && u64::from(x.bit_size) <= u64::from(bytes) * 8,
                "a slice outside its data",
            )?;
            need(x.slice_type <= 2, "an unknown kind of slice")?;
            let qp = 26 + i32::from(p.init_qp_minus26) + i32::from(x.qp_delta);
            let lowest = -6 * i32::from(s.bit_depth_luma_minus8);
            need((lowest..=51).contains(&qp), "a quantizer out of range")?;
            let lists = 2 - usize::from(x.slice_type);
            for (list, &less_one) in x.ref_idx.iter().zip(&x.num_ref_idx_minus1).take(lists) {
                need(less_one < MAX_REFS, "too many references")?;
                let used = &list[..=usize::from(less_one)];
                need(used.iter().all(|&i| i < kept), "a reference to a picture that isn't kept")?;
            }
            if lists > 0 {
                need(x.five_minus_max_merge <= 4, "a merge count out of range")?;
            }
            if lists > 0 && x.flags & SLICE_TEMPORAL_MOTION != 0 {
                let from = usize::from(lists == 2 && x.flags & SLICE_COLLOCATED_FROM_L0 == 0);
                need(
                    x.collocated_ref_idx <= x.num_ref_idx_minus1[from],
                    "motion from a picture not referred to",
                )?;
            }
            let chroma = x.luma_log2_weight_denom as i8 as i32 + i32::from(x.delta_chroma_log2_weight_denom);
            need(x.luma_log2_weight_denom <= 7 && (0..=7).contains(&chroma), "a weight out of range")?;
        }
        Ok(())
    }
}

/// Write `picture`'s slices, whose NAL units are in `data`, into `out` for the decoder
/// to read. Returns the bytes written and what to tell it. Each picture is named by its
/// id, in microseconds, as the timestamp it's queued with.
pub fn prepare(picture: &Picture, data: &[u8], out: &mut [u8]) -> Result<(usize, Controls), Error> {
    let first = &picture.slices.first().ok_or(Error::Bad("a picture without slices"))?.header;
    if picture.slices.len() > MAX_SLICES {
        return Err(Error::Unsupported("a picture of so many slices"));
    }
    let mut at = 0;
    let mut slices = Vec::with_capacity(picture.slices.len());
    for s in &picture.slices {
        let unit = data.get(s.unit.clone()).ok_or(Error::Short)?;
        let room =
            out.get_mut(at..at + unit.len()).ok_or(Error::Unsupported("a picture of so many bytes"))?;
        room.copy_from_slice(unit);
        slices.push(SliceControl::new(s, picture.order, at, unit.len()));
        at += unit.len();
    }
    let mut decode = DecodeControl {
        order: picture.order,
        short_term_bits: first.short_term_bits,
        long_term_bits: first.long_term_bits,
        num_active_dpb_entries: picture.kept.len() as u8,
        num_before: picture.before.len() as u8,
        num_after: picture.after.len() as u8,
        num_long_term: picture.long_term.len() as u8,
        before: padded(&picture.before),
        after: padded(&picture.after),
        long_term: padded(&picture.long_term),
        flags: flags([picture.irap, picture.idr]),
        ..Default::default()
    };
    for (entry, r) in decode.dpb.iter_mut().zip(&picture.kept) {
        *entry = DpbEntry {
            timestamp: r.id * 1000,
            flags: r.long_term.into(),
            order: r.order,
            ..Default::default()
        };
    }
    let lists = picture.sps.scaling.as_ref().map(|s| picture.pps.scaling.as_ref().unwrap_or(s));
    let controls = Controls {
        sps: picture.sps.as_ref().into(),
        pps: PpsControl::new(&picture.pps, picture.sps.ctbs())?,
        scaling: lists.map(Into::into),
        decode,
        slices,
    };
    Ok((at, controls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    // Printed by a C program built against the Pi's kernel headers (6.18.65).
    #[test]
    fn layouts_match_the_kernel_headers() {
        assert_eq!(CID_SPS, 0xa4_0a90);
        assert_eq!(size_of::<SpsControl>(), 40);
        assert_eq!(offset_of!(SpsControl, flags), 32);
        assert_eq!(size_of::<PpsControl>(), 64);
        assert_eq!(offset_of!(PpsControl, beta_offset_div2), 52);
        assert_eq!(offset_of!(PpsControl, flags), 56);
        assert_eq!(size_of::<DpbEntry>(), 16);
        assert_eq!(size_of::<[ListWeights; 2]>() + 2, 194);
        assert_eq!(size_of::<SliceControl>(), 280);
        assert_eq!(offset_of!(SliceControl, order), 16);
        assert_eq!(offset_of!(SliceControl, segment_addr), 36);
        assert_eq!(offset_of!(SliceControl, ref_idx), 40);
        assert_eq!(offset_of!(SliceControl, short_term_bits), 72);
        assert_eq!(offset_of!(SliceControl, weights), 76);
        assert_eq!(offset_of!(SliceControl, flags), 272);
        assert_eq!(size_of::<DecodeControl>(), 328);
        assert_eq!(offset_of!(DecodeControl, before), 12);
        assert_eq!(offset_of!(DecodeControl, dpb), 64);
        assert_eq!(offset_of!(DecodeControl, flags), 320);
        assert_eq!(size_of::<ScalingControl>(), 1000);
    }

    #[test]
    fn a_whole_clip_is_prepared() {
        let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../hevc/tests/clips/ten-slices.h265"))
            .unwrap();
        let mut s = hevc::Sequence::new();
        let mut out = vec![0; 1 << 16];
        for (i, units) in hevc::nal::pictures(&data).iter().enumerate() {
            let p = s.next(&data, units, i as u64).unwrap().picture.unwrap();
            let (len, c) = prepare(&p, &data, &mut out).unwrap();
            assert_eq!((c.sps.width, c.sps.height, c.sps.bit_depth_luma_minus8), (192, 112, 2));
            assert!(c.scaling.is_some());
            assert_eq!(c.slices.len(), 2);
            assert_eq!(c.slices[1].bit_size as usize, len * 8);
            let second = p.slices[1].unit.clone();
            assert_eq!(&out[len - second.len()..len], &data[second]);
            assert!(
                c.slices.iter().all(|s| s.data_byte_offset * 8 < s.bit_size && s.order == c.decode.order)
            );
            for (e, r) in c.decode.dpb.iter().zip(&p.kept) {
                assert_eq!((e.timestamp, e.order), (r.id * 1000, r.order));
            }
            // One too big for the buffer is an error.
            assert!(prepare(&p, &data, &mut out[..len - 1]).is_err());
        }
    }

    #[test]
    fn every_clip_passes_the_check_and_wrong_values_dont() {
        let clips = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../hevc/tests/clips")).unwrap();
        let mut out = vec![0; 1 << 20];
        let mut seen = 0;
        for path in clips.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "h265")) {
            let data = std::fs::read(&path).unwrap();
            let mut s = hevc::Sequence::new();
            for (i, units) in hevc::nal::pictures(&data).iter().enumerate() {
                let Ok(step) = s.next(&data, units, i as u64) else { continue };
                let Some(p) = step.picture else { continue };
                if p.sps.chroma_format != 1 || !matches!(p.sps.depth_luma, 8 | 10) {
                    continue;
                }
                let (len, good) = prepare(&p, &data, &mut out).unwrap();
                let len = len as u32;
                good.check(len).unwrap_or_else(|e| panic!("{} picture {i}: {e}", path.display()));
                seen += 1;

                let bad = |change: fn(&mut Controls)| {
                    let mut c = good.clone();
                    change(&mut c);
                    assert!(c.check(len).is_err(), "{} picture {i}: {c:?}", path.display());
                };
                assert!(good.check(len - 1).is_err());
                bad(|c| c.sps.width = 4097);
                bad(|c| c.sps.log2_coding_range = 7);
                bad(|c| c.sps.bit_depth_luma_minus8 = 1);
                bad(|c| c.pps.num_tile_columns_minus1 = 20);
                bad(|c| {
                    (c.pps.flags, c.pps.num_tile_rows_minus1, c.pps.row_height_minus1[0]) =
                        (PPS_TILES, 1, 255)
                });
                bad(|c| c.decode.num_active_dpb_entries = 17);
                bad(|c| c.decode.num_before = 17);
                bad(|c| c.slices.clear());
                bad(|c| c.slices[0].segment_addr = 1);
                bad(|c| c.slices.push(c.slices[0]));
                bad(|c| c.slices.push(SliceControl { segment_addr: 1 << 20, ..c.slices[0] }));
                bad(|c| c.slices[0].data_byte_offset = u32::MAX);
                bad(|c| c.slices[0].qp_delta = 100);
                if good.slices[0].slice_type != 2 {
                    bad(|c| c.slices[0].ref_idx[0][0] = c.decode.num_active_dpb_entries);
                    bad(|c| c.slices[0].num_ref_idx_minus1[0] = 15);
                    bad(|c| (c.slices[0].flags, c.slices[0].collocated_ref_idx) = (0b100100, 15));
                }
            }
        }
        assert!(seen > 100, "only {seen} pictures checked");
    }
}
