//! Parameter sets: the sequence's (SPS: size, depth, tools) and the picture's (PPS).
//! Every count and size is checked against the standard's limits as it's read, so what
//! uses them needn't. Numbers in comments are clauses of ITU-T H.265.

use crate::bits::Bits;
use crate::{Error, nal};

/// Decoded pictures a stream may ask to have kept, the one being decoded included.
pub const MAX_DPB: usize = 16;

/// Pictures a picture may refer to, by how far they are from it in display order
/// (st_ref_pic_set, 7.3.7).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShortTermSet {
    /// Before it, nearest first: negative.
    pub before: Vec<RefDelta>,
    /// After it, nearest first: positive.
    pub after: Vec<RefDelta>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefDelta {
    pub delta: i32,
    /// Used by this picture, rather than kept for later ones.
    pub used: bool,
}

impl ShortTermSet {
    pub fn len(&self) -> usize {
        self.before.len() + self.after.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Set number `index`, `earlier` being those before it (all of the SPS's, for one
    /// in a slice header, which may count back from their end).
    pub(crate) fn read(
        b: &mut Bits,
        index: usize,
        earlier: &[ShortTermSet],
        in_slice: bool,
    ) -> Result<ShortTermSet, Error> {
        let bad = Error::Bad("a set of reference pictures");
        let set = if index > 0 && b.flag()? {
            // Another set moved by a delta (7.4.8).
            let back = if in_slice { b.ue_max(index as u32 - 1, "a set of reference pictures")? } else { 0 };
            let from = &earlier[index - 1 - back as usize];
            let negative = b.flag()?;
            let by = b.ue_max(0x7fff, "a set of reference pictures")? as i32 + 1;
            let by = if negative { -by } else { by };
            // Whether each of its entries, then the picture it was for, is used by
            // this one, kept, or neither.
            let mut keep = Vec::with_capacity(from.len() + 1);
            for _ in 0..=from.len() {
                let used = b.flag()?;
                keep.push((used || b.flag()?).then_some(used));
            }
            let moved = |deltas: &[RefDelta], first: usize| -> Vec<RefDelta> {
                let entries = deltas.iter().enumerate();
                entries
                    .filter_map(|(i, d)| Some(RefDelta { delta: d.delta + by, used: keep[first + i]? }))
                    .collect()
            };
            let (n, p) = (moved(&from.before, 0), moved(&from.after, from.before.len()));
            let own = keep[from.len()].map(|used| RefDelta { delta: by, used });
            // Each side in order of distance: the other side's that crossed over
            // (farthest there, nearest here), the picture itself, then its own.
            let side = |crossed: &[RefDelta], stayed: &[RefDelta], sign: i32| -> Vec<RefDelta> {
                let here = |d: &&RefDelta| d.delta * sign > 0;
                crossed.iter().rev().chain(own.iter()).chain(stayed).filter(here).copied().collect()
            };
            ShortTermSet { before: side(&p, &n, -1), after: side(&n, &p, 1) }
        } else {
            let most = MAX_DPB as u32;
            let before = b.ue_max(most, "a set of reference pictures")?;
            let after = b.ue_max(most - before, "a set of reference pictures")?;
            let mut side = |count: u32, sign: i32| -> Result<Vec<RefDelta>, Error> {
                let mut delta = 0;
                (0..count)
                    .map(|_| {
                        delta += sign * (b.ue_max(0x7fff, "a set of reference pictures")? as i32 + 1);
                        Ok(RefDelta { delta, used: b.flag()? })
                    })
                    .collect()
            };
            ShortTermSet { before: side(before, -1)?, after: side(after, 1)? }
        };
        if set.len() > MAX_DPB { Err(bad) } else { Ok(set) }
    }
}

/// The weights each frequency is quantized with, in raster order.
#[derive(Debug, Clone, PartialEq)]
pub struct ScalingLists {
    pub s4: [[u8; 16]; 6],
    pub s8: [[u8; 64]; 6],
    pub s16: [[u8; 64]; 6],
    pub s32: [[u8; 64]; 2],
    pub dc16: [u8; 6],
    pub dc32: [u8; 2],
}

/// Table 7-6's default lists for 8x8 and up, in coded (up-right diagonal) order.
const DEFAULT_INTRA: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19, 20, 21, 20,
    19, 21, 24, 22, 22, 24, 24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35, 35, 31, 29, 36, 41, 44,
    41, 36, 47, 54, 54, 47, 65, 70, 65, 88, 88, 115,
];
const DEFAULT_INTER: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20, 20, 20, 20,
    20, 20, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28, 28, 28, 28, 33, 33, 33,
    33, 33, 41, 41, 41, 41, 54, 54, 54, 71, 71, 91,
];

