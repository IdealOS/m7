//! Making a thumbnail: decode small, shrink to size, turn upright, encode as JPEG.
//!
//! This is what `import-reader` would do at import. Everything works on 8-bit RGB,
//! three bytes a pixel, row by row.

use std::time::Instant;

/// RGB pixels.
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// What a JPEG says about itself before decoding.
pub struct JpegInfo {
    pub width: u32,
    pub height: u32,
    /// EXIF orientation, 1 to 8 (1 when it has none).
    pub orientation: u16,
}

pub fn jpeg_info(bytes: &[u8]) -> Result<JpegInfo, String> {
    let mut d = jpeg_decoder::Decoder::new(bytes);
    d.read_info().map_err(|e| format!("not a JPEG: {e}"))?;
    let info = d.info().ok_or("no size")?;
    let orientation = d.exif_data().map_or(1, orientation_of_tiff);
    Ok(JpegInfo { width: u32::from(info.width), height: u32::from(info.height), orientation })
}

/// Orientation from EXIF's TIFF block, read with kamadak-exif (what import would use).
pub fn orientation_of_tiff(tiff: &[u8]) -> u16 {
    exif::Reader::new()
        .read_raw(tiff.to_vec())
        .ok()
        .and_then(|e| {
            e.get_field(exif::Tag::Orientation, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0))
        })
        .map_or(1, |o| o as u16)
        .clamp(1, 8)
}

/// Decode `bytes` as a JPEG, `factor` (1, 2, 4 or 8) times smaller on each side, to RGB.
pub fn decode_jpeg(bytes: &[u8], factor: u32) -> Result<Rgb, String> {
    use jpeg_decoder::PixelFormat;
    let mut d = jpeg_decoder::Decoder::new(bytes);
    d.read_info().map_err(|e| format!("not a JPEG: {e}"))?;
    let info = d.info().ok_or("no size")?;
    let (mut w, mut h) = (u32::from(info.width), u32::from(info.height));
    if factor > 1 {
        let (sw, sh) = d
            .scale(w.div_ceil(factor) as u16, h.div_ceil(factor) as u16)
            .map_err(|e| format!("scale: {e}"))?;
        (w, h) = (u32::from(sw), u32::from(sh));
    }
    let px = d.decode().map_err(|e| format!("decode: {e}"))?;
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
        return Err("wrong size".into());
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

/// Resize to `w` x `h` (smaller) by area averaging: each output pixel is the mean of
/// the source pixels it covers, fractions at the edges weighted. Separable: rows,
/// then columns.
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
    let mut rows = vec![0f32; sh * w as usize * 3];
    for y in 0..sh {
        let src = &img.data[y * sw * 3..(y + 1) * sw * 3];
        let dst = &mut rows[y * w as usize * 3..(y + 1) * w as usize * 3];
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
    let row = w as usize * 3;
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

/// Shrink so the short side is `short` (never enlarging): halve while that still
/// leaves at least twice `short`, then area-average the rest.
pub fn shrink(mut img: Rgb, short: u32) -> Rgb {
    while img.width.min(img.height) / 2 >= short * 2 {
        img = halve(&img);
    }
    let s = img.width.min(img.height);
    if s <= short {
        return img;
    }
    let (w, h) = if img.width <= img.height {
        (short, (img.height as u64 * short as u64 / img.width as u64) as u32)
    } else {
        ((img.width as u64 * short as u64 / img.height as u64) as u32, short)
    };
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
    let mut out = Vec::new();
    let enc = jpeg_encoder::Encoder::new(&mut out, quality);
    enc.encode(&img.data, img.width as u16, img.height as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| format!("encode: {e}"))?;
    Ok(out)
}

/// Milliseconds since `t`.
pub fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// A thumbnail and what each step took, in ms.
pub struct Thumb {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub factor: u32,
    pub decode: f64,
    pub shrink: f64,
    pub orient: f64,
    pub encode: f64,
}

impl Thumb {
    pub fn total(&self) -> f64 {
        self.decode + self.shrink + self.orient + self.encode
    }
}

/// A JPEG's thumbnail, `short` pixels on its short side, upright (or turned as
/// `orientation` says, if given, in place of its EXIF's).
pub fn jpeg_thumb(bytes: &[u8], short: u32, quality: u8, orientation: Option<u16>) -> Result<Thumb, String> {
    let t = Instant::now();
    let info = jpeg_info(bytes)?;
    let factor = factor_for(info.width, info.height, short);
    let img = decode_jpeg(bytes, factor)?;
    let decode = ms(t);
    let mut thumb = from_pixels(img, orientation.unwrap_or(info.orientation), short, quality)?;
    thumb.decode = decode;
    thumb.factor = factor;
    Ok(thumb)
}

/// A thumbnail from decoded pixels.
pub fn from_pixels(img: Rgb, orientation: u16, short: u32, quality: u8) -> Result<Thumb, String> {
    let t = Instant::now();
    let img = shrink(img, short);
    let shrink_ms = ms(t);
    let t = Instant::now();
    let img = orient(img, orientation);
    let orient_ms = ms(t);
    let t = Instant::now();
    let jpeg = encode_jpeg(&img, quality)?;
    Ok(Thumb {
        jpeg,
        width: img.width,
        height: img.height,
        factor: 1,
        decode: 0.0,
        shrink: shrink_ms,
        orient: orient_ms,
        encode: ms(t),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Rgb {
        let mut d = Vec::new();
        for y in 0..h {
            for x in 0..w {
                d.extend(f(x, y));
            }
        }
        Rgb { width: w, height: h, data: d }
    }

    #[test]
    fn shrinking_keeps_aspect_and_averages() {
        let img = solid(4000, 3000, |x, _| if x < 2000 { [255, 0, 0] } else { [0, 0, 255] });
        let s = shrink(img, 256);
        assert_eq!((s.width, s.height), (341, 256));
        let at = |x: u32, y: u32| &s.data[((y * s.width + x) * 3) as usize..][..3];
        assert_eq!(at(10, 100), [255, 0, 0]);
        assert_eq!(at(330, 100), [0, 0, 255]);
    }

    #[test]
    fn a_quarter_turn_swaps_the_sides() {
        let img = solid(3, 2, |x, y| [x as u8, y as u8, 0]);
        let o = orient(img, 6);
        assert_eq!((o.width, o.height), (2, 3));
        // Turned a quarter clockwise: the old bottom-left is now the top-left.
        assert_eq!(&o.data[..3], [0, 1, 0]);
    }

    #[test]
    fn thumbnails_round_trip_through_jpeg() {
        let img = solid(800, 600, |x, y| [(x % 256) as u8, (y % 256) as u8, 128]);
        let jpeg = encode_jpeg(&img, 85).unwrap();
        let t = jpeg_thumb(&jpeg, 256, 80, None).unwrap();
        assert_eq!((t.width, t.height, t.factor), (341, 256, 2));
        let back = decode_jpeg(&t.jpeg, 1).unwrap();
        assert_eq!((back.width, back.height), (341, 256));
    }
}
