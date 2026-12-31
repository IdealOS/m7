//! Sequence and picture parameter sets (7.3.2.1, 7.3.2.2, E.1).

use hevc::bits::Bits;

use crate::Error;

/// The most frames a decoder keeps, whatever the stream (A.3.1).
pub const MAX_DPB: usize = 16;

/// The order coefficients, and scaling lists, are sent in (6.5.6, 6.5.7): places in a
/// block's rows.
const ZIGZAG_4X4: [u8; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
const ZIGZAG_8X8: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7,
    14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39,
    46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The standard's own lists (tables 7-3 and 7-4), by rows: for blocks predicted from
/// their own picture, then from others.
const DEFAULT_4X4: [[u8; 16]; 2] = [
    [6, 13, 20, 28, 13, 20, 28, 32, 20, 28, 32, 37, 28, 32, 37, 42],
    [10, 14, 20, 24, 14, 20, 24, 27, 20, 24, 27, 30, 24, 27, 30, 34],
];
const DEFAULT_8X8: [[u8; 64]; 2] = [
    [
        6, 10, 13, 16, 18, 23, 25, 27, 10, 11, 16, 18, 23, 25, 27, 29, 13, 16, 18, 23, 25, 27, 29, 31, 16,
        18, 23, 25, 27, 29, 31, 33, 18, 23, 25, 27, 29, 31, 33, 36, 23, 25, 27, 29, 31, 33, 36, 38, 25, 27,
        29, 31, 33, 36, 38, 40, 27, 29, 31, 33, 36, 38, 40, 42,
    ],
    [
        9, 13, 15, 17, 19, 21, 22, 24, 13, 13, 17, 19, 21, 22, 24, 25, 15, 17, 19, 21, 22, 24, 25, 27, 17,
        19, 21, 22, 24, 25, 27, 28, 19, 21, 22, 24, 25, 27, 28, 30, 21, 22, 24, 25, 27, 28, 30, 32, 22, 24,
        25, 27, 28, 30, 32, 33, 24, 25, 27, 28, 30, 32, 33, 35,
    ],
];

/// How much each coefficient is scaled by, by rows. The 4x4 lists are for luma, Cb and Cr
/// predicted from their own picture, then from others; the 8x8 for luma from its own and
/// others, then Cb, then Cr (which only 4:4:4 video uses).
#[derive(Debug, Clone, PartialEq)]
pub struct Scaling {
    pub small: [[u8; 16]; 6],
    pub large: [[u8; 64]; 6],
}

impl Scaling {
    const FLAT: Scaling = Scaling { small: [[16; 16]; 6], large: [[16; 64]; 6] };
    const DEFAULT: Scaling = Scaling {
        small: [
            DEFAULT_4X4[0],
            DEFAULT_4X4[0],
            DEFAULT_4X4[0],
            DEFAULT_4X4[1],
            DEFAULT_4X4[1],
            DEFAULT_4X4[1],
        ],
        large: [
            DEFAULT_8X8[0],
            DEFAULT_8X8[1],
            DEFAULT_8X8[0],
            DEFAULT_8X8[1],
            DEFAULT_8X8[0],
            DEFAULT_8X8[1],
        ],
    };
}

/// A scaling list as a parameter set has it.
#[derive(Debug, Clone, PartialEq)]
enum List {
    /// As the list before of its kind, or for the first as the set below says.
    Fallback,
    Default,
    /// By rows; the first 16 for a 4x4 one.
    Given(Box<[u8; 64]>),
}

/// A parameter set's lists, those it doesn't mention falling back.
type Lists = Vec<List>;

fn lists(b: &mut Bits, count: usize) -> Result<Lists, Error> {
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        out.push(if b.flag()? { list(b, i < 6)? } else { List::Fallback });
    }
    Ok(out)
}

/// 7.3.2.1.1.1.
fn list(b: &mut Bits, small: bool) -> Result<List, Error> {
    let order: &[u8] = if small { &ZIGZAG_4X4 } else { &ZIGZAG_8X8 };
    let mut out = Box::new([0; 64]);
    let (mut last, mut next) = (8, 8);
    for (i, &at) in order.iter().enumerate() {
        if next != 0 {
            next = (last + b.se(-128..=127, "a scaling list")? + 256) % 256;
            if i == 0 && next == 0 {
                return Ok(List::Default);
            }
        }
        last = if next == 0 { last } else { next };
        out[usize::from(at)] = last as u8;
    }
    Ok(List::Given(out))
}

