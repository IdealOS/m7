//! Laying a see-through picture (a caption, drawn by the app) over a film's: a PNG, pixel
//! for pixel, blended into the decoded picture before that's coded again.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io::Cursor;
use std::ops::Range;

use protocol::surface::{Colour, Matrix};
use protocol::video::{Card, Cover, Overlay};

use crate::cover::{self, Picture};

/// The most pixels in one: a 4K picture's.
const MOST_PIXELS: u64 = 3840 * 2160;

/// One ready to lay: in the film's colours, each already times its opacity.
pub struct Laid {
    width: usize,
    height: usize,
    /// Brightness and opacity, a pair for each pixel.
    luma: Vec<[u8; 2]>,
    /// The same as it was read, to work out the colour of pairs of pixels from.
    rgba: Vec<[u8; 4]>,
    colour: Colour,
}

/// All that's drawn on a film: covers, and pictures over them with their PNGs' bytes. And the
/// cards that go between its parts, with theirs.
#[derive(Default)]
pub struct Drawn {
    pub covers: Vec<Cover>,
    pub overlays: Vec<(Overlay, Vec<u8>)>,
    pub cards: Vec<(Card, Vec<u8>)>,
    pub fades: Vec<Fade>,
}

/// Some of a film's frames that go from or to black: `from` up to `to`, `dark` being the one
/// that's all black, at either end, and `over` how many frames it's away from that by the other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    pub from: u32,
    pub to: u32,
    pub dark: u32,
    pub over: u32,
}

impl Fade {
    /// How much of a picture's left, that's there for `frames`.
    fn level(&self, frames: &Range<u32>) -> f32 {
        // One that stands for others after it may be there for the last of them.
        let at =
            if self.dark == self.from { frames.start } else { frames.end.saturating_sub(1).min(self.dark) };
        at.abs_diff(self.dark) as f32 / self.over.max(1) as f32
    }
}

/// Leave `level` of a picture, from 0 for black to 1.
pub fn darken(picture: &mut Picture, level: f32, full_range: bool) {
    let table = |black: f32| -> [u8; 256] {
        std::array::from_fn(|v| {
            (black + (v as f32 - black) * level.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8
        })
    };
    let (luma, chroma) = (table(if full_range { 0.0 } else { 16.0 }), table(128.0));
    let (width, height) = (picture.width, picture.height);
    for row in picture.luma.chunks_mut(picture.stride).take(height) {
        row[..width].iter_mut().for_each(|v| *v = luma[usize::from(*v)]);
    }
    for row in picture.chroma.chunks_mut(picture.stride).take(height / 2) {
        row[..width].iter_mut().for_each(|v| *v = chroma[usize::from(*v)]);
    }
}

impl Drawn {
    /// Whether there's nothing on the film's own pictures.
    pub fn is_empty(&self) -> bool {
        self.covers.is_empty() && self.overlays.is_empty() && self.fades.is_empty()
    }

    /// Whether there's something on a picture that's there for `frames`.
    pub fn on(&self, frames: &Range<u32>) -> bool {
        self.covers.iter().any(|c| meet(frames, c.from, c.to))
            || self.overlays.iter().any(|(o, _)| meet(frames, o.from, o.to))
            || self.fades.iter().any(|f| meet(frames, f.from, f.to))
    }
}

/// Whether any of `frames` is from `from` up to `to`.
fn meet(frames: &Range<u32>, from: u32, to: u32) -> bool {
    frames.start < to && from < frames.end
}

/// Draws them on one picture after another. Only the pictures on the last one are kept
/// decoded: there can be hundreds in a film.
pub struct Pen<'a> {
    drawn: &'a Drawn,
    /// How the film's values stand for colours.
    colour: Colour,
    ready: HashMap<usize, Laid>,
}

impl<'a> Pen<'a> {
    pub fn new(drawn: &'a Drawn, colour: Colour) -> Self {
        Self { drawn, colour, ready: HashMap::new() }
    }

    /// On the one that's there for `frames`.
    pub fn draw(&mut self, frames: &Range<u32>, picture: &mut Picture) -> Result<(), String> {
        for c in self.drawn.covers.iter().filter(|c| meet(frames, c.from, c.to)) {
            cover::hide(picture, c);
        }
        let overlays = &self.drawn.overlays;
        self.ready.retain(|&i, _| meet(frames, overlays[i].0.from, overlays[i].0.to));
        for (i, (o, png)) in overlays.iter().enumerate() {
            if !meet(frames, o.from, o.to) {
                continue;
            }
            let laid = match self.ready.entry(i) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => e.insert(Laid::read(png, self.colour)?),
            };
            let place = |at: f64, side: usize| (at.clamp(0.0, 1.0) * side as f64).round() as usize;
            let (x, y) = (place(o.x, picture.width), place(o.y, picture.height));
            laid.over(picture, x, y);
        }
        for f in self.drawn.fades.iter().filter(|f| meet(frames, f.from, f.to)) {
            darken(picture, f.level(frames), self.colour.full_range);
        }
        Ok(())
    }
}