/// `list` in coded order, put in raster order, `side` to a row (6.5.3).
fn raster<const N: usize>(list: &[u8], side: usize) -> [u8; N] {
    let mut out = [0; N];
    let mut from = list.iter();
    for diagonal in 0..2 * side - 1 {
        // Up and to the right.
        for x in 0..side {
            if let Some(y) = diagonal.checked_sub(x).filter(|&y| y < side) {
                out[y * side + x] = *from.next().unwrap_or(&16);
            }
        }
    }
    out
}

impl Default for ScalingLists {
    fn default() -> ScalingLists {
        let of = |i: usize| raster(if i < 3 { &DEFAULT_INTRA } else { &DEFAULT_INTER }, 8);
        let six: [[u8; 64]; 6] = std::array::from_fn(of);
        ScalingLists {
            s4: [[16; 16]; 6],
            s8: six,
            s16: six,
            s32: [six[0], six[3]],
            dc16: [16; 6],
            dc32: [16; 2],
        }
    }
}

impl ScalingLists {
    /// scaling_list_data (7.3.4).
    fn read(b: &mut Bits) -> Result<ScalingLists, Error> {
        let mut out = ScalingLists::default();
        for size in 0..4 {
            let count = if size == 0 { 16 } else { 64 };
            // Coded lists of this size so far, and their first coefficients.
            let mut lists: Vec<([u8; 64], u8)> = Vec::new();
            for matrix in 0..if size == 3 { 2 } else { 6 } {
                let default = || {
                    let intra = if size == 3 { matrix == 0 } else { matrix < 3 };
                    let list = if intra { DEFAULT_INTRA } else { DEFAULT_INTER };
                    (if size == 0 { [16; 64] } else { list }, 16)
                };
                let entry = if !b.flag()? {
                    // The default, or the same as an earlier one.
                    match b.ue_max(matrix, "a scaling list")? {
                        0 => default(),
                        back => lists[(matrix - back) as usize],
                    }
                } else {
                    let (mut next, mut dc) = (8, 16);
                    if size > 1 {
                        next = b.se(-7..=247, "a scaling list")? + 8;
                        dc = next as u8;
                    }
                    let mut list = [16; 64];
                    for v in &mut list[..count] {
                        next = (next + b.se(-128..=127, "a scaling list")?).rem_euclid(256);
                        *v = next as u8;
                    }
                    (list, dc)
                };
                lists.push(entry);
            }
            for (i, (list, dc)) in lists.iter().enumerate() {
                match size {
                    0 => out.s4[i] = raster(list, 4),
                    1 => out.s8[i] = raster(list, 8),
                    2 => (out.s16[i], out.dc16[i]) = (raster(list, 8), *dc),
                    _ => (out.s32[i], out.dc32[i]) = (raster(list, 8), *dc),
                }
            }
        }
        Ok(out)
    }
}

/// Uncompressed blocks' depths and sizes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pcm {
    pub depth_luma: u8,
    pub depth_chroma: u8,
    pub log2_min_size: u8,
    pub log2_size_range: u8,
    pub no_loop_filter: bool,
}

/// How the stream says its colours are to be read (VUI; the codes of H.273).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colour {
    pub full_range: bool,
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
}