/// `lists` made whole, the first of each kind falling back to `below`'s (table 7-2).
fn resolve(lists: &Lists, below: &Scaling) -> Scaling {
    let mut out = below.clone();
    for i in 0..12 {
        let list = lists.get(i).unwrap_or(&List::Fallback);
        if i < 6 {
            out.small[i] = match list {
                List::Fallback if i % 3 == 0 => below.small[i],
                List::Fallback => out.small[i - 1],
                List::Default => Scaling::DEFAULT.small[i],
                List::Given(l) => l[..16].try_into().expect("16 of 64"),
            };
        } else {
            let i = i - 6;
            out.large[i] = match list {
                List::Fallback if i < 2 => below.large[i],
                List::Fallback => out.large[i - 2],
                List::Default => Scaling::DEFAULT.large[i],
                List::Given(l) => **l,
            };
        }
    }
    out
}

/// The colours a stream says its values are in, by H.273's codes: 2 is "not said".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    pub full_range: bool,
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
}

impl Default for Colour {
    fn default() -> Colour {
        Colour { full_range: false, primaries: 2, transfer: 2, matrix: 2 }
    }
}

/// What a sequence says about itself beyond what decoding it takes (E.1), as far as
/// anything here uses it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vui {
    pub colour: Colour,
    /// The most pictures decoded before one and shown after it, and the most frames a
    /// decoder has to keep.
    pub reorder_and_kept: Option<(u8, u8)>,
}

/// How a picture's place in display order is told (8.2.1).
#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    /// Its low bits, this many, in each slice.
    Lsb { log2_max: u8 },
    /// A cycle of steps, and each picture's difference from it.
    Cycle { always_zero: bool, non_reference: i32, top_to_bottom: i32, steps: Vec<i32> },
    /// Pictures are shown in the order they're decoded in.
    Decoding,
}

/// A sequence parameter set.
#[derive(Debug, Clone, PartialEq)]
pub struct Sps {
    pub id: u8,
    pub profile: u8,
    /// `constraint_set0_flag` the highest bit.
    pub constraints: u8,
    pub level: u8,
    /// 0 is no colour, 1 to 3 are 4:2:0, 4:2:2 and 4:4:4.
    pub chroma_format: u8,
    pub separate_planes: bool,
    pub depth_luma: u8,
    pub depth_chroma: u8,
    pub lossless: bool,
    scaling: Option<Lists>,
    pub log2_max_frame_num: u8,
    pub order: Order,
    /// The most frames it refers to.
    pub max_refs: u8,
    pub gaps_allowed: bool,
    /// The coded size in macroblocks, 16 pixels on a side.
    pub width: u16,
    pub height: u16,
    /// Every picture is a frame. If not, some may be coded as fields, or with `mbaff`
    /// have their blocks' lines mixed.
    pub frames_only: bool,
    pub mbaff: bool,
    pub direct_8x8: bool,
    /// What isn't to be shown, in pixels: from the left, right, top and bottom.
    pub crop: [u16; 4],
    pub vui: Vui,
}

