//! A picture's thumbnail: decode it small, shrink it to size, turn it upright and
//! encode it as a JPEG. `import-reader` does this, sandboxed, for JPEGs and PNGs.
//!
//! The method is Spike J's (`spikes/photo-bench`): a JPEG is decoded at the
//! smallest of its 1/8, 1/4 and 1/2 scales that still covers [`SHORT`] pixels,
//! which skips most of the inverse DCT; what's left is shrunk by area averaging
//! (each output pixel the mean of the pixels it covers), then turned as its EXIF
//! orientation says. On a Pi 4 that's 140–470 ms a photo and 13–19 KB of JPEG.
//! Everything works on 8-bit RGB, three bytes a pixel, row by row.

/// The thumbnail's short side, in pixels.
pub const SHORT: u32 = 256;
/// Its long side at most, for a panorama: past this the short side is smaller.
pub const MAX_LONG: u32 = 2048;
/// JPEG quality, 1 to 100.
pub const QUALITY: u8 = 80;
/// The largest pictures given a thumbnail, in pixels. A progressive JPEG holds
/// every coefficient while it decodes (two bytes a sample, 1.5 samples a pixel
/// at 4:2:0), and a PNG is decoded whole, so these keep a thumbnail inside the
/// reader's memory; a larger picture is imported without one.
pub const MAX_JPEG_PIXELS: u64 = 64_000_000;
pub const MAX_PNG_PIXELS: u64 = 40_000_000;
/// What the decoders may allocate beyond their output.
const DECODER_BYTES: usize = 200 * 1024 * 1024;

/// RGB pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// A thumbnail: its JPEG bytes and size.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumb {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// What a picture's bytes are, by their first ones.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Format {
    Jpeg,
    Png,
}

impl Format {
    pub fn of(bytes: &[u8]) -> Option<Format> {
        if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Format::Jpeg)
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Format::Png)
        } else {
            None
        }
    }
}

/// Whether a `width` x `height` picture is small enough to be its own thumbnail:
/// one made from it would keep more than half its pixels (all of them, when it's
/// no bigger than a thumbnail, which is never enlarged). Such a thumbnail would
/// save little memory on screen and cost a second, lossy copy: a 240-pixel tile
/// re-encoded came to 65–91% of its original's bytes.
pub fn small_enough(width: u32, height: u32) -> bool {
    let (w, h) = fitted(width, height, SHORT, MAX_LONG);
    2 * u64::from(w) * u64::from(h) > u64::from(width) * u64::from(height)
}

/// The thumbnail of a JPEG or PNG, turned as EXIF `orientation` (1 to 8) says.
pub fn make(bytes: &[u8], orientation: u16) -> Result<Thumb, String> {
    let img = match Format::of(bytes) {
        Some(Format::Jpeg) => {
            let (w, h) = jpeg_size(bytes)?;
            if u64::from(w) * u64::from(h) > MAX_JPEG_PIXELS {
                return Err(format!("too big for a thumbnail ({w} x {h})"));
            }
            decode_jpeg(bytes, factor_for(w, h, SHORT))?
        }
        Some(Format::Png) => decode_png(bytes)?,
        None => return Err("not a JPEG or PNG".into()),
    };
    let img = orient(shrink(img, SHORT, MAX_LONG), orientation);
    let jpeg = encode_jpeg(&img, QUALITY)?;
    Ok(Thumb { jpeg, width: img.width, height: img.height })
}

fn jpeg_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let mut d = jpeg_decoder::Decoder::new(bytes);
    d.read_info().map_err(|e| format!("not a JPEG: {e}"))?;
    let info = d.info().ok_or("a JPEG with no size")?;
    Ok((u32::from(info.width), u32::from(info.height)))
}

