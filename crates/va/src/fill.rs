//! What differs from codec to codec: following the stream, and putting each picture in
//! libva's structures for it.

use std::ops::Range;

use crate::graphics::Buffers;
use crate::sys;

mod h264;
mod hevc;

/// What a decoder's set up for, from a stream's parameter sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// The whole picture as it's decoded, in pixels.
    pub width: u32,
    pub height: u32,
    /// What's to be shown of it: left, top, width and height.
    pub visible: (u32, u32, u32, u32),
    /// Pictures the stream keeps at once, at most.
    pub max_kept: u32,
    pub colour: Colour,
    /// 10-bit samples, not 8.
    pub ten: bool,
    /// `VAProfile`.
    pub profile: i32,
}

/// The colours a stream says it's in, by their codes in H.273.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colour {
    pub transfer: u8,
    pub matrix: u8,
    pub full_range: bool,
}

/// What an access unit came to.
pub struct Step<P> {
    /// The picture to decode, if there's one that can be.
    pub picture: Option<P>,
    /// Pictures whose turn it is to be shown, in order.
    pub show: Vec<u64>,
}

/// A stream in a codec the graphics may decode.
pub trait Codec: Sized {
    const NAME: &'static str;
    /// All there is to know of a picture to decode it.
    type Picture;

    fn new() -> Self;
    /// Take in a parameter set given apart from the pictures. Other units are ignored.
    fn parameters(&mut self, unit: &[u8]) -> Result<(), String>;
    /// What its parameters come to; or why the graphics can't decode it.
    fn shape(&self) -> Result<Shape, String>;
    /// Follow one access unit, whose NAL units are at `units` in `data`; `id` is a name for
    /// its picture.
    fn next(&mut self, data: &[u8], units: &[Range<usize>], id: u64) -> Result<Step<Self::Picture>, String>;
    /// Whether picture `id` is still to be referred to or shown.
    fn needs(&self, id: u64) -> bool;
    /// It's over: the pictures still to be shown, in order.
    fn finish(&mut self) -> Vec<u64>;
    /// Go on from somewhere else in it.
    fn restart(&mut self);

    /// What this picture's own parameters come to.
    fn shape_of(picture: &Self::Picture) -> Result<Shape, String>;
    /// How many pictures it refers to weren't there.
    fn missing(picture: &Self::Picture) -> usize;
    /// Tell the driver of `picture`, from `data`, to be decoded into `into`. `surface` says
    /// where an earlier picture is.
    fn tell(
        picture: &Self::Picture,
        data: &[u8],
        into: sys::Id,
        surface: &dyn Fn(u64) -> Option<sys::Id>,
        to: &mut Buffers,
    ) -> Result<(), String>;
}

/// The widest and highest picture asked of the graphics.
pub(crate) const LARGEST: u16 = 4096;

/// Why the graphics can't decode pictures like this, if they can't: 4:2:0, with samples of
/// one of `depths`.
fn unsupported(chroma: u8, depth: (u8, u8), size: (u16, u16), depths: &[u8]) -> Option<String> {
    let (width, height) = size;
    if chroma != 1 {
        Some("it isn't 4:2:0".into())
    } else if depth.0 != depth.1 || !depths.contains(&depth.0) {
        Some(format!("it's {}-bit ({} for colour)", depth.0, depth.1))
    } else if !(32..=LARGEST).contains(&width) || !(32..=LARGEST).contains(&height) {
        Some(format!("it's {width}x{height}"))
    } else {
        None
    }
}

/// Bits, from the lowest up: each a value and how many bits it takes.
fn bits(fields: &[(u32, u32)]) -> u32 {
    let mut at = 0;
    fields.iter().fold(0, |all, &(value, count)| {
        let out = all | (value & ((1 << count) - 1)) << at;
        at += count;
        out
    })
}

/// [`bits`] of one each.
fn flags(set: &[bool]) -> u32 {
    set.iter().enumerate().fold(0, |all, (i, &on)| all | u32::from(on) << i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_why_a_picture_cant_be_decoded() {
        let why =
            |chroma, depth, depths| unsupported(chroma, depth, (1920, 1080), depths).unwrap_or_default();
        assert_eq!((why(1, (8, 8), &[8]), why(1, (10, 10), &[8, 10])), Default::default());
        assert!(why(1, (10, 10), &[8]).contains("10-bit"));
        assert!(why(1, (12, 12), &[8, 10]).contains("12-bit"));
        assert!(why(1, (10, 8), &[8, 10]).contains("8 for colour"), "both have to be the same");
        assert!(why(2, (8, 8), &[8]).contains("4:2:0"));
        assert!(unsupported(1, (8, 8), (8192, 4320), &[8]).unwrap().contains("8192x4320"));
    }

    #[test]
    fn fields_are_packed_from_the_lowest_bit_up() {
        assert_eq!(bits(&[(1, 2), (0, 1), (1, 1), (0b1010, 4)]), 0b1010_1001);
        assert_eq!(bits(&[(7, 2), (1, 1)]), 0b111, "no more than its bits");
        assert_eq!(flags(&[true, false, false, true]), 0b1001);
    }
}
