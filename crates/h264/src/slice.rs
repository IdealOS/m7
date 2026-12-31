//! A slice's header (7.3.3): what it adds to its picture's parameter sets.

use hevc::bits::Bits;

use crate::params::{Order, Pps, Sps};
use crate::{Error, nal};

/// Slices are predicted from two pictures at a time, one, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    P,
    B,
    I,
}

/// A step in changing a list of references from the usual order (7.4.3.1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Move {
    /// The next is the picture this many frame numbers from the one before.
    Short(i32),
    Long(u32),
}

/// What becomes of the pictures referred to, once this one's decoded (7.4.3.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Marking {
    /// Forget the picture this many frame numbers back.
    ForgetShort(u32),
    ForgetLong(u32),
    /// Keep the picture this many frame numbers back for long, in this place.
    KeepLong {
        back: u32,
        place: u32,
    },
    /// Only this many places for long, from now on.
    Places(u32),
    /// Forget them all, and count again from this picture.
    ForgetAll,
    /// Keep this picture for long, in this place.
    ThisLong(u32),
}

/// A reference's weight and offset, luma's then the two chroma's. A weight of
/// `1 << denominator` is 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weight {
    /// Whether luma's, and chroma's, were given.
    pub given: [bool; 2],
    pub weight: [i16; 3],
    pub offset: [i8; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Weights {
    pub log2_denominator_luma: u8,
    pub log2_denominator_chroma: u8,
    /// For each entry of the two lists.
    pub lists: [Vec<Weight>; 2],
}

/// A slice's header.
#[derive(Debug, Clone, PartialEq)]
pub struct SliceHeader {
    /// The macroblock it starts at; a pair of them in an MBAFF picture.
    pub first: u32,
    pub kind: Kind,
    pub pps_id: u8,
    pub colour_plane: u8,
    pub frame_num: u32,
    pub idr_id: u16,
    pub order_lsb: u32,
    /// The bottom field's order from the top's, or with [`Order::Cycle`] the picture's
    /// and the bottom field's from what's expected.
    pub order_delta: [i32; 2],
    /// Not its picture's first go: the same again, in case that was lost.
    pub redundant: bool,
    pub direct_spatial: bool,
    /// How many entries of each list it uses.
    pub refs: [u8; 2],
    pub moves: [Vec<Move>; 2],
    pub weights: Option<Weights>,
    /// `None` is the usual: the oldest goes when there's no more room. Always so in an
    /// IDR picture, but for `idr_long`.
    pub marking: Option<Vec<Marking>>,
    /// An IDR picture is kept for long, in place 0.
    pub idr_long: bool,
    pub cabac_init: u8,
    pub qp_delta: i8,
    /// 0 is deblocking, 1 none, 2 not across slices.
    pub deblocking_off: u8,
    pub alpha_offset_div2: i8,
    pub beta_offset_div2: i8,
    /// Where its data starts: bits from the start of its unit, emulation prevention
    /// bytes not counted.
    pub data: u32,
}

/// Entries of a list, and steps in changing it, at most.
const MAX_REFS: u32 = 32;

/// The header of slice `unit`. `sets` finds a picture parameter set, and its sequence's.
pub fn read<'a>(unit: &[u8], sets: impl Fn(u8) -> Option<(&'a Sps, &'a Pps)>) -> Result<SliceHeader, Error> {
    let header = nal::Header::of(unit)?;
    let b = &mut Bits::new(unit.get(1..).ok_or(Error::Short)?);
    let first = b.ue_max(1 << 22, "where a slice starts")?;
    let kind = match b.ue_max(9, "a kind of slice")? % 5 {
        0 => Kind::P,
        1 => Kind::B,
        2 => Kind::I,
        _ => return Err(Error::Unsupported("H.264's switching slices")),
    };
    if header.is_idr() && kind != Kind::I {
        return Err(Error::Bad("a start that refers to other pictures"));
    }
    let pps_id = b.ue_max(255, "a PPS's number")? as u8;
    let (sps, pps) = sets(pps_id).ok_or(Error::Bad("a slice whose parameters aren't there"))?;
    let colour_plane = if sps.separate_planes { b.u(2)? as u8 } else { 0 };
    let frame_num = b.u(sps.log2_max_frame_num.into())?;
    if !sps.frames_only && b.flag()? {
        return Err(Error::Unsupported("interlaced H.264 coded in fields"));
    }
    let blocks = u32::from(sps.width) * u32::from(sps.height) / if sps.mbaff { 2 } else { 1 };
    if first >= blocks {
        return Err(Error::Bad("where a slice starts"));
    }
    let idr_id = if header.is_idr() { b.ue_max(65535, "an IDR picture's number")? as u16 } else { 0 };
    let (mut order_lsb, mut order_delta) = (0, [0; 2]);
    let delta = |b: &mut Bits| b.se(i32::MIN + 1..=i32::MAX, "a picture's order");
    match sps.order {
        Order::Lsb { log2_max } => {
            order_lsb = b.u(log2_max.into())?;
            if pps.bottom_order {
                order_delta[0] = delta(b)?;
            }
        }
        Order::Cycle { always_zero: false, .. } => {
            order_delta[0] = delta(b)?;
            if pps.bottom_order {
                order_delta[1] = delta(b)?;
            }
        }
        _ => {}
    }
    let redundant = pps.redundant_pictures && b.ue_max(127, "a redundant picture's number")? != 0;

    let direct_spatial = kind == Kind::B && b.flag()?;
    let used = match kind {
        Kind::I => 0,
        Kind::P => 1,
        Kind::B => 2,
    };
    let mut refs = [0; 2];
    if used > 0 {
        let given = b.flag()?;
        for (n, usual) in refs.iter_mut().zip(pps.refs).take(used) {
            *n = if given { b.ue_max(31, "how many references")? as u8 + 1 } else { usual };
        }
    }
    let mut moves: [Vec<Move>; 2] = Default::default();
    for list in moves.iter_mut().take(used) {
        if b.flag()? {
            *list = read_moves(b)?;
        }
    }
    let weighted = match kind {
        Kind::P => pps.weighted_p,
        Kind::B => pps.weighted_b == 1,
        Kind::I => false,
    };
    let colour = sps.chroma_format != 0 && !sps.separate_planes;
    let weights = if weighted { Some(read_weights(b, refs, colour)?) } else { None };
    let (mut marking, mut idr_long) = (None, false);
    if header.is_idr() {
        // Whether pictures before are still to be shown: they always are here.
        b.skip(1)?;
        idr_long = b.flag()?;
    } else if header.reference && b.flag()? {
        marking = Some(read_marking(b)?);
    }

    let cabac_init = if pps.cabac && kind != Kind::I { b.ue_max(2, "how CABAC starts")? as u8 } else { 0 };
    let qp_delta = b.se(-87..=77, "a quantizer")? as i8;
    let (mut deblocking_off, mut alpha, mut beta) = (0, 0, 0);
    if pps.deblocking_control {
        deblocking_off = b.ue_max(2, "whether to deblock")? as u8;
        if deblocking_off != 1 {
            alpha = b.se(-6..=6, "how to deblock")? as i8;
            beta = b.se(-6..=6, "how to deblock")? as i8;
        }
    }
    Ok(SliceHeader {
        first,
        kind,
        pps_id,
        colour_plane,
        frame_num,
        idr_id,
        order_lsb,
        order_delta,
        redundant,
        direct_spatial,
        refs,
        moves,
        weights,
        marking,
        idr_long,
        cabac_init,
        qp_delta,
        deblocking_off,
        alpha_offset_div2: alpha,
        beta_offset_div2: beta,
        data: u32::try_from(8 + b.read()).map_err(|_| Error::Bad("a slice header's size"))?,
    })
}

