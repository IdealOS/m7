//! A slice segment's header (7.3.6.1): what it adds to its picture's parameter sets.

use crate::bits::{Bits, bits_for};
use crate::params::{MAX_DPB, Pps, ShortTermSet, Sps};
use crate::{Error, nal};

/// Slices are predicted from two pictures at a time, one, or none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    B,
    P,
    I,
}

/// A long-term reference: a picture kept however far off it gets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LongTerm {
    /// Its order count, or only the low bits of it.
    pub order: i32,
    pub whole: bool,
    pub used: bool,
}

/// A reference's weight and offset, luma's then the two chroma's: the difference from
/// 1 (`1 << denominator`), and the offset itself.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Weight {
    pub delta: [i8; 3],
    pub offset: [i8; 3],
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Weights {
    pub log2_denominator_luma: u8,
    pub log2_denominator_chroma: u8,
    /// For each entry of the two lists.
    pub lists: [Vec<Weight>; 2],
}

/// A slice segment's header. One that depends on the segment before has that one's
/// values, but for what comes before `dependent`.
#[derive(Debug, Clone, PartialEq)]
pub struct SliceHeader {
    pub first_in_picture: bool,
    pub no_output_of_prior: bool,
    pub pps_id: u8,
    pub address: u32,
    pub dependent: bool,

    pub kind: Kind,
    /// Whether the picture is to be shown.
    pub output: bool,
    pub colour_plane: u8,
    pub order_lsb: u32,
    pub short_term: ShortTermSet,
    /// Bits the short-term set takes in this header, if it's here, and the deltas of
    /// the set it's predicted from.
    pub short_term_bits: u16,
    pub long_term: Vec<LongTerm>,
    pub long_term_bits: u16,
    pub temporal_motion: bool,
    pub sao: [bool; 2],
    /// How many entries of each list it uses.
    pub refs: [u8; 2],
    /// Which of the usable pictures each entry is, if not in the usual order.
    pub modified: [Option<Vec<u8>>; 2],
    pub mvd_l1_zero: bool,
    pub cabac_init: bool,
    pub collocated_from_l0: bool,
    pub collocated: u8,
    pub weights: Option<Weights>,
    pub max_merge: u8,
    pub qp_delta: i8,
    pub cb_qp_offset: i8,
    pub cr_qp_offset: i8,
    pub no_deblocking: bool,
    pub beta_offset_div2: i8,
    pub tc_offset_div2: i8,
    pub filter_across_slices: bool,
    pub entry_points: u32,
}

impl SliceHeader {
    /// The pictures the picture it's in may use: how many entries its lists choose from.
    pub fn usable(&self) -> usize {
        let short = self.short_term.before.iter().chain(&self.short_term.after).filter(|d| d.used).count();
        short + self.long_term.iter().filter(|l| l.used).count()
    }
}

/// The header of slice segment `unit`, and where in the unit its data starts.
/// `before` is the picture's slice segment before it, if any.
pub fn read(
    unit: &[u8],
    pps: impl Fn(u8) -> Option<(std::sync::Arc<Sps>, std::sync::Arc<Pps>)>,
    before: Option<&SliceHeader>,
) -> Result<(SliceHeader, usize), Error> {
    let nal = nal::Header::of(unit)?;
    let b = &mut Bits::new(&unit[2..]);
    let first_in_picture = b.flag()?;
    let no_output_of_prior = nal.is_irap() && b.flag()?;
    let pps_id = b.ue_max(63, "a PPS's number")? as u8;
    let (sps, pps) = pps(pps_id).ok_or(Error::Bad("a slice whose parameter sets never came"))?;
    let (across, down) = sps.ctbs();
    let (mut dependent, mut address) = (false, 0);
    if !first_in_picture {
        dependent = pps.dependent_slices && b.flag()?;
        address = b.u(bits_for(across * down))?;
        if address == 0 || address >= across * down {
            return Err(Error::Bad("where a slice is"));
        }
    }
    let mut h = if dependent {
        let h = before.ok_or(Error::Bad("a slice that depends on one that isn't there"))?.clone();
        SliceHeader { first_in_picture, no_output_of_prior, pps_id, address, dependent, ..h }
    } else {
        let mut h = SliceHeader {
            first_in_picture,
            no_output_of_prior,
            pps_id,
            address,
            dependent,
            kind: Kind::I,
            output: true,
            colour_plane: 0,
            order_lsb: 0,
            short_term: ShortTermSet::default(),
            short_term_bits: 0,
            long_term: Vec::new(),
            long_term_bits: 0,
            temporal_motion: false,
            sao: [false; 2],
            refs: [0; 2],
            modified: [None, None],
            mvd_l1_zero: false,
            cabac_init: false,
            collocated_from_l0: true,
            collocated: 0,
            weights: None,
            max_merge: 0,
            qp_delta: 0,
            cb_qp_offset: 0,
            cr_qp_offset: 0,
            no_deblocking: pps.no_deblocking,
            beta_offset_div2: pps.beta_offset_div2,
            tc_offset_div2: pps.tc_offset_div2,
            filter_across_slices: pps.filter_across_slices,
            entry_points: 0,
        };
        own(b, nal, &sps, &pps, &mut h)?;
        h
    };
    h.entry_points = 0;
    if pps.tiles.is_some() || pps.wavefront {
        // One a row of blocks at most, or one a tile.
        let tiles = pps.tiles.as_ref().map_or(1, |t| u32::from(t.columns) * u32::from(t.rows));
        let most = if pps.wavefront { tiles * down } else { tiles } - 1;
        h.entry_points = b.ue_max(most, "a slice's parts")?;
        if h.entry_points > 0 {
            let size = b.ue_max(31, "a slice's parts")? + 1;
            for _ in 0..h.entry_points {
                b.u(size)?;
            }
        }
    }
    if pps.slice_extension {
        for _ in 0..b.ue_max(256, "a slice's extension")? {
            b.u(8)?;
        }
    }
    Ok((h, 2 + b.align()?))
}