impl Default for Colour {
    fn default() -> Colour {
        // 2: not said.
        Colour { full_range: false, primaries: 2, transfer: 2, matrix: 2 }
    }
}

/// A sequence parameter set.
#[derive(Debug, Clone, PartialEq)]
pub struct Sps {
    pub vps_id: u8,
    pub id: u8,
    pub max_sub_layers: u8,
    /// Main is 1, Main 10 is 2.
    pub profile: u8,
    /// 30 times the level's number.
    pub level: u8,
    /// 1 is 4:2:0.
    pub chroma_format: u8,
    pub separate_planes: bool,
    pub width: u16,
    pub height: u16,
    /// Luma samples cut off the left, right, top and bottom.
    pub crop: [u16; 4],
    pub depth_luma: u8,
    pub depth_chroma: u8,
    pub log2_max_order_lsb: u8,
    /// Of the highest temporal layer: pictures kept (the one being decoded
    /// included), how many may be decoded before one shown earlier, and how long one
    /// may wait to be shown (0: no limit).
    pub max_kept: u8,
    pub max_reorder: u8,
    pub max_latency_plus1: u32,
    pub log2_min_coding: u8,
    pub log2_coding_range: u8,
    pub log2_min_transform: u8,
    pub log2_transform_range: u8,
    pub max_transform_depth_inter: u8,
    pub max_transform_depth_intra: u8,
    /// The lists, if it scales at all.
    pub scaling: Option<ScalingLists>,
    pub asymmetric_partitions: bool,
    pub sample_adaptive_offset: bool,
    pub pcm: Option<Pcm>,
    pub short_term_sets: Vec<ShortTermSet>,
    pub long_term: bool,
    /// Long-term pictures slices can name by number: the low bits of their order
    /// count, and whether the picture uses them.
    pub long_term_sets: Vec<(u32, bool)>,
    pub temporal_motion: bool,
    pub strong_intra_smoothing: bool,
    pub colour: Colour,
    /// Ticks a second and in a picture, if it says.
    pub timing: Option<(u32, u32)>,
}

