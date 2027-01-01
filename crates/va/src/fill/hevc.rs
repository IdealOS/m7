//! H.265: a picture's parameters, scaling lists and slices, from what the `hevc` crate
//! read.

use std::ops::Range;

use hevc::params::{ScalingLists, Sps};
use hevc::slice::{Kind, Weight};
use hevc::{Picture, Pps, Sequence, Slice};

use super::{Codec, Colour, Shape, Step, bits, flags, unsupported};
use crate::graphics::Buffers;
use crate::sys::{self, hevc as to_hw};

impl Codec for Sequence {
    const NAME: &'static str = "H.265";
    type Picture = Picture;

    fn new() -> Sequence {
        Sequence::new()
    }

    fn parameters(&mut self, unit: &[u8]) -> Result<(), String> {
        Sequence::parameters(self, unit).map_err(|e| e.to_string())
    }

    fn shape(&self) -> Result<Shape, String> {
        shape(self.sps().ok_or("the stream's parameters are missing")?)
    }

    fn next(&mut self, data: &[u8], units: &[Range<usize>], id: u64) -> Result<Step<Picture>, String> {
        let step = Sequence::next(self, data, units, id).map_err(|e| e.to_string())?;
        Ok(Step { picture: step.picture, show: step.show })
    }

    fn needs(&self, id: u64) -> bool {
        Sequence::needs(self, id)
    }

    fn finish(&mut self) -> Vec<u64> {
        Sequence::finish(self)
    }

    fn restart(&mut self) {
        Sequence::restart(self);
    }

    fn shape_of(picture: &Picture) -> Result<Shape, String> {
        shape(&picture.sps)
    }

    fn missing(picture: &Picture) -> usize {
        picture.missing
    }

    fn tell(
        picture: &Picture,
        data: &[u8],
        into: sys::Id,
        surface: &dyn Fn(u64) -> Option<sys::Id>,
        to: &mut Buffers,
    ) -> Result<(), String> {
        to.add(sys::PICTURE_PARAMETERS, &mut parameters(picture, into, surface)?)?;
        if let Some(sequences) = &picture.sps.scaling {
            to.add(sys::SCALING_LISTS, &mut scaling(picture.pps.scaling.as_ref().unwrap_or(sequences)))?;
        }
        for (i, s) in picture.slices.iter().enumerate() {
            let unit = data.get(s.unit.clone()).ok_or("a slice that isn't there")?;
            to.add_slice(&mut slice(s, unit, i + 1 == picture.slices.len())?, unit)?;
        }
        Ok(())
    }
}

fn shape(sps: &Sps) -> Result<Shape, String> {
    let (left, top, width, height) = sps.visible();
    let depth = (sps.depth_luma, sps.depth_chroma);
    if let Some(why) = unsupported(sps.chroma_format, depth, (width, height), &[8, 10]) {
        return Err(why);
    }
    let c = &sps.colour;
    let ten = sps.depth_luma == 10;
    Ok(Shape {
        width: sps.width.into(),
        height: sps.height.into(),
        visible: (left.into(), top.into(), width.into(), height.into()),
        max_kept: sps.max_kept.into(),
        colour: Colour { transfer: c.transfer, matrix: c.matrix, full_range: c.full_range },
        ten,
        profile: if ten { sys::PROFILE_HEVC_MAIN10 } else { sys::PROFILE_HEVC_MAIN },
    })
}