/// `v` of 255 parts.
fn part(v: u32, of: u32) -> u32 {
    (v * of + 127) / 255
}

/// How much of brightness red and blue are, by a matrix; green is the rest.
fn weights(m: Matrix) -> (f32, f32) {
    match m {
        Matrix::Bt709 => (0.2126, 0.0722),
        Matrix::Bt601 => (0.299, 0.114),
    }
}

/// A colour's brightness, from 0 to 255, and as a film in `colour` has it.
fn luma([r, g, b]: [f32; 3], colour: Colour) -> (f32, f32) {
    let (red, blue) = weights(colour.matrix);
    let y = red * r + (1.0 - red - blue) * g + blue * b;
    (y, if colour.full_range { y } else { 16.0 + y * 219.0 / 255.0 })
}

/// The two values of its colour.
fn chroma(rgb @ [r, _, b]: [f32; 3], colour: Colour) -> [f32; 2] {
    let ((red, blue), (y, _)) = (weights(colour.matrix), luma(rgb, colour));
    let scale = if colour.full_range { 1.0 } else { 224.0 / 255.0 };
    let value = |v: f32, weight: f32| (128.0 + (v - y) / (2.0 * (1.0 - weight)) * scale).clamp(0.0, 255.0);
    [value(b, blue), value(r, red)]
}

/// A card: the PNG in the middle of a black picture, `width` x `height`, for a film in
/// `colour`. NV12, its rows `width` bytes, the chroma after the luma.
pub fn card(png: &[u8], width: usize, height: usize, colour: Colour) -> Result<Vec<u8>, String> {
    let laid = Laid::read(png, colour)?;
    let mut data = vec![if colour.full_range { 0 } else { 16 }; width * height];
    data.resize(width * height * 3 / 2, 128);
    let (luma, chroma) = data.split_at_mut(width * height);
    let middle = |side: usize, own: usize| side.saturating_sub(own) / 2;
    let (x, y) = (middle(width, laid.width), middle(height, laid.height));
    laid.over(&mut Picture { width, height, stride: width, luma, chroma }, x, y);
    Ok(data)
}

impl Laid {
    /// Read a PNG, to lay over a film in `colour`.
    pub fn read(bytes: &[u8], colour: Colour) -> Result<Self, String> {
        let limits = png::Limits { bytes: MOST_PIXELS as usize * 4 };
        let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
        decoder
            .set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
        let mut reader = decoder.read_info().map_err(|e| format!("not a PNG: {e}"))?;
        let (width, height) = (reader.info().width, reader.info().height);
        if u64::from(width) * u64::from(height) > MOST_PIXELS {
            return Err(format!("too big to lay over a film ({width} x {height})"));
        }
        let mut buf = vec![0; reader.output_buffer_size().ok_or("a PNG too big to decode")?];
        let frame = reader.next_frame(&mut buf).map_err(|e| format!("decoding it: {e}"))?;
        buf.truncate(frame.buffer_size());
        let rgba: Vec<[u8; 4]> = match frame.color_type {
            png::ColorType::Rgba => buf.as_chunks().0.to_vec(),
            png::ColorType::GrayscaleAlpha => {
                buf.as_chunks::<2>().0.iter().map(|&[v, a]| [v, v, v, a]).collect()
            }
            other => return Err(format!("a PNG of {other:?}")),
        };
        let luma = rgba
            .iter()
            .map(|&[r, g, b, a]| {
                let y = luma([r, g, b].map(f32::from), colour).1.round() as u32;
                [part(y, u32::from(a)) as u8, a]
            })
            .collect();
        Ok(Self { width: width as usize, height: height as usize, luma, rgba, colour })
    }