impl Sps {
    /// Read SPS NAL unit `unit`, its header included.
    pub fn read(unit: &[u8]) -> Result<Sps, Error> {
        if nal::Header::of(unit)?.kind != nal::SPS {
            return Err(Error::Bad("not an SPS"));
        }
        let b = &mut Bits::new(&unit[2..]);
        let vps_id = b.u(4)? as u8;
        let sub_layers = b.u(3)?;
        if sub_layers > 6 {
            return Err(Error::Bad("the number of temporal layers"));
        }
        b.skip(1)?;
        let (profile, level) = profile_tier_level(b, sub_layers)?;
        let id = b.ue_max(15, "an SPS's number")? as u8;
        let chroma_format = b.ue_max(3, "the chroma format")? as u8;
        let separate_planes = chroma_format == 3 && b.flag()?;
        let width = b.ue_max(16888, "the picture's width")?;
        let height = b.ue_max(16888, "the picture's height")?;
        let mut crop = [0; 4];
        if b.flag()? {
            // In chroma samples.
            let (sx, sy) =
                (if matches!(chroma_format, 1 | 2) { 2 } else { 1 }, if chroma_format == 1 { 2 } else { 1 });
            for (c, scale) in crop.iter_mut().zip([sx, sx, sy, sy]) {
                *c = (b.ue_max(8444, "the picture's cropping")? * scale) as u16;
            }
        }
        if u32::from(crop[0]) + u32::from(crop[1]) >= width
            || u32::from(crop[2]) + u32::from(crop[3]) >= height
        {
            return Err(Error::Bad("the picture's cropping"));
        }
        let depth_luma = b.ue_max(8, "the bit depth")? as u8 + 8;
        let depth_chroma = b.ue_max(8, "the bit depth")? as u8 + 8;
        let log2_max_order_lsb = b.ue_max(12, "the size of a picture's order")? as u8 + 4;
        let (mut max_kept, mut max_reorder, mut max_latency_plus1) = (1, 0, 0);
        for _ in 0..if b.flag()? { sub_layers + 1 } else { 1 } {
            max_kept = b.ue_max(MAX_DPB as u32 - 1, "the pictures to keep")? as u8 + 1;
            max_reorder = b.ue_max(u32::from(max_kept) - 1, "the pictures to reorder")? as u8;
            max_latency_plus1 = b.ue()?;
        }
        let log2_min_coding = b.ue_max(3, "a block size")? as u8 + 3;
        let log2_coding_range = b.ue_max(3, "a block size")? as u8;
        let log2_min_transform = b.ue_max(3, "a block size")? as u8 + 2;
        let log2_transform_range = b.ue_max(3, "a block size")? as u8;
        let log2_ctb = log2_min_coding + log2_coding_range;
        let log2_max_transform = log2_min_transform + log2_transform_range;
        // 7.4.3.2.1.
        if !(4..=6).contains(&log2_ctb)
            || log2_min_transform >= log2_min_coding
            || log2_max_transform > log2_ctb.min(5)
        {
            return Err(Error::Bad("a block size"));
        }
        let min_coding = 1 << log2_min_coding;
        if width == 0 || height == 0 || width % min_coding != 0 || height % min_coding != 0 {
            return Err(Error::Bad("the picture's size"));
        }
        let deepest = u32::from(log2_ctb - log2_min_transform);
        let max_transform_depth_inter = b.ue_max(deepest, "a transform depth")? as u8;
        let max_transform_depth_intra = b.ue_max(deepest, "a transform depth")? as u8;
        let scaling = match b.flag()? {
            true if b.flag()? => Some(ScalingLists::read(b)?),
            true => Some(ScalingLists::default()),
            false => None,
        };
        let asymmetric_partitions = b.flag()?;
        let sample_adaptive_offset = b.flag()?;
        let pcm = if b.flag()? {
            let pcm = Pcm {
                depth_luma: b.u(4)? as u8 + 1,
                depth_chroma: b.u(4)? as u8 + 1,
                log2_min_size: b.ue_max(2, "an uncompressed block's size")? as u8 + 3,
                log2_size_range: b.ue_max(2, "an uncompressed block's size")? as u8,
                no_loop_filter: b.flag()?,
            };
            if pcm.depth_luma > depth_luma || pcm.depth_chroma > depth_chroma {
                return Err(Error::Bad("an uncompressed block's depth"));
            }
            if pcm.log2_min_size + pcm.log2_size_range > log2_ctb.min(5) {
                return Err(Error::Bad("an uncompressed block's size"));
            }
            Some(pcm)
        } else {
            None
        };
        let mut short_term_sets = Vec::new();
        for i in 0..b.ue_max(64, "the sets of reference pictures")? as usize {
            let set = ShortTermSet::read(b, i, &short_term_sets, false)?;
            short_term_sets.push(set);
        }
        let long_term = b.flag()?;
        let mut long_term_sets = Vec::new();
        if long_term {
            for _ in 0..b.ue_max(32, "the long-term pictures")? {
                long_term_sets.push((b.u(u32::from(log2_max_order_lsb))?, b.flag()?));
            }
        }
        let temporal_motion = b.flag()?;
        let strong_intra_smoothing = b.flag()?;
        let (colour, timing) = if b.flag()? { vui(b, sub_layers)? } else { Default::default() };
        // The extensions: 4:2:2 and up, more than one layer, 3D, screen content.
        if b.flag()? && b.u(8)? != 0 {
            return Err(Error::Unsupported("an extension of H.265"));
        }
        Ok(Sps {
            vps_id,
            id,
            max_sub_layers: sub_layers as u8 + 1,
            profile,
            level,
            chroma_format,
            separate_planes,
            width: width as u16,
            height: height as u16,
            crop,
            depth_luma,
            depth_chroma,
            log2_max_order_lsb,
            max_kept,
            max_reorder,
            max_latency_plus1,
            log2_min_coding,
            log2_coding_range,
            log2_min_transform,
            log2_transform_range,
            max_transform_depth_inter,
            max_transform_depth_intra,
            scaling,
            asymmetric_partitions,
            sample_adaptive_offset,
            pcm,
            short_term_sets,
            long_term,
            long_term_sets,
            temporal_motion,
            strong_intra_smoothing,
            colour,
            timing,
        })
    }

