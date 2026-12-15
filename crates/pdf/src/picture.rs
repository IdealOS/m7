//! A JPEG or PNG to print, as a document of one page.
//!
//! The page is far bigger than any paper, in the picture's shape: printing shrinks a
//! page that's too big to fit inside the margins, so a picture fills its sheet. It's
//! drawn straight onto the sheet, a row at a time, as a sheet held whole and a big
//! photo together take more memory than a worker may have.

use std::io::Cursor;

/// The page's longer side, in points.
const SIDE: f32 = 14_400.0;
/// The most pixels kept. A bigger JPEG is halved while it's decoded until it fits;
/// this is still 400 dots an inch on Letter paper.
const MAX_PIXELS: u64 = 4096 * 4096;
/// The most pixels a JPEG may have: as many as a photo of 8192 × 12288.
const MAX_JPEG_PIXELS: u64 = 96 * 1024 * 1024;

/// The longest side it's drawn at: as for a page.
const MOST_SIDE: u32 = u16::MAX as u32;

/// Whether `bytes` begin as a picture [`Picture::read`] takes.
pub fn is_picture(bytes: &[u8]) -> bool {
    is_jpeg(bytes) || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8, 0xff])
}

/// How big the picture in `bytes` is the right way up, in its own pixels, from its
/// header alone.
pub fn size(bytes: &[u8]) -> Option<(u32, u32)> {
    if is_jpeg(bytes) {
        let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
        decoder.read_info().ok()?;
        let info = decoder.info()?;
        let (w, h) = (info.width.into(), info.height.into());
        let sideways = decoder.exif_data().is_some_and(|e| orientation(e) >= 5);
        return Some(if sideways { (h, w) } else { (w, h) });
    }
    let reader = png::Decoder::new(Cursor::new(bytes)).read_info().ok()?;
    Some((reader.info().width, reader.info().height))
}

/// A picture read from a file: RGB as it's stored, and the EXIF orientation to show
/// it by.
pub struct Picture {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
    orientation: u16,
}

impl Picture {
    pub fn read(bytes: &[u8]) -> Result<Picture, String> {
        let p = if is_jpeg(bytes) { jpeg(bytes)? } else { png(bytes)? };
        if p.width == 0 || p.height == 0 || p.rgb.len() as u64 != u64::from(p.width) * u64::from(p.height) * 3
        {
            return Err("the picture is empty or cut short".into());
        }
        Ok(p)
    }

    /// Its size the right way up, in its own pixels.
    fn shown(&self) -> (u32, u32) {
        if self.orientation >= 5 { (self.height, self.width) } else { (self.width, self.height) }
    }

    /// The size of its page, in points.
    pub fn page_size(&self) -> (f32, f32) {
        let (w, h) = self.shown();
        let scale = SIDE / w.max(h) as f32;
        ((w as f32 * scale).max(1.0), (h as f32 * scale).max(1.0))
    }

    /// Fitted to a box `w` by `h`, whole and in shape. None if the box is empty.
    pub(crate) fn fitted(&self, w: u32, h: u32) -> Option<Fitted<'_>> {
        if w == 0 || h == 0 || w > MOST_SIDE || h > MOST_SIDE {
            return None;
        }
        let (pw, ph) = self.shown();
        let scale = (w as f32 / pw as f32).min(h as f32 / ph as f32);
        let side = |side: u32, most: u32| ((side as f32 * scale).round() as u32).clamp(1, most);
        Some(self.stretched(side(pw, w), side(ph, h)))
    }

    /// Made `w` by `h`, whatever its shape; neither is 0.
    fn stretched(&self, w: u32, h: u32) -> Fitted<'_> {
        let (pw, ph) = self.shown();
        let step = |of: u32, over: u32| (u64::from(of) << 16) / u64::from(over);
        Fitted { picture: self, w, h, step: (step(pw, w), step(ph, h)) }
    }

    /// Drawn as large as fits, as [`crate::Document::render`] draws a page.
    pub fn render(&self, max_width: u32, max_height: u32) -> Option<(u32, u32, Vec<u8>)> {
        Some(self.fitted(max_width, max_height)?.rgba())
    }

    /// Drawn exactly `w` by `h`, stretched if that's another shape.
    pub fn render_to(&self, w: u32, h: u32) -> Option<(u32, u32, Vec<u8>)> {
        (w > 0 && h > 0 && w <= MOST_SIDE && h <= MOST_SIDE).then(|| self.stretched(w, h).rgba())
    }

    /// The pixel at (`x`, `y`) the right way up.
    fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let (right, bottom) = (self.width - 1, self.height - 1);
        // As TIFF numbers the orientations.
        let (x, y) = match self.orientation {
            2 => (right - x, y),
            3 => (right - x, bottom - y),
            4 => (x, bottom - y),
            5 => (y, x),
            6 => (y, bottom - x),
            7 => (right - y, bottom - x),
            8 => (right - y, x),
            _ => (x, y),
        };
        let at = (y as usize * self.width as usize + x as usize) * 3;
        [self.rgb[at], self.rgb[at + 1], self.rgb[at + 2]]
    }
}