/// Decode `bytes` as a JPEG, `factor` (1, 2, 4 or 8) times smaller on each side, to RGB.
pub fn decode_jpeg(bytes: &[u8], factor: u32) -> Result<Rgb, String> {
    use jpeg_decoder::PixelFormat;
    let mut d = jpeg_decoder::Decoder::new(bytes);
    d.set_max_decoding_buffer_size(DECODER_BYTES);
    d.read_info().map_err(|e| format!("not a JPEG: {e}"))?;
    let info = d.info().ok_or("a JPEG with no size")?;
    let (mut w, mut h) = (u32::from(info.width), u32::from(info.height));
    if factor > 1 {
        let (sw, sh) = d
            .scale(w.div_ceil(factor) as u16, h.div_ceil(factor) as u16)
            .map_err(|e| format!("scaling it: {e}"))?;
        (w, h) = (u32::from(sw), u32::from(sh));
    }
    let px = d.decode().map_err(|e| format!("decoding it: {e}"))?;
    let data = match info.pixel_format {
        PixelFormat::RGB24 => px,
        PixelFormat::L8 => px.iter().flat_map(|&g| [g, g, g]).collect(),
        PixelFormat::L16 => px.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0]]).collect(),
        PixelFormat::CMYK32 => px
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let k = u16::from(p[3]);
                let c = |v: u8| (u16::from(v) * k / 255) as u8;
                [c(p[0]), c(p[1]), c(p[2])]
            })
            .collect(),
    };
    if data.len() != (w * h * 3) as usize {
        return Err("a JPEG that decoded to the wrong size".into());
    }
    Ok(Rgb { width: w, height: h, data })
}

/// Decode `bytes` as a PNG to RGB, at 8 bits, transparency laid over white.
pub fn decode_png(bytes: &[u8]) -> Result<Rgb, String> {
    let limits = png::Limits { bytes: DECODER_BYTES };
    let mut d = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = d.read_info().map_err(|e| format!("not a PNG: {e}"))?;
    let (w, h) = (reader.info().width, reader.info().height);
    if u64::from(w) * u64::from(h) > MAX_PNG_PIXELS {
        return Err(format!("too big for a thumbnail ({w} x {h})"));
    }
    let size = reader.output_buffer_size().ok_or("a PNG too big to decode")?;
    let mut buf = vec![0; size];
    let frame = reader.next_frame(&mut buf).map_err(|e| format!("decoding it: {e}"))?;
    buf.truncate(frame.buffer_size());
    let over_white =
        |v: u8, a: u8| ((u16::from(v) * u16::from(a) + 255 * (255 - u16::from(a)) + 127) / 255) as u8;
    let data = match frame.color_type {
        png::ColorType::Rgb => buf,
        png::ColorType::Rgba => {
            // In place: pixel i's three bytes land at or before where its four began.
            let n = buf.len() / 4;
            for i in 0..n {
                let [r, g, b, a] = [buf[4 * i], buf[4 * i + 1], buf[4 * i + 2], buf[4 * i + 3]];
                buf[3 * i] = over_white(r, a);
                buf[3 * i + 1] = over_white(g, a);
                buf[3 * i + 2] = over_white(b, a);
            }
            buf.truncate(3 * n);
            buf
        }
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g]).collect(),
        png::ColorType::GrayscaleAlpha => {
            buf.as_chunks::<2>().0.iter().flat_map(|p| [over_white(p[0], p[1]); 3]).collect()
        }
        png::ColorType::Indexed => return Err("a PNG whose palette wasn't expanded".into()),
    };
    if data.len() != (w as usize) * (h as usize) * 3 {
        return Err("a PNG that decoded to the wrong size".into());
    }
    Ok(Rgb { width: w, height: h, data })
}

/// The largest JPEG scale factor that still leaves the short side at least `short`.
pub fn factor_for(width: u32, height: u32, short: u32) -> u32 {
    [8, 4, 2, 1].into_iter().find(|f| width.min(height) / f >= short).unwrap_or(1)
}