    /// The size of its largest blocks (coding tree units), as a power of two.
    pub fn log2_ctb(&self) -> u8 {
        self.log2_min_coding + self.log2_coding_range
    }

    /// Coding tree units across and down.
    pub fn ctbs(&self) -> (u32, u32) {
        let size = 1 << self.log2_ctb();
        (u32::from(self.width).div_ceil(size), u32::from(self.height).div_ceil(size))
    }

    /// The part of the picture to show: left, top, width and height.
    pub fn visible(&self) -> (u16, u16, u16, u16) {
        let [l, r, t, b] = self.crop;
        (l, t, self.width - l - r, self.height - t - b)
    }
}

/// profile_tier_level (7.3.3): the profile and the level.
fn profile_tier_level(b: &mut Bits, sub_layers: u32) -> Result<(u8, u8), Error> {
    b.skip(3)?;
    let profile = b.u(5)? as u8;
    let compatible = b.u(32)?;
    b.skip(48)?;
    let level = b.u(8)? as u8;
    let mut present = Vec::new();
    for _ in 0..sub_layers {
        present.push((b.flag()?, b.flag()?));
    }
    if sub_layers > 0 {
        b.skip(2 * (8 - sub_layers))?;
    }
    for (profile, level) in present {
        b.skip(if profile { 88 } else { 0 } + if level { 8 } else { 0 })?;
    }
    // Some streams leave the profile out and only say what they're compatible with.
    let named = (1..32).find(|i| compatible >> (31 - i) & 1 == 1).unwrap_or(0);
    Ok((if profile == 0 { named } else { profile }, level))
}

/// vui_parameters (E.2.1): the colours and the frame rate; the rest is stepped over.
fn vui(b: &mut Bits, sub_layers: u32) -> Result<(Colour, Option<(u32, u32)>), Error> {
    let mut colour = Colour::default();
    if b.flag()? && b.u(8)? == 255 {
        b.skip(32)?;
    }
    if b.flag()? {
        b.skip(1)?;
    }
    if b.flag()? {
        b.skip(3)?;
        colour.full_range = b.flag()?;
        if b.flag()? {
            (colour.primaries, colour.transfer, colour.matrix) =
                (b.u(8)? as u8, b.u(8)? as u8, b.u(8)? as u8);
        }
    }
    if b.flag()? {
        b.ue()?;
        b.ue()?;
    }
    b.skip(3)?;
    if b.flag()? {
        for _ in 0..4 {
            b.ue()?;
        }
    }
    let mut timing = None;
    if b.flag()? {
        let (tick, scale) = (b.u(32)?, b.u(32)?);
        timing = (tick > 0 && scale > 0).then_some((scale, tick));
        if b.flag()? {
            b.ue()?;
        }
        if b.flag()? {
            hrd(b, sub_layers)?;
        }
    }
    if b.flag()? {
        b.skip(3)?;
        for _ in 0..5 {
            b.ue()?;
        }
    }
    Ok((colour, timing))
}

/// hrd_parameters (E.2.2), stepped over.
fn hrd(b: &mut Bits, sub_layers: u32) -> Result<(), Error> {
    let kinds = [b.flag()?, b.flag()?];
    let mut sub_picture = false;
    if kinds != [false; 2] {
        sub_picture = b.flag()?;
        if sub_picture {
            b.skip(19)?;
        }
        b.skip(8)?;
        if sub_picture {
            b.skip(4)?;
        }
        b.skip(15)?;
    }
    for _ in 0..=sub_layers {
        let fixed = b.flag()? || b.flag()?;
        let mut low_delay = false;
        if fixed {
            b.ue()?;
        } else {
            low_delay = b.flag()?;
        }
        let buffers = if low_delay { 1 } else { b.ue_max(31, "the stream's buffering")? + 1 };
        for _ in 0..buffers * kinds.iter().filter(|&&k| k).count() as u32 {
            for _ in 0..if sub_picture { 4 } else { 2 } {
                b.ue()?;
            }
            b.skip(1)?;
        }
    }
    Ok(())
}