fn parameters(
    picture: &Picture,
    into: sys::Id,
    surface: &dyn Fn(u64) -> Option<sys::Id>,
) -> Result<to_hw::PictureParameters, String> {
    let (sps, pps) = (&picture.sps, &picture.pps);
    if picture.kept.len() > 15 {
        return Err(format!("{} pictures to refer to", picture.kept.len()));
    }
    // One that couldn't be given to the driver is stood in for by another.
    let any = picture.kept.iter().rev().find_map(|k| surface(k.id));
    let mut references = [to_hw::Picture::NONE; 15];
    for (i, (out, k)) in references.iter_mut().zip(&picture.kept).enumerate() {
        let used = |by: &[u8]| by.contains(&(i as u8));
        let mut flags = if k.long_term { to_hw::PICTURE_LONG_TERM } else { 0 };
        // A picture is in one of these at most.
        if used(&picture.before) {
            flags |= to_hw::PICTURE_BEFORE;
        } else if used(&picture.after) {
            flags |= to_hw::PICTURE_AFTER;
        } else if used(&picture.long_term) {
            flags |= to_hw::PICTURE_LONG_TERM_USED;
        }
        let surface = surface(k.id).or(any).ok_or("a picture it refers to was lost")?;
        *out = to_hw::Picture { surface, order: k.order, flags, reserved: [0; 4] };
    }
    let (columns, rows) = match &pps.tiles {
        Some(t) => t.layout(sps.ctbs()).map_err(|e| e.to_string())?,
        None => Default::default(),
    };
    let pcm = sps.pcm.as_ref();
    let first = picture.slices.first().ok_or("a picture with no slices")?;
    Ok(to_hw::PictureParameters {
        current: to_hw::Picture { surface: into, order: picture.order, flags: 0, reserved: [0; 4] },
        references,
        width: sps.width,
        height: sps.height,
        pic_fields: picture_fields(sps, pps),
        max_kept_minus1: sps.max_kept.saturating_sub(1),
        depth_luma_minus8: sps.depth_luma - 8,
        depth_chroma_minus8: sps.depth_chroma - 8,
        pcm_depth_luma_minus1: pcm.map_or(0, |p| p.depth_luma - 1),
        pcm_depth_chroma_minus1: pcm.map_or(0, |p| p.depth_chroma - 1),
        log2_min_coding_minus3: sps.log2_min_coding - 3,
        log2_coding_range: sps.log2_coding_range,
        log2_min_transform_minus2: sps.log2_min_transform - 2,
        log2_transform_range: sps.log2_transform_range,
        log2_min_pcm_minus3: pcm.map_or(0, |p| p.log2_min_size - 3),
        log2_pcm_range: pcm.map_or(0, |p| p.log2_size_range),
        max_transform_depth_intra: sps.max_transform_depth_intra,
        max_transform_depth_inter: sps.max_transform_depth_inter,
        init_qp_minus26: pps.init_qp - 26,
        qp_delta_depth: pps.qp_delta_depth.unwrap_or(0),
        cb_qp_offset: pps.cb_qp_offset,
        cr_qp_offset: pps.cr_qp_offset,
        log2_parallel_merge_minus2: pps.log2_parallel_merge - 2,
        tile_columns_minus1: columns.len().saturating_sub(1) as u8,
        tile_rows_minus1: rows.len().saturating_sub(1) as u8,
        // There's no room for the last of the most there can be, which is what's left.
        column_width_minus1: std::array::from_fn(|i| columns.get(i).map_or(0, |w| w - 1)),
        row_height_minus1: std::array::from_fn(|i| rows.get(i).map_or(0, |h| h - 1)),
        slice_fields: flags(&[
            pps.lists_modification,
            sps.long_term,
            sps.temporal_motion,
            pps.cabac_init_present,
            pps.output_flag_present,
            pps.dependent_slices,
            pps.slice_chroma_qp_offsets,
            sps.sample_adaptive_offset,
            pps.deblocking_override,
            pps.no_deblocking,
            pps.slice_extension,
            picture.irap,
            picture.idr,
            // Only intra slices: sure of those where decoding can start.
            picture.irap,
        ]),
        log2_max_order_lsb_minus4: sps.log2_max_order_lsb - 4,
        num_short_term_sets: sps.short_term_sets.len() as u8,
        num_long_term_sets: sps.long_term_sets.len() as u8,
        default_refs_minus1: pps.default_refs.map(|n| n.saturating_sub(1)),
        beta_offset_div2: pps.beta_offset_div2,
        tc_offset_div2: pps.tc_offset_div2,
        extra_slice_bits: pps.extra_slice_bits,
        short_term_bits: first.header.short_term_bits.into(),
        reserved: [0; 8],
    })
}

fn picture_fields(sps: &Sps, pps: &Pps) -> u32 {
    let set = flags(&[
        sps.separate_planes,
        sps.pcm.is_some(),
        sps.scaling.is_some(),
        pps.transform_skip,
        sps.asymmetric_partitions,
        sps.strong_intra_smoothing,
        pps.sign_hiding,
        pps.constrained_intra,
        pps.qp_delta_depth.is_some(),
        pps.weighted_pred,
        pps.weighted_bipred,
        pps.transquant_bypass,
        pps.tiles.is_some(),
        pps.wavefront,
        pps.filter_across_slices,
        pps.tiles.as_ref().is_some_and(|t| t.filter_across),
        sps.pcm.as_ref().is_some_and(|p| p.no_loop_filter),
    ]);
    // Two more say there's no reordering and no B slice. Neither has to be said.
    bits(&[(sps.chroma_format.into(), 2), (set, 17)])
}