    /// Lay it over `picture`, its top left at `x`, `y`; what's past the edges is left out.
    /// That corner goes to an even pixel, as colour is kept for pairs of them.
    pub fn over(&self, picture: &mut Picture, x: usize, y: usize) {
        let (x, y) = (x & !1, y & !1);
        let width = self.width.min(picture.width.saturating_sub(x));
        let height = self.height.min(picture.height.saturating_sub(y));
        if width == 0 || height == 0 {
            return;
        }
        for (row, own) in
            picture.luma.chunks_mut(picture.stride).skip(y).zip(self.luma.chunks(self.width)).take(height)
        {
            for (to, &[v, a]) in row[x..x + width].iter_mut().zip(own) {
                *to = (u32::from(v) + part(u32::from(*to), 255 - u32::from(a))).min(255) as u8;
            }
        }
        let rows = picture.chroma.chunks_mut(picture.stride).skip(y / 2).take(height.div_ceil(2));
        for (j, row) in rows.enumerate() {
            for i in 0..width.div_ceil(2) {
                // Of the four pixels, each counts for as much as it's opaque.
                let (mut sum, mut opacity) = ([0f32; 3], 0f32);
                for (px, py) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (px, py) = (2 * i + px, 2 * j + py);
                    if px < width && py < height {
                        let [r, g, b, a] = self.rgba[py * self.width + px].map(f32::from);
                        for (s, v) in sum.iter_mut().zip([r, g, b]) {
                            *s += v * a;
                        }
                        opacity += a;
                    }
                }
                if opacity == 0.0 {
                    continue;
                }
                let colour = chroma(sum.map(|s| s / opacity), self.colour);
                let much = opacity / (4.0 * 255.0);
                for (to, own) in row[x + 2 * i..].iter_mut().zip(colour) {
                    *to = (own * much + f32::from(*to) * (1.0 - much)).round() as u8;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A PNG of `pixels`, `width` to a row.
    pub fn png(width: usize, pixels: &[[u8; 4]]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, width as u32, (pixels.len() / width) as u32);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(pixels.as_flattened()).unwrap();
        out
    }

    const W: usize = 16;
    const H: usize = 8;
    const STRIDE: usize = 20;

    /// A grey picture with `laid` over it at `x`, `y`.
    fn over(laid: &Laid, x: usize, y: usize) -> (Vec<u8>, Vec<u8>) {
        let (mut luma, mut chroma) = (vec![100; STRIDE * H], vec![128; STRIDE * H / 2]);
        let picture =
            &mut Picture { width: W, height: H, stride: STRIDE, luma: &mut luma, chroma: &mut chroma };
        laid.over(picture, x, y);
        (luma, chroma)
    }

    #[test]
    fn its_blended_by_how_opaque_it_is() {
        let [white, clear, half] = [[255; 4], [255, 255, 255, 0], [255, 255, 255, 128]];
        let laid =
            Laid::read(&png(4, &[white, clear, half, half, white, clear, half, half]), Colour::default())
                .unwrap();
        let (luma, chroma) = over(&laid, 4, 2);
        assert_eq!(luma[2 * STRIDE + 3..][..6], [100, 235, 100, 168, 168, 100]);
        assert!(chroma.iter().all(|&c| c == 128), "white, black and grey have no colour");
    }

    #[test]
    fn a_colour_is_the_films_and_what_shows_through_doesnt_darken_it() {
        let [red, clear] = [[255, 0, 0, 255], [0, 0, 0, 0]];
        let (luma, chroma) = over(&Laid::read(&png(2, &[red; 4]), Colour::default()).unwrap(), 0, 0);
        assert_eq!((luma[0], chroma[0], chroma[1]), (63, 102, 240), "BT.709's red");
        // Half the pair's pixels: half the colour, not that of a red mixed with black.
        let (_, chroma) =
            over(&Laid::read(&png(2, &[red, clear, red, clear]), Colour::default()).unwrap(), 0, 0);
        assert_eq!((chroma[0], chroma[1]), (115, 184));
        // As the Pi's own screen recordings are.
        let pi = Colour { matrix: Matrix::Bt601, full_range: true };
        let (luma, chroma) = over(&Laid::read(&png(2, &[red; 4]), pi).unwrap(), 0, 0);
        assert_eq!((luma[0], chroma[0], chroma[1]), (76, 85, 255), "full-range BT.601's red");
    }

    #[test]
    fn whats_past_the_edges_is_left_out() {
        let laid = Laid::read(&png(5, &[[255; 4]; 25]), Colour::default()).unwrap();
        let (luma, _) = over(&laid, 13, 5);
        let white = |x: usize, y: usize| luma[y * STRIDE + x] == 235;
        assert!((0..H).all(|y| (0..STRIDE).all(|x| white(x, y) == ((12..16).contains(&x) && y >= 4))));
        assert!(over(&laid, 99, 99).0.iter().all(|&v| v == 100));
        assert!(Laid::read(b"not one", Colour::default()).is_err());
    }

    #[test]
    fn a_fade_starts_or_ends_at_black() {
        let levels = |f: Fade| (f.from..f.to).map(|i| f.level(&(i..i + 1))).collect::<Vec<_>>();
        assert_eq!(levels(Fade { from: 10, to: 14, dark: 10, over: 4 }), [0.0, 0.25, 0.5, 0.75]);
        assert_eq!(levels(Fade { from: 10, to: 14, dark: 13, over: 4 }), [0.75, 0.5, 0.25, 0.0]);
        // A picture that's there for two frames, the last of them black.
        assert_eq!(Fade { from: 10, to: 14, dark: 13, over: 4 }.level(&(12..14)), 0.0);

        let (mut luma, mut chroma) = ([235, 16, 126, 99], [128, 228]);
        let mut p = Picture { width: 2, height: 2, stride: 2, luma: &mut luma, chroma: &mut chroma };
        darken(&mut p, 0.5, false);
        assert_eq!((luma, chroma), ([126, 16, 71, 58], [128, 178]));
    }

    #[test]
    fn a_card_is_black_round_a_smaller_picture() {
        let colour = Colour { matrix: Matrix::Bt709, full_range: false };
        let data = card(&png(2, &[[255; 4]; 4]), 6, 4, colour).unwrap();
        let (luma, chroma) = data.split_at(24);
        let lit: Vec<usize> = (0..24).filter(|&i| luma[i] != 16).collect();
        assert_eq!(lit, [2, 3, 8, 9], "the corner goes to an even pixel");
        assert!(lit.iter().all(|&i| luma[i] == 235) && chroma.iter().all(|&c| c == 128));
    }
}