/// Halve both sides, averaging 2x2 blocks (an odd last row or column is dropped).
fn halve(img: &Rgb) -> Rgb {
    let (w, h) = (img.width / 2, img.height / 2);
    let src = img.width as usize * 3;
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h as usize {
        let (a, b) = (&img.data[2 * y * src..], &img.data[(2 * y + 1) * src..]);
        for x in 0..w as usize {
            for c in 0..3 {
                let i = 6 * x + c;
                let s = u16::from(a[i]) + u16::from(a[i + 3]) + u16::from(b[i]) + u16::from(b[i + 3]);
                data.push(((s + 2) / 4) as u8);
            }
        }
    }
    Rgb { width: w, height: h, data }
}

/// Resize to `w` x `h` (smaller) by area averaging: each output pixel is the mean
/// of the source pixels it covers, fractions at the edges weighted. Separable:
/// rows, then columns.
fn area_resize(img: &Rgb, w: u32, h: u32) -> Rgb {
    // Weights for one axis: for each output pixel, (first source pixel, weights).
    fn spans(from: u32, to: u32) -> Vec<(usize, Vec<f32>)> {
        let scale = from as f32 / to as f32;
        (0..to)
            .map(|o| {
                let (a, b) = (o as f32 * scale, (o + 1) as f32 * scale);
                let first = a.floor() as usize;
                let last = (b.ceil() as usize).min(from as usize);
                let weights: Vec<f32> = (first..last)
                    .map(|s| ((s + 1) as f32).min(b) - (s as f32).max(a))
                    .map(|wt| wt / scale)
                    .collect();
                (first, weights)
            })
            .collect()
    }
    let (sw, sh) = (img.width as usize, img.height as usize);
    let xs = spans(img.width, w);
    let ys = spans(img.height, h);
    // Rows first: sh rows of w pixels, in f32.
    let row = w as usize * 3;
    let mut rows = vec![0f32; sh * row];
    for y in 0..sh {
        let src = &img.data[y * sw * 3..(y + 1) * sw * 3];
        let dst = &mut rows[y * row..(y + 1) * row];
        for (o, (first, weights)) in xs.iter().enumerate() {
            let mut acc = [0f32; 3];
            for (k, wt) in weights.iter().enumerate() {
                let p = &src[(first + k) * 3..(first + k) * 3 + 3];
                for c in 0..3 {
                    acc[c] += f32::from(p[c]) * wt;
                }
            }
            dst[o * 3..o * 3 + 3].copy_from_slice(&acc);
        }
    }
    let mut data = vec![0u8; h as usize * row];
    for (o, (first, weights)) in ys.iter().enumerate() {
        let dst = &mut data[o * row..(o + 1) * row];
        for (i, out) in dst.iter_mut().enumerate() {
            let mut acc = 0f32;
            for (k, wt) in weights.iter().enumerate() {
                acc += rows[(first + k) * row + i] * wt;
            }
            *out = acc.round().clamp(0.0, 255.0) as u8;
        }
    }
    Rgb { width: w, height: h, data }
}

/// The size `w` x `h` shrinks to: `short` on the short side, or `long` on the long
/// side if that's smaller, never larger than it was, and at least one pixel.
pub fn fitted(w: u32, h: u32, short: u32, long: u32) -> (u32, u32) {
    let (s, l) = (u64::from(w.min(h)), u64::from(w.max(h)));
    // The scale is the smaller of short/s and long/l, as a fraction num/den.
    let (num, den) = if short as u64 * l <= long as u64 * s { (short as u64, s) } else { (long as u64, l) };
    if num >= den {
        return (w, h);
    }
    let scale = |v: u32| ((u64::from(v) * num / den) as u32).max(1);
    (scale(w), scale(h))
}

/// Shrink to [`fitted`]'s size: halve while that still leaves at least twice
/// the size wanted, then area-average the rest.
pub fn shrink(mut img: Rgb, short: u32, long: u32) -> Rgb {
    let (w, h) = fitted(img.width, img.height, short, long);
    while img.width / 2 >= w * 2 && img.height / 2 >= h * 2 {
        img = halve(&img);
    }
    if (img.width, img.height) == (w, h) {
        return img;
    }
    area_resize(&img, w, h)
}