/// What a slice segment that doesn't depend on another has.
fn own(b: &mut Bits, nal: nal::Header, sps: &Sps, pps: &Pps, h: &mut SliceHeader) -> Result<(), Error> {
    b.skip(pps.extra_slice_bits.into())?;
    h.kind = [Kind::B, Kind::P, Kind::I][b.ue_max(2, "a slice's kind")? as usize];
    if nal.is_irap() && h.kind != Kind::I {
        return Err(Error::Bad("a slice's kind"));
    }
    if pps.output_flag_present {
        h.output = b.flag()?;
    }
    if sps.separate_planes {
        h.colour_plane = b.u(2)? as u8;
    }
    if !nal.is_idr() {
        references(b, sps, h)?;
    }
    if sps.sample_adaptive_offset {
        h.sao[0] = b.flag()?;
        h.sao[1] = sps.chroma_format != 0 && !sps.separate_planes && b.flag()?;
    }
    if h.kind != Kind::I {
        prediction(b, sps, pps, h)?;
    }
    h.qp_delta = b.se(-87..=87, "the quantizer")? as i8;
    if pps.slice_chroma_qp_offsets {
        h.cb_qp_offset = b.se(-12..=12, "the quantizer")? as i8;
        h.cr_qp_offset = b.se(-12..=12, "the quantizer")? as i8;
    }
    if pps.deblocking_override && b.flag()? {
        h.no_deblocking = b.flag()?;
        if !h.no_deblocking {
            h.beta_offset_div2 = b.se(-6..=6, "the deblocking filter")? as i8;
            h.tc_offset_div2 = b.se(-6..=6, "the deblocking filter")? as i8;
        }
    }
    if pps.filter_across_slices && (h.sao != [false; 2] || !h.no_deblocking) {
        h.filter_across_slices = b.flag()?;
    }
    Ok(())
}