fn scaling(l: &ScalingLists) -> to_hw::ScalingLists {
    to_hw::ScalingLists {
        s4: l.s4,
        s8: l.s8,
        s16: l.s16,
        s32: l.s32,
        dc16: l.dc16,
        dc32: l.dc32,
        reserved: [0; 4],
    }
}

fn slice(s: &Slice, unit: &[u8], last: bool) -> Result<to_hw::SliceParameters, String> {
    let h = &s.header;
    let header = unit.get(..s.data).ok_or("a slice that ends in its header")?;
    let mut lists = [[0xff; 15]; 2];
    for (out, list) in lists.iter_mut().zip(&s.lists) {
        for (out, &at) in out.iter_mut().zip(list) {
            *out = at;
        }
    }
    let weights = |list: usize| h.weights.as_ref().map(|w| w.lists[list].as_slice()).unwrap_or_default();
    let (luma, chroma) =
        h.weights.as_ref().map_or((0, 0), |w| (w.log2_denominator_luma, w.log2_denominator_chroma));
    let kind = match h.kind {
        Kind::B => 0,
        Kind::P => 1,
        Kind::I => 2,
    };
    let set = flags(&[
        h.sao[0],
        h.sao[1],
        h.mvd_l1_zero,
        h.cabac_init,
        h.temporal_motion,
        h.no_deblocking,
        h.collocated_from_l0,
        h.filter_across_slices,
    ]);
    Ok(to_hw::SliceParameters {
        data_size: unit.len() as u32,
        data_offset: 0,
        // The whole slice.
        data_flag: 0,
        // Without the emulation prevention bytes, though they're in the data.
        data_byte_offset: (s.data - emulation_bytes(header)) as u32,
        address: h.address,
        lists,
        fields: bits(&[
            (last.into(), 1),
            (h.dependent.into(), 1),
            (kind, 2),
            (h.colour_plane.into(), 2),
            (set, 8),
        ]),
        collocated: if h.temporal_motion { h.collocated } else { 0xff },
        refs_minus1: h.refs.map(|n| n.saturating_sub(1)),
        qp_delta: h.qp_delta,
        cb_qp_offset: h.cb_qp_offset,
        cr_qp_offset: h.cr_qp_offset,
        beta_offset_div2: h.beta_offset_div2,
        tc_offset_div2: h.tc_offset_div2,
        log2_denominator_luma: luma,
        delta_log2_denominator_chroma: chroma as i8 - luma as i8,
        weights: [weighted(weights(0)), weighted(weights(1))],
        five_minus_max_merge: if h.kind == Kind::I { 0 } else { 5 - h.max_merge },
        num_entry_points: h.entry_points.try_into().map_err(|_| "a slice in too many parts")?,
        // Where they are isn't given: the driver doesn't ask.
        entry_points_at: 0,
        emulation_bytes: emulation_bytes(header) as u16,
        reserved: [0; 2],
    })
}

fn weighted(list: &[Weight]) -> to_hw::Weights {
    let mut out = to_hw::Weights::default();
    for (i, w) in list.iter().enumerate().take(15) {
        (out.delta_luma[i], out.luma_offset[i]) = (w.delta[0], w.offset[0]);
        out.delta_chroma[i] = [w.delta[1], w.delta[2]];
        out.chroma_offset[i] = [w.offset[1], w.offset[2]];
    }
    out
}