/// Turn and flip as EXIF `orientation` says, so it shows upright.
pub fn orient(img: Rgb, orientation: u16) -> Rgb {
    if !(2..=8).contains(&orientation) {
        return img;
    }
    let (w, h) = (img.width as usize, img.height as usize);
    let (ow, oh) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut data = vec![0; img.data.len()];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (h - 1 - y, x),
                7 => (h - 1 - y, w - 1 - x),
                _ => (y, w - 1 - x),
            };
            let (from, to) = ((y * w + x) * 3, (dy * ow + dx) * 3);
            data[to..to + 3].copy_from_slice(&img.data[from..from + 3]);
        }
    }
    Rgb { width: ow as u32, height: oh as u32, data }
}

/// Encode as a baseline JPEG at `quality` (1 to 100), 4:2:0.
pub fn encode_jpeg(img: &Rgb, quality: u8) -> Result<Vec<u8>, String> {
    let (w, h) = (u16::try_from(img.width), u16::try_from(img.height));
    let (Ok(w), Ok(h)) = (w, h) else { return Err("too wide for a JPEG".into()) };
    let mut out = Vec::new();
    let enc = jpeg_encoder::Encoder::new(&mut out, quality);
    enc.encode(&img.data, w, h, jpeg_encoder::ColorType::Rgb).map_err(|e| format!("encoding it: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Rgb {
        let mut d = Vec::new();
        for y in 0..h {
            for x in 0..w {
                d.extend(f(x, y));
            }
        }
        Rgb { width: w, height: h, data: d }
    }

    fn png_of(w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(color);
        enc.write_header().unwrap().write_image_data(data).unwrap();
        out
    }

    #[test]
    fn shrinking_keeps_aspect_and_averages() {
        let img = image(4000, 3000, |x, _| if x < 2000 { [255, 0, 0] } else { [0, 0, 255] });
        let s = shrink(img, SHORT, MAX_LONG);
        assert_eq!((s.width, s.height), (341, 256));
        let at = |x: u32, y: u32| &s.data[((y * s.width + x) * 3) as usize..][..3];
        assert_eq!(at(10, 100), [255, 0, 0]);
        assert_eq!(at(330, 100), [0, 0, 255]);
        assert_eq!(at(170, 100), [128, 0, 128], "the column on the line is half of each");
    }

    #[test]
    fn sizes_fit_the_short_side_or_the_long_one() {
        assert_eq!(fitted(4032, 3024, 256, 2048), (341, 256));
        assert_eq!(fitted(3024, 4032, 256, 2048), (256, 341));
        assert_eq!(fitted(200, 100, 256, 2048), (200, 100), "never enlarged");
        assert_eq!(fitted(30_000, 1_000, 256, 2048), (2048, 68), "a panorama keeps to the long side");
        assert_eq!(fitted(100_000, 1, 256, 2048), (2048, 1));
    }

    #[test]
    fn a_picture_a_thumbnail_would_barely_shrink_is_its_own() {
        // No bigger than a thumbnail, or one would keep more than half the pixels.
        for (w, h) in [(240, 240), (200, 200), (256, 2048), (2048, 100), (1, 1), (257, 257), (362, 362)] {
            assert!(small_enough(w, h), "{w} x {h}");
        }
        // A thumbnail would keep half the pixels or fewer: on the short side, or a
        // panorama's long one.
        for (w, h) in [(363, 363), (556, 378), (4032, 3024), (200, 3000), (5000, 100), (100_000, 1)] {
            assert!(!small_enough(w, h), "{w} x {h}");
        }
    }

    #[test]
    fn orientations_turn_and_flip() {
        // 3 x 2, each pixel holding its own (x, y).
        let img = image(3, 2, |x, y| [x as u8, y as u8, 0]);
        let corners = |o: u16| {
            let t = orient(img.clone(), o);
            let px = |i: usize| (t.data[i * 3], t.data[i * 3 + 1]);
            ((t.width, t.height), px(0), px((t.width * t.height) as usize - 1))
        };
        assert_eq!(corners(1), ((3, 2), (0, 0), (2, 1)));
        assert_eq!(corners(2), ((3, 2), (2, 0), (0, 1)), "mirrored");
        assert_eq!(corners(3), ((3, 2), (2, 1), (0, 0)), "half a turn");
        assert_eq!(corners(4), ((3, 2), (0, 1), (2, 0)), "flipped");
        assert_eq!(corners(5), ((2, 3), (0, 0), (2, 1)), "transposed");
        // A quarter turn clockwise: the old bottom-left is now the top-left.
        assert_eq!(corners(6), ((2, 3), (0, 1), (2, 0)));
        assert_eq!(corners(7), ((2, 3), (2, 1), (0, 0)));
        assert_eq!(corners(8), ((2, 3), (2, 0), (0, 1)), "a quarter turn back");
        assert_eq!(corners(9), corners(1), "nonsense leaves it");
    }

    #[test]
    fn a_jpeg_thumbnail_is_small_upright_and_decoded_at_a_fraction() {
        let img = image(1600, 1200, |x, y| [(x % 256) as u8, (y % 256) as u8, 128]);
        let jpeg = encode_jpeg(&img, 90).unwrap();
        assert_eq!(factor_for(1600, 1200, SHORT), 4);
        let t = make(&jpeg, 1).unwrap();
        assert_eq!((t.width, t.height), (341, 256));
        let back = decode_jpeg(&t.jpeg, 1).unwrap();
        assert_eq!((back.width, back.height), (341, 256));
        let turned = make(&jpeg, 6).unwrap();
        assert_eq!((turned.width, turned.height), (256, 341), "a quarter turn: taller than wide");
        assert!(turned.jpeg.len() < 40_000, "{} bytes", turned.jpeg.len());
    }

    #[test]
    fn pngs_of_every_kind_get_thumbnails() {
        let rgb = png_of(600, 300, png::ColorType::Rgb, &[10; 600 * 300 * 3]);
        let t = make(&rgb, 1).unwrap();
        assert_eq!((t.width, t.height), (512, 256));
        // Transparent black over white is white; opaque grey stays grey.
        let mut rgba = Vec::new();
        for i in 0..64 * 64 {
            rgba.extend(if i % 2 == 0 { [0, 0, 0, 0] } else { [50, 50, 50, 255] });
        }
        let d = decode_png(&png_of(64, 64, png::ColorType::Rgba, &rgba)).unwrap();
        assert_eq!(&d.data[..6], [255, 255, 255, 50, 50, 50], "transparent is white, opaque stays");
        assert_eq!(d.data.len(), 64 * 64 * 3);
        let ga = decode_png(&png_of(2, 1, png::ColorType::GrayscaleAlpha, &[100, 255, 0, 128])).unwrap();
        assert_eq!(ga.data, [100, 100, 100, 127, 127, 127]);
        let g = decode_png(&png_of(1, 1, png::ColorType::Grayscale, &[7])).unwrap();
        assert_eq!(g.data, [7, 7, 7]);
        let small = make(&png_of(3, 2, png::ColorType::Rgb, &[200; 18]), 1).unwrap();
        assert_eq!((small.width, small.height), (3, 2), "a small picture keeps its size");
    }

    #[test]
    fn what_isnt_a_picture_gets_no_thumbnail() {
        assert!(make(b"GIF89a....", 1).is_err());
        assert!(make(&[0xff, 0xd8, 0xff, 0xe0, 0, 2], 1).is_err(), "a JPEG cut short");
        let mut png = png_of(4, 4, png::ColorType::Rgb, &[0; 48]);
        png.truncate(png.len() - 20);
        assert!(make(&png, 1).is_err(), "a PNG cut short");
    }
}