/// A picture parameter set.
#[derive(Debug, Clone, PartialEq)]
pub struct Pps {
    pub id: u8,
    pub sps_id: u8,
    pub dependent_slices: bool,
    pub output_flag_present: bool,
    pub extra_slice_bits: u8,
    pub sign_hiding: bool,
    pub cabac_init_present: bool,
    /// How many references each list has unless a slice says.
    pub default_refs: [u8; 2],
    pub init_qp: i8,
    pub constrained_intra: bool,
    pub transform_skip: bool,
    pub qp_delta_depth: Option<u8>,
    pub cb_qp_offset: i8,
    pub cr_qp_offset: i8,
    pub slice_chroma_qp_offsets: bool,
    pub weighted_pred: bool,
    pub weighted_bipred: bool,
    pub transquant_bypass: bool,
    pub wavefront: bool,
    pub tiles: Option<Tiles>,
    pub filter_across_slices: bool,
    pub deblocking_control: bool,
    pub deblocking_override: bool,
    pub no_deblocking: bool,
    pub beta_offset_div2: i8,
    pub tc_offset_div2: i8,
    pub scaling: Option<ScalingLists>,
    pub lists_modification: bool,
    pub log2_parallel_merge: u8,
    pub slice_extension: bool,
}

/// A picture cut into tiles.
#[derive(Debug, Clone, PartialEq)]
pub struct Tiles {
    /// Columns and rows; as few as 1 of each.
    pub columns: u8,
    pub rows: u8,
    /// The sizes of all but the last of each, in coding tree units, or `None` for an
    /// even split.
    pub sizes: Option<(Vec<u16>, Vec<u16>)>,
    pub filter_across: bool,
}

impl Tiles {
    /// Every column's width and every row's height, for a picture of `ctbs`; an error
    /// if they don't fit in it.
    pub fn layout(&self, ctbs: (u32, u32)) -> Result<(Vec<u16>, Vec<u16>), Error> {
        let split = |count: u8, given: Option<&Vec<u16>>, total: u32| -> Result<Vec<u16>, Error> {
            let n = u32::from(count);
            let mut sizes: Vec<u32> = match given {
                Some(g) => g.iter().map(|&s| s.into()).collect(),
                // 6-3 and 6-4.
                None => (0..n).map(|i| (i + 1) * total / n - i * total / n).collect(),
            };
            if given.is_some() {
                sizes.push(total.saturating_sub(sizes.iter().sum()));
            }
            if sizes.contains(&0) || sizes.iter().sum::<u32>() != total {
                return Err(Error::Bad("the tiles"));
            }
            Ok(sizes.into_iter().map(|s| s as u16).collect())
        };
        let sizes = self.sizes.as_ref();
        Ok((
            split(self.columns, sizes.map(|s| &s.0), ctbs.0)?,
            split(self.rows, sizes.map(|s| &s.1), ctbs.1)?,
        ))
    }
}

