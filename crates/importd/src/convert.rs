//! A WebP, still GIF or HEIC made into a picture the compositor can show. The
//! compositor decodes only JPEG and PNG, so `import-reader` decodes a WebP
//! (`image-webp`) or the first frame of a GIF (`gif`), both pure Rust, or a
//! HEIC with libheif where the system has it ([`crate::heif`]), and encodes it
//! again: a JPEG (quality [`QUALITY`]) when every pixel is opaque, a PNG where
//! any is see-through. The copy is upright (a WebP's or GIF's EXIF orientation
//! is applied, since a copy carries no EXIF of its own; libheif turns a HEIC
//! itself), and its thumbnail is made from the same pixels. The original stays
//! the `Image`'s `blob`; the copy is its `display`.
//!
//! Everything is held whole in memory, so a picture of more than [`MAX_PIXELS`]
//! is refused before anything is decoded: 32 MP as RGBA is 128 MB, a third of
//! the reader's memory.

use crate::heif::{self, Heif};
use crate::thumb::{self, Rgb};

/// The JPEG quality of a display copy, 1 to 100.
pub const QUALITY: u8 = 85;
/// The largest picture converted, in pixels (a GIF's whole screen, a WebP or a HEIC).
pub const MAX_PIXELS: u64 = 32_000_000;
/// What a decoder may allocate for one frame, beyond the pixels themselves.
const DECODER_BYTES: u64 = 160 * 1024 * 1024;

/// What a picture's bytes are, of those converted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    Webp,
    Gif,
    Heic,
}

impl Source {
    pub fn of(bytes: &[u8]) -> Option<Source> {
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Source::Gif)
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            Some(Source::Webp)
        } else if heif::is_heic(bytes) {
            Some(Source::Heic)
        } else {
            None
        }
    }

    /// What `bytes` are, of those this system can convert: a HEIC only where
    /// there's libheif (`heif`). Elsewhere a HEIC is left as it is.
    pub fn convertible(bytes: &[u8], heif: Option<&Heif>) -> Option<Source> {
        Source::of(bytes).filter(|s| *s != Source::Heic || heif.is_some())
    }
}

/// A picture converted: its display copy and, unless that copy is small enough
/// to be its own, a thumbnail.
#[derive(Debug, Clone, PartialEq)]
pub struct Converted {
    /// A JPEG, or a PNG when it has see-through pixels.
    pub display: Vec<u8>,
    pub png: bool,
    /// The copy's size, upright.
    pub width: u32,
    pub height: u32,
    /// A JPEG thumbnail, or why there's none (empty when the copy is its own).
    pub thumb: Result<Vec<u8>, String>,
}

/// Eight-bit pixels with alpha, four bytes each.
struct Rgba {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

/// Convert a WebP, GIF or (with `heif`) HEIC in `bytes` for showing, turned as
/// EXIF `orientation` (1 to 8) says. `own_thumb_bytes` is the largest copy
/// that may be its own thumbnail.
pub fn convert(
    bytes: &[u8],
    orientation: u16,
    own_thumb_bytes: u64,
    heif: Option<&Heif>,
) -> Result<Converted, String> {
    let img = match Source::of(bytes) {
        Some(Source::Webp) => decode_webp(bytes)?,
        Some(Source::Gif) => decode_gif(bytes)?,
        Some(Source::Heic) => match heif.ok_or("no HEIC decoder on this system")?.decode(bytes, too_big)? {
            d if d.alpha => Rgba { width: d.width, height: d.height, data: d.data },
            d => {
                // Most HEICs: opaque, decoded as RGB, a quarter smaller than RGBA.
                let rgb = thumb::orient(Rgb { width: d.width, height: d.height, data: d.data }, orientation);
                return finish(thumb::encode_jpeg(&rgb, QUALITY)?, false, rgb, own_thumb_bytes);
            }
        },
        None => return Err("not a WebP, GIF or HEIC".into()),
    };
    let see_through = img.data.as_chunks::<4>().0.iter().any(|p| p[3] != 255);
    let (display, rgb) = if see_through {
        let img = orient_rgba(img, orientation);
        let png = encode_png(&img)?;
        (png, over_white(img))
    } else {
        let rgb = thumb::orient(opaque(img), orientation);
        (thumb::encode_jpeg(&rgb, QUALITY)?, rgb)
    };
    finish(display, see_through, rgb, own_thumb_bytes)
}

/// A converted picture's display copy and the thumbnail made from its pixels.
fn finish(display: Vec<u8>, see_through: bool, rgb: Rgb, own_thumb_bytes: u64) -> Result<Converted, String> {
    let (width, height) = (rgb.width, rgb.height);
    let own = thumb::small_enough(width, height) && display.len() as u64 <= own_thumb_bytes;
    let thumb = if own {
        Err(String::new())
    } else {
        thumb::encode_jpeg(&thumb::shrink(rgb, thumb::SHORT, thumb::MAX_LONG), thumb::QUALITY)
    };
    Ok(Converted { display, png: see_through, width, height, thumb })
}

fn too_big(w: u32, h: u32) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Err("a picture with no pixels".into());
    }
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(format!("too big to show ({w} x {h}, at most {} MP)", MAX_PIXELS / 1_000_000));
    }
    Ok(())
}