/// A picture scaled to a size, worked out a pixel at a time, so that it takes no
/// memory however big that is.
pub(crate) struct Fitted<'a> {
    picture: &'a Picture,
    w: u32,
    h: u32,
    /// How far apart its pixels are in the picture, in 65536ths.
    step: (u64, u64),
}

impl Fitted<'_> {
    fn rgba(&self) -> (u32, u32, Vec<u8>) {
        let pixels = (0..self.h).flat_map(|y| (0..self.w).map(move |x| (x, y)));
        let rgba = pixels.flat_map(|(x, y)| {
            let [r, g, b] = self.pixel(x, y);
            [r, g, b, 255]
        });
        (self.w, self.h, rgba.collect())
    }

    /// The pixel at (`x`, `y`), white outside the picture.
    pub(crate) fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        if x >= self.w || y >= self.h {
            return [255; 3];
        }
        let (w, h) = self.picture.shown();
        let (across, down) = self.step;
        if across.max(down) >= 2 << 16 {
            // Much smaller than it is: the average of what the pixel covers.
            let span = |n: u32, step: u64, most: u32| {
                let from = ((u64::from(n) * step) >> 16) as u32;
                let to = ((u64::from(n + 1) * step) >> 16) as u32;
                from.min(most - 1)..to.clamp(from.min(most - 1) + 1, most)
            };
            let (xs, ys) = (span(x, across, w), span(y, down, h));
            let n = (xs.len() * ys.len()) as u32;
            let mut sum = [0u32; 3];
            for y in ys {
                for x in xs.clone() {
                    for (sum, v) in sum.iter_mut().zip(self.picture.at(x, y)) {
                        *sum += u32::from(v);
                    }
                }
            }
            return sum.map(|v| ((v + n / 2) / n) as u8);
        }
        // Between the four nearest, by how near each is.
        let between = |n: u32, step: u64, most: u32| {
            let at = (u64::from(n) * step + step / 2).saturating_sub(1 << 15);
            let first = ((at >> 16) as u32).min(most - 1);
            (first, (first + 1).min(most - 1), (at >> 8 & 0xff) as u32)
        };
        let ((x0, x1, fx), (y0, y1, fy)) = (between(x, across, w), between(y, down, h));
        let p = |x, y| self.picture.at(x, y).map(u32::from);
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        [0, 1, 2].map(|i| {
            let (top, bottom) = (a[i] * (256 - fx) + b[i] * fx, c[i] * (256 - fx) + d[i] * fx);
            ((top * (256 - fy) + bottom * fy + (1 << 15)) >> 16) as u8
        })
    }
}

fn jpeg(bytes: &[u8]) -> Result<Picture, String> {
    use jpeg_decoder::{Decoder, PixelFormat};
    let mut decoder = Decoder::new(Cursor::new(bytes));
    decoder.read_info().map_err(|e| format!("it isn't a JPEG that can be read: {e}"))?;
    let info = decoder.info().ok_or("the JPEG has no size")?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    if u64::from(w) * u64::from(h) > MAX_JPEG_PIXELS {
        return Err(format!("a {w}×{h} picture is too big to print"));
    }
    let orientation = decoder.exif_data().map_or(1, orientation);
    let size = |by: u32| (w.div_ceil(by), h.div_ceil(by));
    let fits = |by: &u32| u64::from(size(*by).0) * u64::from(size(*by).1) <= MAX_PIXELS;
    let by = [1, 2, 4, 8].into_iter().find(fits).unwrap_or(8);
    let (width, height) = match by {
        1 => (w, h),
        _ => {
            let (w, h) = size(by);
            let (w, h) = decoder.scale(w as u16, h as u16).map_err(|e| e.to_string())?;
            (u32::from(w), u32::from(h))
        }
    };
    let data = decoder.decode().map_err(|e| format!("the JPEG can't be read: {e}"))?;
    let rgb = match info.pixel_format {
        PixelFormat::RGB24 => data,
        PixelFormat::L8 => data.iter().flat_map(|&g| [g; 3]).collect(),
        // Big-endian: the high byte is near enough.
        PixelFormat::L16 => data.as_chunks::<2>().0.iter().flat_map(|p| [p[0]; 3]).collect(),
        // Adobe's inverted CMYK, the usual kind: each colour is its channel times K.
        PixelFormat::CMYK32 => {
            let times = |v: u8, k: u8| (u16::from(v) * u16::from(k) / 255) as u8;
            data.as_chunks::<4>().0.iter().flat_map(|p| [0, 1, 2].map(|i| times(p[i], p[3]))).collect()
        }
    };
    Ok(Picture { width, height, rgb, orientation })
}