impl Pps {
    /// Read PPS NAL unit `unit`, its header included.
    pub fn read(unit: &[u8]) -> Result<Pps, Error> {
        if nal::Header::of(unit)?.kind != nal::PPS {
            return Err(Error::Bad("not a PPS"));
        }
        let b = &mut Bits::new(&unit[2..]);
        let id = b.ue_max(63, "a PPS's number")? as u8;
        let sps_id = b.ue_max(15, "an SPS's number")? as u8;
        let dependent_slices = b.flag()?;
        let output_flag_present = b.flag()?;
        let extra_slice_bits = b.u(3)? as u8;
        let sign_hiding = b.flag()?;
        let cabac_init_present = b.flag()?;
        let refs = "the number of reference pictures";
        let default_refs = [b.ue_max(14, refs)? as u8 + 1, b.ue_max(14, refs)? as u8 + 1];
        // Down to -(26 + 6 * 2) for 10 bits, less for more.
        let init_qp = b.se(-74..=25, "the quantizer")? as i8 + 26;
        let constrained_intra = b.flag()?;
        let transform_skip = b.flag()?;
        let qp_delta_depth = if b.flag()? { Some(b.ue_max(3, "the quantizer's depth")? as u8) } else { None };
        let cb_qp_offset = b.se(-12..=12, "the quantizer")? as i8;
        let cr_qp_offset = b.se(-12..=12, "the quantizer")? as i8;
        let slice_chroma_qp_offsets = b.flag()?;
        let weighted_pred = b.flag()?;
        let weighted_bipred = b.flag()?;
        let transquant_bypass = b.flag()?;
        let tiled = b.flag()?;
        let wavefront = b.flag()?;
        let tiles = if tiled {
            // Table A.8's most.
            let columns = b.ue_max(19, "the tiles")? as u8 + 1;
            let rows = b.ue_max(21, "the tiles")? as u8 + 1;
            let sizes = if b.flag()? {
                None
            } else {
                let mut some = |n: u8| -> Result<Vec<u16>, Error> {
                    (1..n).map(|_| Ok(b.ue_max(1055, "the tiles")? as u16 + 1)).collect()
                };
                Some((some(columns)?, some(rows)?))
            };
            Some(Tiles { columns, rows, sizes, filter_across: b.flag()? })
        } else {
            None
        };
        let filter_across_slices = b.flag()?;
        let deblocking_control = b.flag()?;
        let (mut deblocking_override, mut no_deblocking) = (false, false);
        let (mut beta_offset_div2, mut tc_offset_div2) = (0, 0);
        if deblocking_control {
            deblocking_override = b.flag()?;
            no_deblocking = b.flag()?;
            if !no_deblocking {
                beta_offset_div2 = b.se(-6..=6, "the deblocking filter")? as i8;
                tc_offset_div2 = b.se(-6..=6, "the deblocking filter")? as i8;
            }
        }
        let scaling = if b.flag()? { Some(ScalingLists::read(b)?) } else { None };
        let lists_modification = b.flag()?;
        let log2_parallel_merge = b.ue_max(4, "a block size")? as u8 + 2;
        let slice_extension = b.flag()?;
        if b.flag()? && b.u(8)? != 0 {
            return Err(Error::Unsupported("an extension of H.265"));
        }
        Ok(Pps {
            id,
            sps_id,
            dependent_slices,
            output_flag_present,
            extra_slice_bits,
            sign_hiding,
            cabac_init_present,
            default_refs,
            init_qp,
            constrained_intra,
            transform_skip,
            qp_delta_depth,
            cb_qp_offset,
            cr_qp_offset,
            slice_chroma_qp_offsets,
            weighted_pred,
            weighted_bipred,
            transquant_bypass,
            wavefront,
            tiles,
            filter_across_slices,
            deblocking_control,
            deblocking_override,
            no_deblocking,
            beta_offset_div2,
            tc_offset_div2,
            scaling,
            lists_modification,
            log2_parallel_merge,
            slice_extension,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::write::Writer;

    fn deltas(set: &[RefDelta]) -> Vec<(i32, bool)> {
        set.iter().map(|d| (d.delta, d.used)).collect()
    }

    fn set(
        w: &Writer,
        index: usize,
        earlier: &[ShortTermSet],
        in_slice: bool,
    ) -> Result<ShortTermSet, Error> {
        ShortTermSet::read(&mut Bits::new(&w.unit(1)[2..]), index, earlier, in_slice)
    }

    #[test]
    fn a_set_moved_from_another() {
        // -1, -3 (kept only) and +2.
        let mut w = Writer::default();
        w.ue(2).ue(1).ue(0).u(1, 1).ue(1).u(1, 0).ue(1).u(1, 1);
        let first = set(&w, 0, &[], false).unwrap();
        assert_eq!(deltas(&first.before), [(-1, true), (-3, false)]);
        assert_eq!(deltas(&first.after), [(2, true)]);
        // Two pictures on: -2 becomes the first's own, +2 lands on the picture itself
        // and so drops out, the rest move away.
        let mut w = Writer::default();
        w.u(1, 1).u(1, 1).ue(1).flags(&[1, 1, 1, 1]);
        let moved = set(&w, 1, std::slice::from_ref(&first), false).unwrap();
        assert_eq!(deltas(&moved.before), [(-2, true), (-3, true), (-5, true)]);
        assert!(moved.after.is_empty());
        // One back, from a slice, dropping -3's (used 0, kept 0): some cross over.
        let mut w = Writer::default();
        w.u(1, 1).ue(0).u(1, 0).ue(1).flags(&[1, 0, 0, 1, 1]);
        let moved = set(&w, 1, &[first], true).unwrap();
        assert!(moved.before.is_empty());
        assert_eq!(deltas(&moved.after), [(1, true), (2, true), (4, true)]);
        // From a set there isn't, and more pictures than there can be.
        let mut w = Writer::default();
        assert!(set(w.u(1, 1).ue(1).u(8, 0), 1, &[moved], true).is_err());
        assert!(set(Writer::default().ue(9).ue(8), 0, &[], false).is_err());
    }

    #[test]
    fn scaling_lists() {
        // The default's corners, in raster order (tables 7-5 and 7-6).
        let d = ScalingLists::default();
        assert_eq!((d.s8[0][0], d.s8[0][7], d.s8[0][56], d.s8[0][63], d.s8[3][63]), (16, 24, 24, 115, 91));
        let mut w = Writer::default();
        // 4x4: the first a ramp of its own, the second like it, the rest the default.
        w.u(1, 1);
        (0..16).for_each(|_| _ = w.se(1));
        w.u(1, 0).ue(1);
        (2..6).for_each(|_| _ = w.u(1, 0).ue(0));
        // 8x8: default. 16x16: the first flat at 20 with 40 for the lowest; one like it.
        (0..6).for_each(|_| _ = w.u(1, 0).ue(0));
        w.u(1, 1).se(32).se(-20);
        (1..64).for_each(|_| _ = w.se(0));
        w.u(1, 0).ue(1);
        (2..6).for_each(|_| _ = w.u(1, 0).ue(0));
        (0..2).for_each(|_| _ = w.u(1, 0).ue(0));
        let l = ScalingLists::read(&mut Bits::new(&w.unit(1)[2..])).unwrap();
        // Up and to the right from each row's start: 9 | 10, 11 | 12, 13, 14 ...
        assert_eq!(l.s4[0], [9, 11, 14, 18, 10, 13, 17, 21, 12, 16, 20, 23, 15, 19, 22, 24]);
        assert_eq!((l.s4[1], l.s4[2]), (l.s4[0], [16; 16]));
        assert_eq!((l.dc16[0], l.dc16[1], l.dc16[2]), (40, 40, 16));
        assert_eq!((l.s16[0], l.s16[1], l.s16[2]), ([20; 64], [20; 64], d.s16[2]));
        assert_eq!((l.s8, l.s32), (d.s8, d.s32));
    }

    #[test]
    fn tiles() {
        let t = Tiles { columns: 3, rows: 2, sizes: None, filter_across: true };
        assert_eq!(t.layout((10, 5)), Ok((vec![3, 3, 4], vec![2, 3])));
        assert!(t.layout((2, 5)).is_err());
        let t = Tiles { sizes: Some((vec![4, 1], vec![2])), ..t };
        assert_eq!(t.layout((10, 5)), Ok((vec![4, 1, 5], vec![2, 3])));
        assert!(t.layout((5, 5)).is_err());
        assert!(t.layout((4, 5)).is_err());
    }
}