fn read_moves(b: &mut Bits) -> Result<Vec<Move>, Error> {
    const WHAT: &str = "a change to a list of references";
    let mut out = Vec::new();
    loop {
        let kind = b.ue_max(3, WHAT)?;
        if kind == 3 {
            return Ok(out);
        }
        if out.len() == MAX_REFS as usize {
            return Err(Error::Bad(WHAT));
        }
        // A frame number has 16 bits at most.
        let n = b.ue_max(65535, WHAT)?;
        out.push(match kind {
            0 => Move::Short(-(n as i32) - 1),
            1 => Move::Short(n as i32 + 1),
            _ => Move::Long(n),
        });
    }
}

fn read_weights(b: &mut Bits, refs: [u8; 2], colour: bool) -> Result<Weights, Error> {
    let log2_denominator_luma = b.ue_max(7, "a weight's size")? as u8;
    let log2_denominator_chroma = if colour { b.ue_max(7, "a weight's size")? as u8 } else { 0 };
    let (luma, chroma) = (1 << log2_denominator_luma, 1 << log2_denominator_chroma);
    let mut lists: [Vec<Weight>; 2] = Default::default();
    for (list, n) in lists.iter_mut().zip(refs) {
        for _ in 0..n {
            let mut w = Weight { given: [false; 2], weight: [luma, chroma, chroma], offset: [0; 3] };
            for (part, planes) in [(0, 0..1), (1, 1..3)] {
                if part == 1 && !colour {
                    continue;
                }
                w.given[part] = b.flag()?;
                if w.given[part] {
                    for i in planes {
                        w.weight[i] = b.se(-128..=127, "a weight")? as i16;
                        w.offset[i] = b.se(-128..=127, "a weight's offset")? as i8;
                    }
                }
            }
            list.push(w);
        }
    }
    Ok(Weights { log2_denominator_luma, log2_denominator_chroma, lists })
}

fn read_marking(b: &mut Bits) -> Result<Vec<Marking>, Error> {
    const WHAT: &str = "which pictures to forget";
    let mut out = Vec::new();
    loop {
        let kind = b.ue_max(6, WHAT)?;
        if kind == 0 {
            return Ok(out);
        }
        // Each of 16 frames forgotten and another put in its place, and a few to spare.
        if out.len() == 2 * MAX_REFS as usize {
            return Err(Error::Bad(WHAT));
        }
        out.push(match kind {
            1 => Marking::ForgetShort(b.ue_max(65535, WHAT)? + 1),
            2 => Marking::ForgetLong(b.ue_max(15, WHAT)?),
            3 => Marking::KeepLong { back: b.ue_max(65535, WHAT)? + 1, place: b.ue_max(15, WHAT)? },
            4 => Marking::Places(b.ue_max(16, WHAT)?),
            5 => Marking::ForgetAll,
            _ => Marking::ThisLong(b.ue_max(15, WHAT)?),
        });
    }
}