/// Decode a WebP (its first frame, if it's animated) to RGBA.
fn decode_webp(bytes: &[u8]) -> Result<Rgba, String> {
    let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("not a WebP that can be read: {e}"))?;
    let (w, h) = d.dimensions();
    too_big(w, h)?;
    d.set_memory_limit(DECODER_BYTES as usize);
    let size = d.output_buffer_size().ok_or("a WebP too big to decode")?;
    let mut buf = vec![0; size];
    d.read_image(&mut buf).map_err(|e| format!("decoding it: {e}"))?;
    let data = if d.has_alpha() {
        buf
    } else {
        buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
    };
    Ok(Rgba { width: w, height: h, data })
}

/// Decode a GIF's first frame to RGBA, drawn where it sits on the GIF's screen;
/// what it leaves uncovered is see-through.
fn decode_gif(bytes: &[u8]) -> Result<Rgba, String> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let limit = std::num::NonZeroU64::new(DECODER_BYTES).expect("not zero");
    options.set_memory_limit(gif::MemoryLimit::Bytes(limit));
    let mut d = options.read_info(bytes).map_err(|e| format!("not a GIF that can be read: {e}"))?;
    let (sw, sh) = (u32::from(d.width()), u32::from(d.height()));
    let info =
        d.next_frame_info().map_err(|e| format!("decoding it: {e}"))?.ok_or("a GIF with no picture")?;
    let (left, top, fw, fh) =
        (u32::from(info.left), u32::from(info.top), u32::from(info.width), u32::from(info.height));
    too_big(fw, fh)?;
    // A screen of 0 x 0 (some encoders write it) is the frame's own size.
    let (w, h) = if sw == 0 || sh == 0 { (left + fw, top + fh) } else { (sw, sh) };
    too_big(w, h)?;
    let mut frame = vec![0; d.buffer_size()];
    d.read_into_buffer(&mut frame).map_err(|e| format!("decoding it: {e}"))?;
    if frame.len() != (fw as usize) * (fh as usize) * 4 {
        return Err("a GIF that decoded to the wrong size".into());
    }
    let mut data = vec![0u8; (w as usize) * (h as usize) * 4];
    let cols = fw.min(w.saturating_sub(left)) as usize;
    for y in 0..fh.min(h.saturating_sub(top)) as usize {
        let from = y * fw as usize * 4;
        let to = ((top as usize + y) * w as usize + left as usize) * 4;
        data[to..to + cols * 4].copy_from_slice(&frame[from..from + cols * 4]);
    }
    Ok(Rgba { width: w, height: h, data })
}

/// The same pixels without alpha (all of it opaque), in place.
fn opaque(img: Rgba) -> Rgb {
    let mut data = img.data;
    let n = data.len() / 4;
    for i in 0..n {
        data.copy_within(4 * i..4 * i + 3, 3 * i);
    }
    data.truncate(3 * n);
    Rgb { width: img.width, height: img.height, data }
}

/// The pixels laid over white, for a thumbnail, as a PNG's are; in place.
fn over_white(img: Rgba) -> Rgb {
    let mut data = img.data;
    let n = data.len() / 4;
    let on = |v: u8, a: u8| ((u16::from(v) * u16::from(a) + 255 * (255 - u16::from(a)) + 127) / 255) as u8;
    for i in 0..n {
        let a = data[4 * i + 3];
        let [r, g, b] = [data[4 * i], data[4 * i + 1], data[4 * i + 2]];
        data[3 * i..3 * i + 3].copy_from_slice(&[on(r, a), on(g, a), on(b, a)]);
    }
    data.truncate(3 * n);
    Rgb { width: img.width, height: img.height, data }
}

/// Turn and flip RGBA as EXIF `orientation` says, as [`thumb::orient`] does RGB.
fn orient_rgba(img: Rgba, orientation: u16) -> Rgba {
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
            let (from, to) = ((y * w + x) * 4, (dy * ow + dx) * 4);
            data[to..to + 4].copy_from_slice(&img.data[from..from + 4]);
        }
    }
    Rgba { width: ow as u32, height: oh as u32, data }
}