/// Its place in the order, and the pictures to keep for it and for later ones.
fn references(b: &mut Bits, sps: &Sps, h: &mut SliceHeader) -> Result<(), Error> {
    let lsb_bits = u32::from(sps.log2_max_order_lsb);
    h.order_lsb = b.u(lsb_bits)?;
    let sets = &sps.short_term_sets;
    if !b.flag()? {
        let start = b.read();
        h.short_term = ShortTermSet::read(b, sets.len(), sets, true)?;
        h.short_term_bits = (b.read() - start) as u16;
    } else {
        let i = b.u(bits_for(sets.len() as u32))? as usize;
        h.short_term = sets.get(i).ok_or(Error::Bad("a set of reference pictures"))?.clone();
    }
    if sps.long_term {
        let start = b.read();
        let what = "the long-term pictures";
        let named = sps.long_term_sets.len() as u32;
        let by_number = if named > 0 { b.ue_max(named, what)? } else { 0 };
        let count = by_number + b.ue_max(MAX_DPB as u32, what)?;
        if count as usize + h.short_term.len() > MAX_DPB {
            return Err(Error::Bad(what));
        }
        let mut cycles = 0u32;
        for i in 0..count {
            let (lsb, used) = if i < by_number {
                let n = b.u(bits_for(named))? as usize;
                *sps.long_term_sets.get(n).ok_or(Error::Bad(what))?
            } else {
                (b.u(lsb_bits)?, b.flag()?)
            };
            // 7-52: each counts on from the one before, in either half.
            if i == by_number {
                cycles = 0;
            }
            let whole = b.flag()?;
            if whole {
                cycles = cycles.checked_add(b.ue()?).ok_or(Error::Bad(what))?;
            }
            // With the whole count, the picture's own is added once it's known.
            let back = i64::from(cycles) << lsb_bits;
            let order = if whole { i64::from(lsb) - i64::from(h.order_lsb) - back } else { lsb.into() };
            let order = i32::try_from(order).map_err(|_| Error::Bad(what))?;
            h.long_term.push(LongTerm { order, whole, used });
        }
        h.long_term_bits = (b.read() - start) as u16;
    }
    h.temporal_motion = sps.temporal_motion && b.flag()?;
    Ok(())
}

/// How it's predicted from them.
fn prediction(b: &mut Bits, sps: &Sps, pps: &Pps, h: &mut SliceHeader) -> Result<(), Error> {
    let both = h.kind == Kind::B;
    let lists = if both { 2 } else { 1 };
    h.refs = if both { pps.default_refs } else { [pps.default_refs[0], 0] };
    if b.flag()? {
        for r in &mut h.refs[..lists] {
            *r = b.ue_max(14, "the number of reference pictures")? as u8 + 1;
        }
    }
    let usable = h.usable();
    if usable == 0 {
        return Err(Error::Bad("a slice predicted from no picture"));
    }
    if pps.lists_modification && usable > 1 {
        for l in 0..lists {
            if b.flag()? {
                let bits = bits_for(usable as u32);
                let mut list = Vec::new();
                for _ in 0..h.refs[l] {
                    let n = b.u(bits)?;
                    if n as usize >= usable {
                        return Err(Error::Bad("a list of reference pictures"));
                    }
                    list.push(n as u8);
                }
                h.modified[l] = Some(list);
            }
        }
    }
    h.mvd_l1_zero = both && b.flag()?;
    h.cabac_init = pps.cabac_init_present && b.flag()?;
    if h.temporal_motion {
        h.collocated_from_l0 = !both || b.flag()?;
        let from = h.refs[usize::from(!h.collocated_from_l0)];
        if from > 1 {
            h.collocated = b.ue_max(u32::from(from) - 1, "a reference picture")? as u8;
        }
    }
    if (pps.weighted_pred && !both) || (pps.weighted_bipred && both) {
        h.weights = Some(weights(b, sps, &h.refs[..lists])?);
    }
    h.max_merge = 5 - b.ue_max(4, "the merge candidates")? as u8;
    Ok(())
}

/// pred_weight_table (7.3.6.3).
fn weights(b: &mut Bits, sps: &Sps, refs: &[u8]) -> Result<Weights, Error> {
    let what = "a reference's weight";
    let colour = sps.chroma_format != 0 && !sps.separate_planes;
    let luma = b.ue_max(7, what)? as i32;
    let chroma = if colour { luma + b.se(-luma..=7 - luma, what)? } else { 0 };
    let mut out = Weights {
        log2_denominator_luma: luma as u8,
        log2_denominator_chroma: chroma as u8,
        lists: Default::default(),
    };
    for (list, &count) in out.lists.iter_mut().zip(refs) {
        let mut has = [[false; 2]; MAX_DPB];
        for plane in 0..if colour { 2 } else { 1 } {
            for has in &mut has[..count.into()] {
                has[plane] = b.flag()?;
            }
        }
        for has in &has[..count.into()] {
            let mut w = Weight::default();
            if has[0] {
                w.delta[0] = b.se(-128..=127, what)? as i8;
                w.offset[0] = b.se(-128..=127, what)? as i8;
            }
            for c in 1..if has[1] { 3 } else { 1 } {
                let delta = b.se(-128..=127, what)?;
                let offset = b.se(-512..=511, what)?;
                w.delta[c] = delta as i8;
                // 7-56.
                let weight = (1 << chroma) + delta;
                w.offset[c] = (128 + offset - ((128 * weight) >> chroma)).clamp(-128, 127) as i8;
            }
            list.push(w);
        }
    }
    Ok(out)
}