impl Sps {
    pub fn read(unit: &[u8]) -> Result<Sps, Error> {
        let b = &mut Bits::new(unit.get(1..).ok_or(Error::Short)?);
        let (profile, constraints, level) = (b.u(8)? as u8, b.u(8)? as u8, b.u(8)? as u8);
        let id = b.ue_max(31, "an SPS's number")? as u8;
        let (mut chroma_format, mut separate_planes, mut lossless) = (1, false, false);
        let (mut depth_luma, mut depth_chroma, mut scaling) = (8, 8, None);
        if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
            chroma_format = b.ue_max(3, "a chroma format")? as u8;
            separate_planes = chroma_format == 3 && b.flag()?;
            depth_luma = 8 + b.ue_max(6, "a bit depth")? as u8;
            depth_chroma = 8 + b.ue_max(6, "a bit depth")? as u8;
            lossless = b.flag()?;
            if b.flag()? {
                scaling = Some(lists(b, if chroma_format == 3 { 12 } else { 8 })?);
            }
        }
        let log2_max_frame_num = 4 + b.ue_max(12, "a frame number's size")? as u8;
        let order = match b.ue_max(2, "a kind of picture order")? {
            0 => Order::Lsb { log2_max: 4 + b.ue_max(12, "a picture order's size")? as u8 },
            1 => {
                let step = |b: &mut Bits| b.se(i32::MIN + 1..=i32::MAX, "a picture order's step");
                let (always_zero, non_reference, top_to_bottom) = (b.flag()?, step(b)?, step(b)?);
                let count = b.ue_max(255, "a picture order's cycle")?;
                let steps = (0..count).map(|_| step(b)).collect::<Result<_, _>>()?;
                Order::Cycle { always_zero, non_reference, top_to_bottom, steps }
            }
            _ => Order::Decoding,
        };
        let max_refs = b.ue_max(MAX_DPB as u32, "how many frames are referred to")? as u8;
        let gaps_allowed = b.flag()?;
        // Up to 16,384 pixels on a side, twice the most any level has.
        let width = 1 + b.ue_max(1023, "a width")? as u16;
        let units = 1 + b.ue_max(1023, "a height")? as u16;
        let frames_only = b.flag()?;
        let mbaff = !frames_only && b.flag()?;
        let height = units * if frames_only { 1 } else { 2 };
        let direct_8x8 = b.flag()?;
        let mut crop = [0; 4];
        if b.flag()? {
            // In chroma samples, and in rows of a field if there may be fields (7-19 on).
            let across = if matches!(chroma_format, 1 | 2) && !separate_planes { 2 } else { 1 };
            let down = if chroma_format == 1 { 2 } else { 1 } * if frames_only { 1 } else { 2 };
            for (i, c) in crop.iter_mut().enumerate() {
                *c = b.ue_max(16383, "a crop")? * if i < 2 { across } else { down };
            }
            if crop[0] + crop[1] >= u32::from(width) * 16 || crop[2] + crop[3] >= u32::from(height) * 16 {
                return Err(Error::Bad("a picture with nothing of it shown"));
            }
        }
        // Some files' are cut short. Nothing in it is needed to decode.
        let vui = if b.flag()? { vui(b).unwrap_or_default() } else { Vui::default() };
        Ok(Sps {
            id,
            profile,
            constraints,
            level,
            chroma_format,
            separate_planes,
            depth_luma,
            depth_chroma,
            lossless,
            scaling,
            log2_max_frame_num,
            order,
            max_refs,
            gaps_allowed,
            width,
            height,
            frames_only,
            mbaff,
            direct_8x8,
            crop: crop.map(|c| c as u16),
            vui,
        })
    }

    /// What's to be shown, in pixels: left, top, width and height.
    pub fn visible(&self) -> (u16, u16, u16, u16) {
        let [left, right, top, bottom] = self.crop;
        (left, top, self.width * 16 - left - right, self.height * 16 - top - bottom)
    }

    /// The most frames a decoder has to keep to refer to or show later, the one it's
    /// decoding not counted.
    pub fn max_kept(&self) -> usize {
        let level = self.level_kept();
        let said = match self.vui.reorder_and_kept {
            Some((_, kept)) => usize::from(kept),
            None if self.intra_only() => 0,
            None => level,
        };
        // At least what it refers to, whatever it says.
        said.min(MAX_DPB).max(self.max_refs.into()).max(1)
    }

    /// The most pictures decoded before one and shown after it.
    pub fn max_reorder(&self) -> usize {
        match (self.vui.reorder_and_kept, &self.order) {
            (_, Order::Decoding) => 0,
            (Some((reorder, _)), _) => reorder.into(),
            (None, _) if self.intra_only() => 0,
            (None, _) => self.max_kept(),
        }
    }

    /// A profile in which no picture refers to another (E.2.1).
    fn intra_only(&self) -> bool {
        self.constraints & 0x10 != 0 && matches!(self.profile, 44 | 86 | 100 | 110 | 122 | 244)
    }

    /// MaxDpbFrames: what the level leaves room for (table A-1).
    fn level_kept(&self) -> usize {
        let blocks = match self.level {
            // 1b, in the profiles that have no number for it.
            11 if self.constraints & 0x10 != 0 && matches!(self.profile, 66 | 77 | 88) => 396,
            0..=10 => 396,
            11 => 900,
            12..=20 => 2_376,
            21 => 4_752,
            22..=30 => 8_100,
            31 => 18_000,
            32 => 20_480,
            33..=41 => 32_768,
            42 => 34_816,
            43..=50 => 110_400,
            51..=52 => 184_320,
            _ => 696_320,
        };
        (blocks / (usize::from(self.width) * usize::from(self.height))).min(MAX_DPB)
    }
}

fn vui(b: &mut Bits) -> Result<Vui, Error> {
    let mut out = Vui::default();
    if b.flag()? && b.u(8)? == 255 {
        b.skip(32)?;
    }
    if b.flag()? {
        b.skip(1)?;
    }
    if b.flag()? {
        b.skip(3)?;
        out.colour.full_range = b.flag()?;
        if b.flag()? {
            let c = &mut out.colour;
            (c.primaries, c.transfer, c.matrix) = (b.u(8)? as u8, b.u(8)? as u8, b.u(8)? as u8);
        }
    }
    if b.flag()? {
        b.ue()?;
        b.ue()?;
    }
    if b.flag()? {
        b.skip(65)?;
    }
    let hrd = [buffering(b)?, buffering(b)?];
    if hrd != [false; 2] {
        b.skip(1)?;
    }
    b.skip(1)?;
    if b.flag()? {
        b.skip(1)?;
        for _ in 0..4 {
            b.ue()?;
        }
        let reorder = b.ue_max(16, "how far pictures are reordered")? as u8;
        let kept = b.ue_max(16, "how many frames are kept")? as u8;
        if reorder <= kept {
            out.reorder_and_kept = Some((reorder, kept));
        }
    }
    Ok(out)
}