/// Encode RGBA as a PNG, quickly: the copy is for showing, and the Pi's time
/// matters more than a few per cent of its bytes.
fn encode_png(img: &Rgba) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut w = enc.write_header().map_err(|e| format!("encoding it: {e}"))?;
    w.write_image_data(&img.data).map_err(|e| format!("encoding it: {e}"))?;
    w.finish().map_err(|e| format!("encoding it: {e}"))?;
    Ok(out)
}

/// Small WebPs and GIFs, made here, for tests (as [`crate::photo::sample`]).
pub mod sample {
    /// A lossless WebP of `w` x `h` pixels, each `f(x, y)` (RGBA).
    pub fn webp(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.extend(f(x, y));
            }
        }
        let mut out = Vec::new();
        image_webp::WebPEncoder::new(&mut out).encode(&px, w, h, image_webp::ColorType::Rgba8).unwrap();
        out
    }

    /// A GIF of a `sw` x `sh` screen whose frames are each `(left, top, w, h, color)`,
    /// colour index 0 being see-through.
    pub fn gif(sw: u16, sh: u16, frames: &[(u16, u16, u16, u16, [u8; 3])]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = gif::Encoder::new(&mut out, sw, sh, &[]).unwrap();
            for &(left, top, w, h, [r, g, b]) in frames {
                let mut f = gif::Frame::default();
                (f.left, f.top, f.width, f.height) = (left, top, w, h);
                f.palette = Some(vec![0, 0, 0, r, g, b]);
                f.transparent = Some(0);
                f.buffer = std::borrow::Cow::Owned(vec![1; w as usize * h as usize]);
                enc.write_frame(&f).unwrap();
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: u64 = 256 * 1024;

    fn decoded(c: &Converted) -> (u32, u32, Vec<u8>) {
        if c.png {
            let mut d = png::Decoder::new(std::io::Cursor::new(&c.display)).read_info().unwrap();
            let mut buf = vec![0; d.output_buffer_size().unwrap()];
            d.next_frame(&mut buf).unwrap();
            (d.info().width, d.info().height, buf)
        } else {
            let rgb = thumb::decode_jpeg(&c.display, 1).unwrap();
            (rgb.width, rgb.height, rgb.data)
        }
    }

    #[test]
    fn an_opaque_webp_becomes_a_jpeg_with_a_thumbnail() {
        let webp = sample::webp(800, 600, |x, _| if x < 400 { [200, 0, 0, 255] } else { [0, 0, 200, 255] });
        let c = convert(&webp, 1, OWN, None).unwrap();
        assert!(!c.png && c.display.starts_with(&[0xff, 0xd8, 0xff]));
        assert_eq!((c.width, c.height), (800, 600));
        let (w, h, px) = decoded(&c);
        assert_eq!((w, h), (800, 600));
        assert!(px[0] > 180 && px[2] < 30, "red on the left: {:?}", &px[..3]);
        let t = thumb::decode_jpeg(c.thumb.as_ref().unwrap(), 1).unwrap();
        assert_eq!((t.width, t.height), (341, 256));
    }

    #[test]
    fn a_see_through_webp_becomes_a_png_and_keeps_its_alpha() {
        let webp = sample::webp(40, 20, |x, _| if x < 20 { [0, 0, 0, 0] } else { [10, 200, 10, 255] });
        let c = convert(&webp, 1, OWN, None).unwrap();
        assert!(c.png && c.display.starts_with(b"\x89PNG"));
        let (w, h, px) = decoded(&c);
        assert_eq!((w, h), (40, 20));
        assert_eq!(px[3], 0, "the left is see-through");
        assert_eq!(&px[30 * 4..30 * 4 + 4], [10, 200, 10, 255]);
        assert_eq!(c.thumb, Err(String::new()), "a small copy is its own thumbnail");
    }

    #[test]
    fn the_copy_is_turned_upright() {
        // 3 x 2, the top-left red: turned a quarter clockwise (6), it's 2 x 3
        // with red at the top right.
        let webp =
            sample::webp(3, 2, |x, y| if (x, y) == (0, 0) { [255, 0, 0, 0] } else { [0, 0, 255, 255] });
        let c = convert(&webp, 6, OWN, None).unwrap();
        let (w, h, px) = decoded(&c);
        assert_eq!((w, h), (2, 3));
        assert_eq!(px[4 + 3], 0, "the see-through corner is at the top right");
        let opaque = sample::webp(300, 200, |_, _| [9, 9, 9, 255]);
        let c = convert(&opaque, 8, OWN, None).unwrap();
        assert_eq!((c.width, c.height), (200, 300));
    }

    #[test]
    fn a_gif_shows_its_first_frame_where_it_sits() {
        // Two frames; the first covers the left half, so the right is see-through.
        let g = sample::gif(20, 10, &[(0, 0, 10, 10, [250, 0, 0]), (0, 0, 20, 10, [0, 250, 0])]);
        let c = convert(&g, 1, OWN, None).unwrap();
        assert!(c.png, "the uncovered half is see-through");
        let (w, h, px) = decoded(&c);
        assert_eq!((w, h), (20, 10));
        assert_eq!(&px[..4], [250, 0, 0, 255], "the first frame, not the second");
        assert_eq!(px[15 * 4 + 3], 0);
        // A frame covering its whole screen is a JPEG.
        let full = sample::gif(500, 400, &[(0, 0, 500, 400, [0, 0, 250])]);
        let c = convert(&full, 1, OWN, None).unwrap();
        assert!(!c.png);
        assert!(c.thumb.is_ok(), "{:?}", c.thumb);
    }

    #[test]
    fn broken_and_huge_pictures_fail_alone() {
        let webp = sample::webp(64, 64, |_, _| [1, 2, 3, 255]);
        assert!(convert(&webp[..webp.len() / 2], 1, OWN, None).is_err(), "a WebP cut short");
        let g = sample::gif(64, 64, &[(0, 0, 64, 64, [1, 2, 3])]);
        assert!(convert(&g[..g.len() - 12], 1, OWN, None).is_err(), "a GIF cut short");
        assert!(convert(b"GIF89a", 1, OWN, None).is_err());
        assert!(convert(b"\x89PNG\r\n\x1a\n", 1, OWN, None).is_err(), "not ours to convert");
        // A GIF claiming a 65535 x 65535 screen asks for 17 GB: refused unread.
        let mut huge = sample::gif(64, 64, &[(0, 0, 64, 64, [1, 2, 3])]);
        huge[6..10].copy_from_slice(&[0xff; 4]);
        let e = convert(&huge, 1, OWN, None).unwrap_err();
        assert!(e.contains("too big"), "{e}");
        // So is a frame that big, on a small screen.
        let mut wide = sample::gif(64, 64, &[(0, 0, 64, 64, [1, 2, 3])]);
        let at = wide.windows(1).position(|b| b == [0x2c]).unwrap();
        wide[at + 5..at + 9].copy_from_slice(&[0xff; 4]);
        assert!(convert(&wide, 1, OWN, None).unwrap_err().contains("too big"));
    }

    /// The colour at (x, y) of a JPEG copy: 'r' red, 'b' blue.
    fn colour(c: &Converted, x: u32, y: u32) -> char {
        let (w, _, px) = decoded(c);
        let i = ((y * w + x) * 3) as usize;
        if px[i] > px[i + 2] { 'r' } else { 'b' }
    }

    #[test]
    fn a_heic_becomes_an_upright_jpeg_where_there_is_libheif() {
        use crate::heif::sample;
        // Without libheif, a HEIC isn't converted at all: it's left as before.
        assert_eq!(Source::of(sample::UPRIGHT), Some(Source::Heic));
        assert_eq!(Source::convertible(sample::UPRIGHT, None), None);
        assert!(convert(sample::UPRIGHT, 1, OWN, None).unwrap_err().contains("no HEIC decoder"));
        let Some(heif) = sample::heif() else { return };
        assert_eq!(Source::convertible(sample::UPRIGHT, Some(heif)), Some(Source::Heic));

        let c = convert(sample::UPRIGHT, 1, OWN, Some(heif)).unwrap();
        assert!(!c.png && c.display.starts_with(&[0xff, 0xd8]));
        assert_eq!((c.width, c.height), (96, 64));
        assert_eq!((colour(&c, 4, 4), colour(&c, 90, 4), colour(&c, 4, 60)), ('r', 'b', 'b'));
        assert_eq!(c.thumb, Err(String::new()), "small enough to be its own thumbnail");

        // Turned a quarter clockwise by its irot: the red quarter is top right.
        let c = convert(sample::TURNED, 1, OWN, Some(heif)).unwrap();
        assert_eq!((c.width, c.height), (64, 96));
        assert_eq!((colour(&c, 60, 4), colour(&c, 4, 4), colour(&c, 60, 90)), ('r', 'b', 'b'));
    }
}