/// The orientation in a photo's EXIF, 1 (upright) if it doesn't say.
fn orientation(tiff: &[u8]) -> u16 {
    let Ok(exif) = exif::Reader::new().read_raw(tiff.to_vec()) else { return 1 };
    exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1) as u16
}

fn png(bytes: &[u8]) -> Result<Picture, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("it isn't a PNG that can be read: {e}"))?;
    let (width, height) = (reader.info().width, reader.info().height);
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!("a {width}×{height} picture is too big to print"));
    }
    let mut data = vec![0; reader.output_buffer_size().ok_or("the picture is too big to print")?];
    let frame = reader.next_frame(&mut data).map_err(|e| format!("the PNG can't be read: {e}"))?;
    data.truncate(frame.buffer_size());
    // See-through parts show the paper.
    let on_white = |v: u8, a: u8| ((u16::from(v) * u16::from(a) + 255 * (255 - u16::from(a))) / 255) as u8;
    let rgb = match frame.color_type {
        png::ColorType::Rgb => data,
        png::ColorType::Rgba => {
            data.as_chunks::<4>().0.iter().flat_map(|p| [0, 1, 2].map(|i| on_white(p[i], p[3]))).collect()
        }
        png::ColorType::GrayscaleAlpha => {
            data.as_chunks::<2>().0.iter().flat_map(|p| [on_white(p[0], p[1]); 3]).collect()
        }
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g; 3]).collect(),
        png::ColorType::Indexed => return Err("the PNG's palette wasn't read".into()),
    };
    Ok(Picture { width, height, rgb, orientation: 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sheet;

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];

    fn png_of(w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(color);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(data).unwrap();
        out
    }

    /// A 32 × 16 JPEG, red on the left and blue on the right, with this orientation.
    fn jpeg_of(orientation: u8) -> Vec<u8> {
        let rgb: Vec<u8> = (0..32 * 16).flat_map(|i| if i % 32 < 16 { RED } else { BLUE }).collect();
        let mut out = Vec::new();
        let mut e = jpeg_encoder::Encoder::new(&mut out, 95);
        let tiff =
            [b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".as_slice(), &[orientation, 0, 0, 0, 0, 0, 0]];
        e.add_app_segment(1, [b"Exif\0\0".as_slice(), &tiff.concat()].concat()).unwrap();
        e.encode(&rgb, 32, 16, jpeg_encoder::ColorType::Rgb).unwrap();
        out
    }

    /// The picture's page drawn to fit 40 × 40, as (width, height, pixel at).
    fn drawn(picture: &[u8]) -> (u32, u32, impl Fn(u32, u32) -> [u8; 3] + use<>) {
        let (w, h, rgba) = Picture::read(picture).unwrap().render(40, 40).unwrap();
        (w, h, move |x, y| {
            let at = ((y * w + x) * 4) as usize;
            [rgba[at], rgba[at + 1], rgba[at + 2]]
        })
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 24)
    }

    #[test]
    fn a_picture_is_a_big_page_of_its_shape() {
        let png = png_of(4, 2, png::ColorType::Rgb, &[RED, RED, BLUE, BLUE, RED, RED, BLUE, BLUE].concat());
        assert!(is_picture(&png) && is_picture(&jpeg_of(1)) && !is_picture(b"%PDF-1.7"));
        assert_eq!(Picture::read(&png).unwrap().page_size(), (14_400.0, 7_200.0));
        let (w, h, at) = drawn(&png);
        assert_eq!((w, h), (40, 20));
        assert!(near(at(4, 10), RED) && near(at(35, 10), BLUE));
    }

    #[test]
    fn photos_are_the_right_way_up() {
        // Where the red is, for each orientation: left, right, top or bottom.
        for (orientation, red, blue) in [
            (1, (4, 10), (35, 10)),
            (2, (35, 10), (4, 10)),
            (3, (35, 10), (4, 10)),
            (4, (4, 10), (35, 10)),
            (5, (10, 4), (10, 35)),
            (6, (10, 4), (10, 35)),
            (7, (10, 35), (10, 4)),
            (8, (10, 35), (10, 4)),
        ] {
            let (w, h, at) = drawn(&jpeg_of(orientation));
            assert_eq!(w > h, orientation < 5, "{orientation}");
            assert!(near(at(red.0, red.1), RED), "{orientation}: {:?}", at(red.0, red.1));
            assert!(near(at(blue.0, blue.1), BLUE), "{orientation}: {:?}", at(blue.0, blue.1));
        }
    }

    #[test]
    fn it_goes_on_a_sheet_where_its_put_turned_to_suit_the_paper() {
        let p = Picture::read(&jpeg_of(1)).unwrap();
        let sheet = Sheet {
            width: 30,
            height: 50,
            x: 5,
            y: 5,
            page_width: 20,
            page_height: 40,
            turned: true,
            mirror_x: false,
            mirror_y: false,
            gray: false,
        };
        let mut rows: Vec<Vec<u8>> = Vec::new();
        let each = |r: &[u8]| {
            rows.push(r.to_vec());
            Ok::<(), ()>(())
        };
        p.draw_sheet(sheet).unwrap().rows(each).unwrap();
        let at = |x: usize, y: usize| [rows[y][x * 3], rows[y][x * 3 + 1], rows[y][x * 3 + 2]];
        // Turned clockwise, its left is at the top.
        assert!(near(at(15, 8), RED) && near(at(15, 41), BLUE));
        assert_eq!((at(2, 25), at(27, 25), at(15, 2), at(15, 47)), ([255; 3], [255; 3], [255; 3], [255; 3]));
        assert!(p.draw_sheet(Sheet { page_width: 0, ..sheet }).is_none());
        assert!(p.draw_sheet(Sheet { page_width: 70_000, ..sheet }).is_none());
    }

    #[test]
    fn made_smaller_its_averaged_and_bigger_its_smooth() {
        let dots: Vec<u8> =
            (0..64).flat_map(|i| [if (i % 8 + i / 8) % 2 == 0 { 0 } else { 255 }; 3]).collect();
        let dots = Picture::read(&png_of(8, 8, png::ColorType::Rgb, &dots)).unwrap();
        let (.., small) = dots.render(2, 2).unwrap();
        assert!(small.as_chunks::<4>().0.iter().all(|p| p[0].abs_diff(128) < 2), "{small:?}");
        let ramp = Picture::read(&png_of(2, 1, png::ColorType::Grayscale, &[0, 200])).unwrap();
        let (w, _, big) = ramp.render(8, 8).unwrap();
        let row: Vec<u8> = big.as_chunks::<4>().0[..w as usize].iter().map(|p| p[0]).collect();
        assert_eq!((row[0], row[7]), (0, 200));
        assert!(row.is_sorted() && row[3] > 60 && row[4] < 140, "{row:?}");
    }

    #[test]
    fn see_through_parts_show_the_paper() {
        let (.., at) = drawn(&png_of(2, 1, png::ColorType::Rgba, &[0, 0, 0, 0, 0, 0, 255, 255]));
        assert!(near(at(4, 10), [255; 3]) && near(at(35, 10), BLUE));
        let (.., at) = drawn(&png_of(2, 1, png::ColorType::GrayscaleAlpha, &[0, 0, 0, 255]));
        assert!(near(at(4, 10), [255; 3]) && near(at(35, 10), [0; 3]));
    }

    #[test]
    fn what_cant_be_read_is_refused() {
        let png = png_of(2, 1, png::ColorType::Grayscale, &[0, 255]);
        assert!(Picture::read(&png[..40]).is_err());
        assert!(Picture::read(&jpeg_of(1)[..60]).is_err());
        // A header that says 60000 × 60000.
        let mut big = png;
        big[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        assert!(Picture::read(&big).is_err());
    }
}
