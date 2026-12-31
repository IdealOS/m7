//! Hiding part of a picture: a box of it filled in, or blurred. It's done to the decoded
//! picture before that's coded again, so what was there isn't in the new video at all.
//!
//! A blur is coarse: each block of it becomes its average, and the blocks run into each
//! other. Still, it's made of what it hides; filled in, nothing's left.

use protocol::video::{Cover, CoverKind};

/// A picture in memory, NV12, its planes' rows `stride` bytes apart.
pub struct Picture<'a> {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub luma: &'a mut [u8],
    pub chroma: &'a mut [u8],
}

/// What a box is filled with: a dark grey.
const FILL: (u8, u8) = (0x20, 0x80);
/// A blur's blocks: this many to the picture's shorter side, and no smaller than this.
const BLOCKS: usize = 24;
const LEAST: usize = 16;

/// `cover` in whole pairs of pixels, out to any it touches: left, top, right and bottom.
fn pixels(cover: &Cover, width: usize, height: usize) -> (usize, usize, usize, usize) {
    let low = |at: f64, side: usize| ((at.clamp(0.0, 1.0) * side as f64).floor() as usize) & !1;
    let high = |at: f64, side: usize| {
        ((at.clamp(0.0, 1.0) * side as f64).ceil() as usize).next_multiple_of(2).min(side)
    };
    (
        low(cover.x, width),
        low(cover.y, height),
        high(cover.x + cover.w, width),
        high(cover.y + cover.h, height),
    )
}

/// Hide `cover` in `picture`.
pub fn hide(picture: &mut Picture, cover: &Cover) {
    let (x0, y0, x1, y1) = pixels(cover, picture.width, picture.height);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = picture.stride;
    match cover.kind {
        CoverKind::Fill => {
            for row in picture.luma.chunks_mut(stride).take(y1).skip(y0) {
                row[x0..x1].fill(FILL.0);
            }
            for row in picture.chroma.chunks_mut(stride).take(y1 / 2).skip(y0 / 2) {
                row[x0..x1].fill(FILL.1);
            }
        }
        CoverKind::Blur => {
            let block = (picture.width.min(picture.height) / BLOCKS).max(LEAST).next_multiple_of(2);
            blur(picture.luma, stride, 1, (x0, y0, x1, y1), block);
            blur(picture.chroma, stride, 2, (x0 / 2, y0 / 2, x1 / 2, y1 / 2), block / 2);
        }
    }
}

/// Blur a box of a plane of `each` samples a pixel, in the plane's own pixels.
fn blur(
    plane: &mut [u8],
    stride: usize,
    each: usize,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
    block: usize,
) {
    let (across, down) = ((x1 - x0).div_ceil(block), (y1 - y0).div_ceil(block));
    for c in 0..each {
        let mut means = vec![0f32; across * down];
        for (i, mean) in means.iter_mut().enumerate() {
            let (left, top) = (x0 + i % across * block, y0 + i / across * block);
            let (right, bottom) = ((left + block).min(x1), (top + block).min(y1));
            let rows = (top..bottom).map(|y| &plane[y * stride..]);
            let sum: u32 = rows.map(|r| (left..right).map(|x| u32::from(r[x * each + c])).sum::<u32>()).sum();
            *mean = sum as f32 / ((right - left) * (bottom - top)) as f32;
        }
        // Between the middles of blocks, some of each. Only the averages are read.
        let place = |at: usize, count: usize| {
            let at = ((at as f32 + 0.5) / block as f32 - 0.5).clamp(0.0, (count - 1) as f32);
            let first = at as usize;
            (first, (first + 1).min(count - 1), at - first as f32)
        };
        for y in y0..y1 {
            let (up, low, v) = place(y - y0, down);
            for x in x0..x1 {
                let (left, right, h) = place(x - x0, across);
                let row = |r: usize| means[r * across + left] * (1.0 - h) + means[r * across + right] * h;
                plane[y * stride + x * each + c] = (row(up) * (1.0 - v) + row(low) * v).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 64;
    const H: usize = 48;
    const STRIDE: usize = 80;

    fn cover(kind: CoverKind, x: f64, y: f64, w: f64, h: f64) -> Cover {
        Cover { from: 0, to: 1, x, y, w, h, kind }
    }

    /// Stripes a pixel wide, as different as they can be, with a box hidden.
    fn hidden(c: &Cover) -> (Vec<u8>, Vec<u8>) {
        let mut luma: Vec<u8> = (0..STRIDE * H).map(|i| if i % 2 == 0 { 0 } else { 200 }).collect();
        let mut chroma: Vec<u8> = (0..STRIDE * H / 2).map(|i| if i % 2 == 0 { 40 } else { 90 }).collect();
        let (l, c2) = (&mut luma, &mut chroma);
        hide(&mut Picture { width: W, height: H, stride: STRIDE, luma: l, chroma: c2 }, c);
        (luma, chroma)
    }

    #[test]
    fn a_box_is_filled_out_to_whole_pairs_and_no_further() {
        // From 16.6 to 32.6 across, and 12 to 24 down.
        let (luma, chroma) = hidden(&cover(CoverKind::Fill, 0.26, 0.25, 0.25, 0.25));
        for y in 0..H {
            for x in 0..STRIDE {
                let inside = (16..34).contains(&x) && (12..24).contains(&y);
                let was = if x % 2 == 0 { 0 } else { 200 };
                assert_eq!(luma[y * STRIDE + x], if inside { FILL.0 } else { was }, "{x}, {y}");
                let was = if x % 2 == 0 { 40 } else { 90 };
                assert_eq!(chroma[y / 2 * STRIDE + x], if inside { FILL.1 } else { was }, "{x}, {y}");
            }
        }
    }

    #[test]
    fn a_blur_leaves_only_averages_and_keeps_the_colours_apart() {
        let (luma, chroma) = hidden(&cover(CoverKind::Blur, 0.0, 0.0, 1.0, 0.5));
        assert!((0..W).all(|x| luma[STRIDE + x].abs_diff(100) <= 1), "the stripes are gone");
        assert!((0..W / 2).all(|x| chroma[2 * x] == 40 && chroma[2 * x + 1] == 90));
        assert_eq!(luma[30 * STRIDE + 1], 200, "under it is as it was");
    }

    #[test]
    fn a_box_off_the_picture_or_with_no_size_does_nothing_wrong() {
        let whole = hidden(&cover(CoverKind::Fill, -1.0, -1.0, 9.0, 9.0)).0;
        assert!((0..H).all(|y| whole[y * STRIDE..][..W].iter().all(|&b| b == FILL.0)));
        assert_eq!(whole[W + 1], 200, "the padding isn't touched");
        for c in [cover(CoverKind::Blur, 2.0, 0.0, 1.0, 1.0), cover(CoverKind::Fill, 0.5, 0.5, -0.2, 0.1)] {
            assert_eq!(hidden(&c).0[1], 200);
        }
        hidden(&cover(CoverKind::Blur, 0.99, 0.99, 0.5, 0.5));
    }
}
