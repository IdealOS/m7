//! H.264: a picture's parameters, scaling lists and slices, from what the `h264` crate
//! read.

use std::ops::Range;

use h264::Sequence;
use h264::params::{Order, Pps, Sps};
use h264::slice::{Kind, Weight};

use super::{Codec, Colour, Shape, Step, bits, unsupported};
use crate::graphics::Buffers;
use crate::sys;

impl Codec for Sequence {
    const NAME: &'static str = "H.264";
    type Picture = h264::Picture;

    fn new() -> Sequence {
        Sequence::new()
    }

    fn parameters(&mut self, unit: &[u8]) -> Result<(), String> {
        Sequence::parameters(self, unit).map_err(|e| e.to_string())
    }

    fn shape(&self) -> Result<Shape, String> {
        shape(self.sps().ok_or("the stream's parameters are missing")?)
    }

    fn next(&mut self, data: &[u8], units: &[Range<usize>], id: u64) -> Result<Step<Self::Picture>, String> {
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

    fn shape_of(picture: &Self::Picture) -> Result<Shape, String> {
        shape(&picture.sps)
    }

    fn missing(picture: &Self::Picture) -> usize {
        picture.missing
    }

    fn tell(
        picture: &Self::Picture,
        data: &[u8],
        into: sys::Id,
        surface: &dyn Fn(u64) -> Option<sys::Id>,
        to: &mut Buffers,
    ) -> Result<(), String> {
        let mut told = told(picture, into, surface)?;
        to.add(sys::PICTURE_PARAMETERS, &mut told.picture)?;
        to.add(sys::SCALING_LISTS, &mut told.scaling)?;
        for (slice, of) in told.slices.iter_mut().zip(&picture.slices) {
            to.add_slice(slice, data.get(of.unit.clone()).ok_or("a slice that isn't there")?)?;
        }
        Ok(())
    }
}

fn shape(sps: &Sps) -> Result<Shape, String> {
    let (left, top, width, height) = sps.visible();
    let depth = (sps.depth_luma, sps.depth_chroma);
    let why = if sps.lossless {
        Some("it's lossless".into())
    } else {
        unsupported(sps.chroma_format, depth, (width, height), &[8])
    };
    if let Some(why) = why {
        return Err(why);
    }
    let c = sps.vui.colour;
    Ok(Shape {
        width: u32::from(sps.width) * 16,
        height: u32::from(sps.height) * 16,
        visible: (left.into(), top.into(), width.into(), height.into()),
        max_kept: sps.max_kept() as u32,
        colour: Colour { transfer: c.transfer, matrix: c.matrix, full_range: c.full_range },
        ten: false,
        // High takes in the profiles below it.
        profile: sys::PROFILE_H264_HIGH,
    })
}

/// What to tell of one picture.
struct Told {
    picture: sys::PictureParameters,
    scaling: sys::ScalingLists,
    /// In the order of the picture's own slices, each with its whole unit as its data.
    slices: Vec<sys::SliceParameters>,
}

/// `picture`, to be decoded into `into`. `surface` says where an earlier picture is.
fn told(
    picture: &h264::Picture,
    into: sys::Id,
    surface: &dyn Fn(u64) -> Option<sys::Id>,
) -> Result<Told, String> {
    let (sps, pps) = (&picture.sps, &picture.pps);
    // One that couldn't be given to the driver is stood in for by another.
    let any = picture.kept.iter().rev().find_map(|k| surface(k.id));
    let kept = picture.kept.iter().map(|k| {
        let surface = surface(k.id).or(any).ok_or("a picture it refers to was lost")?;
        Ok(sys::Picture {
            surface,
            frame_idx: k.number,
            flags: if k.long_term { sys::PICTURE_LONG_TERM } else { sys::PICTURE_SHORT_TERM },
            top_order: k.order[0],
            bottom_order: k.order[1],
            reserved: [0; 4],
        })
    });
    let kept = kept.collect::<Result<Vec<_>, &str>>()?;
    if kept.len() > 16 {
        return Err(format!("{} pictures to refer to", kept.len()));
    }
    let mut references = [sys::Picture::NONE; 16];
    references[..kept.len()].copy_from_slice(&kept);
    let current = sys::Picture {
        surface: into,
        frame_idx: picture.frame_num,
        flags: if picture.reference { sys::PICTURE_SHORT_TERM } else { 0 },
        top_order: picture.order[0],
        bottom_order: picture.order[1],
        reserved: [0; 4],
    };
    let scaling = pps.scaling(sps);
    Ok(Told {
        picture: sys::PictureParameters {
            current,
            references,
            width_in_blocks_minus1: sps.width - 1,
            height_in_blocks_minus1: sps.height - 1,
            depth_luma_minus8: sps.depth_luma - 8,
            depth_chroma_minus8: sps.depth_chroma - 8,
            num_ref_frames: sps.max_refs,
            seq_fields: sequence_fields(sps),
            slice_groups: [0; 4],
            qp_minus26: pps.qp,
            qs_minus26: pps.qs,
            cb_qp_offset: pps.chroma_qp_offset[0],
            cr_qp_offset: pps.chroma_qp_offset[1],
            pic_fields: picture_fields(pps, picture.reference),
            frame_num: picture.frame_num as u16,
            reserved: [0; 8],
        },
        scaling: sys::ScalingLists {
            small: scaling.small,
            large: [scaling.large[0], scaling.large[1]],
            reserved: [0; 4],
        },
        slices: picture.slices.iter().map(|s| slice(s, &kept)).collect::<Result<_, _>>()?,
    })
}

fn sequence_fields(sps: &Sps) -> u32 {
    let (kind, lsb, always_zero) = match sps.order {
        Order::Lsb { log2_max } => (0, u32::from(log2_max) - 4, false),
        Order::Cycle { always_zero, .. } => (1, 0, always_zero),
        Order::Decoding => (2, 0, false),
    };
    bits(&[
        (sps.chroma_format.into(), 2),
        (sps.separate_planes.into(), 1),
        (sps.gaps_allowed.into(), 1),
        (sps.frames_only.into(), 1),
        (sps.mbaff.into(), 1),
        (sps.direct_8x8.into(), 1),
        // MinLumaBiPredSize8x8, from level 3.1 on (table A-4).
        ((sps.level >= 31).into(), 1),
        (u32::from(sps.log2_max_frame_num) - 4, 4),
        (kind, 2),
        (lsb, 4),
        (always_zero.into(), 1),
    ])
}

fn picture_fields(pps: &Pps, reference: bool) -> u32 {
    bits(&[
        (pps.cabac.into(), 1),
        (pps.weighted_p.into(), 1),
        (pps.weighted_b.into(), 2),
        (pps.transform_8x8.into(), 1),
        // Not a field on its own.
        (0, 1),
        (pps.constrained_intra.into(), 1),
        (pps.bottom_order.into(), 1),
        (pps.deblocking_control.into(), 1),
        (pps.redundant_pictures.into(), 1),
        (reference.into(), 1),
    ])
}

fn slice(s: &h264::Slice, kept: &[sys::Picture]) -> Result<sys::SliceParameters, String> {
    let h = &s.header;
    let mut lists = [[sys::Picture::NONE; 32]; 2];
    for (out, list) in lists.iter_mut().zip(&s.lists) {
        for (out, &at) in out.iter_mut().zip(list) {
            *out = *kept.get(usize::from(at)).ok_or("a reference that isn't there")?;
        }
    }
    let weights = |list: usize| h.weights.as_ref().map(|w| w.lists[list].as_slice()).unwrap_or_default();
    let (luma, chroma) =
        h.weights.as_ref().map_or((0, 0), |w| (w.log2_denominator_luma, w.log2_denominator_chroma));
    Ok(sys::SliceParameters {
        data_size: s.unit.len() as u32,
        data_offset: 0,
        // The whole slice.
        data_flag: 0,
        data_bit_offset: h.data.try_into().map_err(|_| "a slice with an enormous header")?,
        first_block: h.first.try_into().map_err(|_| "an enormous picture")?,
        kind: match h.kind {
            Kind::P => 0,
            Kind::B => 1,
            Kind::I => 2,
        },
        direct_spatial: h.direct_spatial.into(),
        refs_minus1: h.refs.map(|n| n.saturating_sub(1)),
        cabac_init: h.cabac_init,
        qp_delta: h.qp_delta,
        deblocking_off: h.deblocking_off,
        alpha_offset_div2: h.alpha_offset_div2,
        beta_offset_div2: h.beta_offset_div2,
        lists,
        log2_denominator_luma: luma,
        log2_denominator_chroma: chroma,
        weights: [weighted(weights(0)), weighted(weights(1))],
        reserved: [0; 4],
    })
}

/// A list's weights. Entries without their own have the usual weight already.
fn weighted(list: &[Weight]) -> sys::Weights {
    let mut out = sys::Weights {
        luma_given: (!list.is_empty()).into(),
        luma_weight: [0; 32],
        luma_offset: [0; 32],
        chroma_given: (!list.is_empty()).into(),
        chroma_weight: [[0; 2]; 32],
        chroma_offset: [[0; 2]; 32],
    };
    for (i, w) in list.iter().enumerate().take(32) {
        let offset = w.offset.map(i16::from);
        (out.luma_weight[i], out.luma_offset[i]) = (w.weight[0], offset[0]);
        out.chroma_weight[i] = [w.weight[1], w.weight[2]];
        out.chroma_offset[i] = [offset[1], offset[2]];
    }
    out
}