/// Whether there are buffering details, passed over (E.1.2).
fn buffering(b: &mut Bits) -> Result<bool, Error> {
    let there = b.flag()?;
    if there {
        let count = 1 + b.ue_max(31, "how many buffers")?;
        b.skip(8)?;
        for _ in 0..count {
            b.ue()?;
            b.ue()?;
            b.skip(1)?;
        }
        b.skip(20)?;
    }
    Ok(there)
}

/// A picture parameter set.
#[derive(Debug, Clone, PartialEq)]
pub struct Pps {
    pub id: u8,
    pub sps_id: u8,
    pub cabac: bool,
    /// Slices tell their bottom field's order too.
    pub bottom_order: bool,
    /// Entries of each list, where a slice doesn't say.
    pub refs: [u8; 2],
    pub weighted_p: bool,
    /// 0 is no weights in B slices, 1 given ones, 2 ones worked out from the order.
    pub weighted_b: u8,
    pub qp: i8,
    pub qs: i8,
    /// Cb's and Cr's.
    pub chroma_qp_offset: [i8; 2],
    pub deblocking_control: bool,
    pub constrained_intra: bool,
    pub redundant_pictures: bool,
    pub transform_8x8: bool,
    scaling: Option<Lists>,
}

impl Pps {
    /// `sps` finds a sequence parameter set, which says how some of this one is read.
    pub fn read<'a>(unit: &[u8], sps: impl Fn(u8) -> Option<&'a Sps>) -> Result<Pps, Error> {
        // What's after the usual end is only there if there's more than the closing 1.
        let end = unit.iter().rposition(|&b| b != 0).ok_or(Error::Short)?;
        let whole = 8 * end + 7 - unit[end].trailing_zeros() as usize;
        let stuffed = unit[..end].windows(3).filter(|w| *w == [0, 0, 3]).count();
        let b = &mut Bits::new(unit.get(1..).ok_or(Error::Short)?);
        let id = b.ue_max(255, "a PPS's number")? as u8;
        let sps_id = b.ue_max(31, "an SPS's number")? as u8;
        let sps = sps(sps_id).ok_or(Error::Bad("a PPS whose SPS isn't there"))?;
        let (cabac, bottom_order) = (b.flag()?, b.flag()?);
        if b.ue()? != 0 {
            return Err(Error::Unsupported("H.264 with slice groups"));
        }
        let refs = [(); 2].map(|_| b.ue_max(31, "how many references").map(|n| n as u8 + 1));
        let refs = [refs[0]?, refs[1]?];
        let (weighted_p, weighted_b) = (b.flag()?, b.u(2)? as u8);
        if weighted_b == 3 {
            return Err(Error::Bad("a kind of weighting"));
        }
        let lowest = -26 - 6 * (i32::from(sps.depth_luma) - 8);
        let qp = b.se(lowest..=25, "a quantizer")? as i8;
        let qs = b.se(-26..=25, "a quantizer")? as i8;
        let cb = b.se(-12..=12, "a chroma quantizer")? as i8;
        let (deblocking_control, constrained_intra, redundant_pictures) = (b.flag()?, b.flag()?, b.flag()?);
        let (mut transform_8x8, mut scaling, mut cr) = (false, None, cb);
        if (b.read() as usize) + 8 + 8 * stuffed < whole {
            transform_8x8 = b.flag()?;
            if b.flag()? {
                let large = match (transform_8x8, sps.chroma_format) {
                    (false, _) => 0,
                    (true, 3) => 6,
                    (true, _) => 2,
                };
                scaling = Some(lists(b, 6 + large)?);
            }
            cr = b.se(-12..=12, "a chroma quantizer")? as i8;
        }
        Ok(Pps {
            id,
            sps_id,
            cabac,
            bottom_order,
            refs,
            weighted_p,
            weighted_b,
            qp,
            qs,
            chroma_qp_offset: [cb, cr],
            deblocking_control,
            constrained_intra,
            redundant_pictures,
            transform_8x8,
            scaling,
        })
    }

    /// Whether it's the same as `other` but for its number.
    pub fn same(&self, other: &Pps) -> bool {
        Pps { id: other.id, ..self.clone() } == *other
    }

    /// The scaling lists of a picture with this set and `sps`.
    pub fn scaling(&self, sps: &Sps) -> Scaling {
        let sequence = sps.scaling.as_ref().map(|l| resolve(l, &Scaling::DEFAULT));
        match &self.scaling {
            Some(l) => resolve(l, sequence.as_ref().unwrap_or(&Scaling::DEFAULT)),
            None => sequence.unwrap_or(Scaling::FLAT),
        }
    }
}