/// How many emulation prevention bytes are in `data`: the 3 in each 0 0 3.
fn emulation_bytes(data: &[u8]) -> usize {
    let (mut zeros, mut count) = (0, 0);
    for &b in data {
        if zeros >= 2 && b == 3 {
            count += 1;
            zeros = 0;
        } else {
            zeros = if b == 0 { zeros + 1 } else { 0 };
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emulation_prevention_bytes_are_counted_once_each() {
        assert_eq!(emulation_bytes(&[0x26, 1, 0, 0, 3, 0, 0, 3, 1, 3, 0, 3]), 2);
        assert_eq!(emulation_bytes(&[0, 0, 3, 3, 0, 0]), 1);
        assert_eq!(emulation_bytes(&[]), 0);
    }

    /// Every picture of a clip, as the driver's told of it.
    fn told(name: &str) -> Vec<(Picture, to_hw::PictureParameters, Vec<to_hw::SliceParameters>)> {
        let path = format!("{}/../hevc/tests/clips/{name}.h265", env!("CARGO_MANIFEST_DIR"));
        let data = std::fs::read(path).unwrap();
        let mut stream = Sequence::new();
        let mut out = Vec::new();
        for (i, units) in hevc::nal::pictures(&data).iter().enumerate() {
            let p = stream.next(&data, units, i as u64).unwrap().picture.unwrap();
            let all = parameters(&p, 1000, &|id| Some(id as u32)).unwrap();
            let count = p.slices.len();
            let slices = p.slices.iter().enumerate();
            let slices =
                slices.map(|(i, s)| slice(s, &data[s.unit.clone()], i + 1 == count).unwrap()).collect();
            out.push((p, all, slices));
        }
        out
    }

    #[test]
    fn a_picture_says_which_it_uses_and_where() {
        let mut both_ways = 0;
        for name in ["pyramid", "layers", "odd", "apple", "ten-slices"] {
            for (p, all, slices) in told(name) {
                let with = |flag| all.references.iter().filter(|r| r.flags & flag != 0).collect::<Vec<_>>();
                let (before, after) = (with(to_hw::PICTURE_BEFORE), with(to_hw::PICTURE_AFTER));
                assert_eq!((before.len(), after.len()), (p.before.len(), p.after.len()), "{name}");
                assert!(before.iter().all(|r| r.order < p.order) && after.iter().all(|r| r.order > p.order));
                both_ways += u32::from(!before.is_empty() && !after.is_empty());
                assert_eq!(with(to_hw::PICTURE_INVALID).len(), 15 - p.kept.len());
                for s in &slices {
                    for (list, refs) in s.lists.iter().zip(s.refs_minus1) {
                        let given: Vec<_> = list.iter().take_while(|&&at| at != 0xff).collect();
                        assert!(given.is_empty() || given.len() == usize::from(refs) + 1, "{name}");
                        assert!(given.iter().all(|&&at| all.references[usize::from(at)].flags & 0x70 != 0));
                    }
                }
                let lasts: Vec<u32> = slices.iter().map(|s| s.fields & 1).collect();
                assert_eq!(lasts.iter().sum::<u32>(), 1);
                assert_eq!(lasts.last(), Some(&1), "{name}");
            }
        }
        assert!(both_ways > 10, "{both_ways}");
    }

    #[test]
    fn a_streams_choices_are_in_the_bits_libva_has_for_them() {
        // Made with (make.sh): scaling lists, a part for each row, and two slices.
        let pictures = told("ten-slices");
        let (_, all, slices) = &pictures[0];
        assert_eq!(all.pic_fields & 3, 1, "4:2:0");
        assert_eq!((all.pic_fields >> 4 & 1, all.pic_fields >> 15 & 1), (1, 1), "scaling lists, wavefront");
        assert_eq!((all.depth_luma_minus8, all.depth_chroma_minus8), (2, 2));
        assert_eq!((all.width, all.height, slices.len()), (192, 112, 2));
        assert_eq!(all.slice_fields >> 11 & 7, 0b111, "IDR, a start, intra");
        assert_eq!(slices[0].fields >> 2 & 3, 2, "intra");
        assert!(slices[0].address == 0 && slices[1].address > 0);

        let pictures = told("odd");
        let (_, all, slices) = &pictures[1];
        assert_eq!((slices[0].fields >> 2 & 3 != 2, all.slice_fields >> 11 & 7), (true, 0));
    }

    #[test]
    fn a_pictures_fields_are_those_ffmpeg_reads_in_its_headers() {
        // By ffmpeg's trace_headers, each at its place in va_dec_hevc.h. All three have
        // signs hidden (8), quantizer changes (10), weights for P (11) and a part for each
        // row (15).
        let common = 1 | 1 << 8 | 1 << 10 | 1 << 11 | 1 << 15;
        for (name, more) in [
            // Uneven partitions; the loop filter goes across slices.
            ("odd", 1 << 6 | 1 << 16),
            // Scaling lists, strong smoothing.
            ("ten-slices", 1 << 4 | 1 << 7),
            // Strong smoothing, weights for B, the filter across slices.
            ("pyramid", 1 << 7 | 1 << 12 | 1 << 16),
        ] {
            assert_eq!(told(name)[0].1.pic_fields, common | more, "{name}");
        }
    }

    #[test]
    fn a_fades_weights_are_passed_on() {
        let weighted = told("pyramid")
            .iter()
            .flat_map(|t| t.2.clone())
            .any(|s| s.weights[0].delta_luma.iter().chain(&s.weights[0].luma_offset).any(|&w| w != 0));
        assert!(weighted);
    }
}
