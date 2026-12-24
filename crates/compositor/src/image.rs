//! Images: PNG and JPEG blobs decoded for the renderer.
//!
//! An `image` node names a blob by its hash. The compositor fetches the blob once
//! (through the bus, as a passed descriptor), decodes it here, and keeps the
//! pixels by hash; every node showing that blob shares them, and the renderer
//! uploads each to the GPU once.

use std::sync::Arc;

/// Decoded pixels: 8-bit sRGB RGBA, row by row.
#[derive(Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Hand the memory of freed pixels back to the system. glibc keeps freed
/// buffers in its heap for the next ones, and decoded pictures are most of
/// what the compositor allocates: without this, dropping them frees nothing
/// anyone else can use.
pub fn release_freed() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // Safety: malloc_trim only releases free memory.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// What follows a blob's hash in the name of a tinted copy of it.
const TINT_MARK: &str = "#tint=";
/// The largest picture, in pixels, a tinted copy is made of: masks are icons.
pub const MAX_TINTED: u32 = 512 * 512;

/// The name of blob `blob`'s picture drawn all in `tint`, as opaque as the
/// picture is at each point (a CSS mask): a picture of its own to whatever
/// keeps pictures by name, made from the blob's with [`tinted`].
pub fn tinted_blob(blob: &str, tint: [u8; 4]) -> String {
    let [r, g, b, a] = tint;
    format!("{blob}{TINT_MARK}{r:02x}{g:02x}{b:02x}{a:02x}")
}

/// The blob and the tint a [`tinted_blob`] name is made of.
pub fn tint_of(name: &str) -> Option<(&str, [u8; 4])> {
    let (blob, hex) = name.split_once(TINT_MARK)?;
    let c = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 8)?;
    Some((blob, c.to_be_bytes()))
}

/// `image` with every pixel `tint`'s colour, as opaque as it was (times the
/// tint's own alpha). None for one too big to be an icon.
pub fn tinted(image: &Image, tint: [u8; 4]) -> Option<Image> {
    if image.width.saturating_mul(image.height) > MAX_TINTED {
        return None;
    }
    let [r, g, b, a] = tint;
    let rgba = image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [r, g, b, (u16::from(p[3]) * u16::from(a) / 255) as u8])
        .collect();
    Some(Image { width: image.width, height: image.height, rgba })
}

/// Largest image side the compositor shows.
pub const MAX_SIDE: u32 = 4096;
/// Largest blob it reads as an image.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Pixels decoded from a blob, and whether the same blob could be decoded bigger
/// (a JPEG scaled down while decoding to the size it's shown at).
pub struct Decoded {
    pub image: Arc<Image>,
    /// The picture's own size, upright: what it would decode to whole.
    pub natural: (u32, u32),
    pub can_grow: bool,
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8, 0xff])
}

/// Decode a PNG or a JPEG, told apart by their first bytes, whole (or as big as
/// [`MAX_SIDE`] allows).
pub fn decode(bytes: &[u8]) -> Result<Arc<Image>, String> {
    decode_for(bytes, None).map(|d| d.image)
}

/// Decode a PNG or a JPEG to show at `need` pixels (width and height, upright),
/// or as big as it can be if `None`. A JPEG is scaled down while decoding, by
/// the most (a half, a quarter or an eighth) that still covers `need`; a PNG
/// always decodes whole.
pub fn decode_for(bytes: &[u8], need: Option<(u32, u32)>) -> Result<Decoded, String> {
    if is_jpeg(bytes) {
        decode_jpeg_for(bytes, need)
    } else {
        let image = decode_png(bytes)?;
        let natural = (image.width, image.height);
        Ok(Decoded { image, natural, can_grow: false })
    }
}

/// A PNG's or a JPEG's size, upright (a sideways photo's EXIF swaps it), from its
/// header alone: what layout needs before the pixels are decoded. An error for
/// one that couldn't be shown.
pub fn natural_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let (w, h) = if is_jpeg(bytes) {
        let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
        decoder.read_info().map_err(|e| format!("not a JPEG: {e}"))?;
        let info = decoder.info().ok_or("the JPEG has no size")?;
        let (w, h) = (u32::from(info.width), u32::from(info.height));
        if w.max(h).div_ceil(8) > MAX_SIDE {
            return Err(format!("{w}x{h} is too big (at most {} on a side)", MAX_SIDE * 8));
        }
        if decoder.exif_data().map_or(1, exif_orientation) >= 5 { (h, w) } else { (w, h) }
    } else {
        let reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .map_err(|e| format!("not a PNG: {e}"))?;
        let (w, h) = (reader.info().width, reader.info().height);
        if w > MAX_SIDE || h > MAX_SIDE {
            return Err(format!("{w}x{h} is too big (at most {MAX_SIDE} on a side)"));
        }
        (w, h)
    };
    if w == 0 || h == 0 {
        return Err("the image is empty".into());
    }
    Ok((w, h))
}

/// Decode a JPEG (baseline or progressive; grey, colour or CMYK) into RGBA, whole
/// or as big as [`MAX_SIDE`] allows.
pub fn decode_jpeg(bytes: &[u8]) -> Result<Arc<Image>, String> {
    decode_jpeg_for(bytes, None).map(|d| d.image)
}

/// The JPEG scale (1, 2, 4 or 8) to decode a `w` by `h` picture at, to cover
/// `need` (as stored, not turned): the largest that still covers it, but no
/// smaller a reduction than [`MAX_SIDE`] needs. Returns it and that least one;
/// None if even an eighth is too big.
fn jpeg_factor(w: u32, h: u32, need: Option<(u32, u32)>) -> Option<(u32, u32)> {
    let fits = [1, 2, 4, 8].into_iter().find(|f| w.max(h).div_ceil(*f) <= MAX_SIDE)?;
    let covers = need.map_or(fits, |(nw, nh)| {
        [8, 4, 2, 1].into_iter().find(|f| w.div_ceil(*f) >= nw && h.div_ceil(*f) >= nh).unwrap_or(1)
    });
    Some((covers.max(fits), fits))
}

/// Decode a JPEG to show at `need` (see [`decode_for`]). One bigger than
/// `MAX_SIDE` is scaled down by a power of two while decoding, which JPEG does
/// cheaply, rather than refused: a camera's photo or an oversized cover still
/// shows. It's turned upright as its EXIF orientation says.
fn decode_jpeg_for(bytes: &[u8], need: Option<(u32, u32)>) -> Result<Decoded, String> {
    use jpeg_decoder::{Decoder, PixelFormat};
    let mut decoder = Decoder::new(std::io::Cursor::new(bytes));
    decoder.read_info().map_err(|e| format!("not a JPEG: {e}"))?;
    let info = decoder.info().ok_or("the JPEG has no size")?;
    let orientation = decoder.exif_data().map_or(1, exif_orientation);
    let (mut w, mut h) = (u32::from(info.width), u32::from(info.height));
    if w == 0 || h == 0 {
        return Err("the JPEG is empty".into());
    }
    let sideways = orientation >= 5;
    let natural = if sideways { (h, w) } else { (w, h) };
    // `need` is upright; the decoder scales the picture as stored.
    let need = need.map(|(nw, nh)| if sideways { (nh, nw) } else { (nw, nh) });
    let Some((factor, fits)) = jpeg_factor(w, h, need) else {
        return Err(format!("{w}x{h} is too big (at most {} on a side)", MAX_SIDE * 8));
    };
    if factor > 1 {
        let (sw, sh) = decoder
            .scale(w.div_ceil(factor) as u16, h.div_ceil(factor) as u16)
            .map_err(|e| format!("scaling: {e}"))?;
        (w, h) = (u32::from(sw), u32::from(sh));
    }
    let data = decoder.decode().map_err(|e| format!("decoding: {e}"))?;
    let rgba: Vec<u8> = match info.pixel_format {
        PixelFormat::RGB24 => data.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        PixelFormat::L8 => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        // Big-endian 16-bit grey: the high byte is near enough.
        PixelFormat::L16 => data.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], 255]).collect(),
        // As the decoder gives it (Adobe's inverted CMYK, the usual kind): each
        // colour is its channel times K.
        PixelFormat::CMYK32 => data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let k = u16::from(p[3]);
                let c = |v: u8| (u16::from(v) * k / 255) as u8;
                [c(p[0]), c(p[1]), c(p[2]), 255]
            })
            .collect(),
    };
    if rgba.len() != (w * h) as usize * 4 {
        return Err("the image's data is the wrong size".into());
    }
    let image = Arc::new(orient(Image { width: w, height: h, rgba }, orientation));
    Ok(Decoded { image, natural, can_grow: factor > fits })
}

/// The orientation EXIF data (from its TIFF header on) gives a photo: 1 to 8 as
/// TIFF numbers them, 1 (upright) when it doesn't say or can't be read.
pub fn exif_orientation(tiff: &[u8]) -> u16 {
    const ORIENTATION: u16 = 0x0112;
    const SHORT: u16 = 3;
    let big = match tiff.get(..2) {
        Some(b"MM") => true,
        Some(b"II") => false,
        _ => return 1,
    };
    let u16_at = |at: usize| {
        tiff.get(at..at + 2)
            .map(|b| if big { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) })
    };
    let u32_at = |at: usize| {
        tiff.get(at..at + 4).map(|b| {
            let b = [b[0], b[1], b[2], b[3]];
            if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
        })
    };
    if u16_at(2) != Some(42) {
        return 1;
    }
    let Some(ifd) = u32_at(4).map(|o| o as usize) else { return 1 };
    let count = u16_at(ifd).unwrap_or(0) as usize;
    (0..count)
        .map(|i| ifd + 2 + i * 12)
        .find(|&e| u16_at(e) == Some(ORIENTATION) && u16_at(e + 2) == Some(SHORT))
        .and_then(|e| u16_at(e + 8))
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1)
}

/// `img` turned and flipped as EXIF `orientation` says, so it shows upright:
/// 2 mirrored, 3 turned half round, 4 flipped, 5 transposed, 6 turned a quarter
/// clockwise, 7 transversed, 8 turned a quarter anticlockwise.
pub fn orient(img: Image, orientation: u16) -> Image {
    if !(2..=8).contains(&orientation) {
        return img;
    }
    let (w, h) = (img.width as usize, img.height as usize);
    let sideways = orientation >= 5;
    let (ow, oh) = if sideways { (h, w) } else { (w, h) };
    let mut rgba = vec![0; img.rgba.len()];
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
            rgba[to..to + 4].copy_from_slice(&img.rgba[from..from + 4]);
        }
    }
    Image { width: ow as u32, height: oh as u32, rgba }
}

/// Decode a PNG of any color type and bit depth into RGBA.
pub fn decode_png(bytes: &[u8]) -> Result<Arc<Image>, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("not a PNG: {e}"))?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("{w}x{h} is too big (at most {MAX_SIDE} on a side)"));
    }
    let size = reader.output_buffer_size().ok_or("the image's size overflows")?;
    let mut buf = vec![0; size];
    let frame = reader.next_frame(&mut buf).map_err(|e| format!("decoding: {e}"))?;
    let data = &buf[..frame.buffer_size()];
    let pixels = (w * h) as usize;
    let rgba = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => {
            data.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()
        }
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("a palette image wasn't expanded".into()),
    };
    if rgba.len() != pixels * 4 {
        return Err("the image's data is the wrong size".into());
    }
    Ok(Arc::new(Image { width: w, height: h, rgba }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(data).unwrap();
        out
    }

    #[test]
    fn pngs_of_each_color_type_decode_to_rgba() {
        let rgb = decode_png(&encode(2, 1, png::ColorType::Rgb, &[255, 0, 0, 0, 255, 0])).unwrap();
        assert_eq!((rgb.width, rgb.height), (2, 1));
        assert_eq!(rgb.rgba, [255, 0, 0, 255, 0, 255, 0, 255]);
        let gray = decode_png(&encode(1, 1, png::ColorType::Grayscale, &[7])).unwrap();
        assert_eq!(gray.rgba, [7, 7, 7, 255]);
        let rgba = decode_png(&encode(1, 1, png::ColorType::Rgba, &[1, 2, 3, 4])).unwrap();
        assert_eq!(rgba.rgba, [1, 2, 3, 4]);
        assert!(decode_png(b"not a png").is_err());
    }

    /// The colour of pixel (`x`, `y`).
    fn at(img: &Image, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.width + x) * 4) as usize;
        img.rgba[i..i + 4].try_into().unwrap()
    }

    /// Whether `got` is within JPEG's loss of `want`.
    fn near(got: [u8; 4], want: [u8; 3]) -> bool {
        got[3] == 255 && got.iter().zip(want).all(|(&g, w)| g.abs_diff(w) <= 24)
    }

    // The fixtures are a 32x16 picture, red on the left and blue on the right, in
    // colour and in grey, and the same 8200x16 (made on a Mac with sips).
    const COLOR: &[u8] = include_bytes!("../testdata/color.jpg");
    const GRAY: &[u8] = include_bytes!("../testdata/gray.jpg");
    const WIDE: &[u8] = include_bytes!("../testdata/wide.jpg");

    #[test]
    fn jpegs_decode_to_rgba() {
        let img = decode(COLOR).unwrap();
        assert_eq!((img.width, img.height), (32, 16));
        assert!(near(at(&img, 3, 8), [255, 0, 0]), "red: {:?}", at(&img, 3, 8));
        assert!(near(at(&img, 28, 8), [0, 0, 255]), "blue: {:?}", at(&img, 28, 8));
        let gray = decode(GRAY).unwrap();
        assert_eq!((gray.width, gray.height), (32, 16));
        let [r, g, b, a] = at(&gray, 3, 8);
        assert!(r == g && g == b && a == 255, "grey: {:?}", [r, g, b, a]);
        assert!(r.abs_diff(at(&gray, 28, 8)[0]) > 20, "red and blue are different greys");
    }

    /// `jpeg` with an EXIF block saying `orientation`, as cameras write it
    /// (big-endian if `big`).
    fn with_orientation(jpeg: &[u8], orientation: u16, big: bool) -> Vec<u8> {
        let u16b = |v: u16| if big { v.to_be_bytes() } else { v.to_le_bytes() };
        let u32b = |v: u32| if big { v.to_be_bytes() } else { v.to_le_bytes() };
        let mut tiff: Vec<u8> = if big { b"MM".to_vec() } else { b"II".to_vec() };
        tiff.extend(u16b(42));
        tiff.extend(u32b(8));
        tiff.extend(u16b(2)); // two entries: something else first
        for (tag, value) in [(0x010f_u16, 0_u16), (0x0112, orientation)] {
            tiff.extend(u16b(tag));
            tiff.extend(u16b(3));
            tiff.extend(u32b(1));
            tiff.extend(u16b(value));
            tiff.extend([0, 0]);
        }
        tiff.extend(u32b(0));
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(tiff);
        let mut out = vec![0xff, 0xd8, 0xff, 0xe1];
        out.extend(((app1.len() + 2) as u16).to_be_bytes());
        out.extend(app1);
        // The rest, without any EXIF it had (the decoder keeps the last).
        let mut at = 2;
        while jpeg[at] == 0xff && jpeg[at + 1] != 0xda {
            let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
            if jpeg[at + 1] != 0xe1 {
                out.extend(&jpeg[at..at + 2 + len]);
            }
            at += 2 + len;
        }
        out.extend(&jpeg[at..]);
        out
    }

    #[test]
    fn photos_are_turned_upright_as_their_exif_says() {
        // COLOR is red on the left, blue on the right.
        let red = [255, 0, 0];
        // Orientation, the size it shows at, and where the red half is.
        type Point = (u32, u32);
        let cases: [(u16, Point, Point); 8] = [
            (1, (32, 16), (3, 8)),
            (2, (32, 16), (28, 8)),
            (3, (32, 16), (28, 8)),
            (4, (32, 16), (3, 8)),
            (5, (16, 32), (8, 3)),
            (6, (16, 32), (8, 3)),
            (7, (16, 32), (8, 28)),
            (8, (16, 32), (8, 28)),
        ];
        for (o, size, red_at) in cases {
            for big in [false, true] {
                let img = decode(&with_orientation(COLOR, o, big)).unwrap();
                assert_eq!((img.width, img.height), size, "orientation {o}");
                assert!(near(at(&img, red_at.0, red_at.1), red), "orientation {o}: red at {red_at:?}");
            }
        }
        // Flips and turns that look alike on two colours, told apart on a 2x2.
        let px = |rgba: &[u8]| rgba.chunks(4).map(|p| p[0]).collect::<Vec<_>>();
        let img = || Image {
            width: 2,
            height: 2,
            rgba: [1, 2, 3, 4].iter().flat_map(|&v| [v, 0, 0, 255]).collect(),
        };
        assert_eq!(px(&orient(img(), 4).rgba), [3, 4, 1, 2], "flipped top to bottom");
        assert_eq!(px(&orient(img(), 3).rgba), [4, 3, 2, 1], "half round");
        assert_eq!(px(&orient(img(), 5).rgba), [1, 3, 2, 4], "transposed");
        assert_eq!(px(&orient(img(), 6).rgba), [3, 1, 4, 2], "a quarter clockwise");
        assert_eq!(px(&orient(img(), 7).rgba), [4, 2, 3, 1], "transversed");
        assert_eq!(px(&orient(img(), 8).rgba), [2, 4, 1, 3], "a quarter anticlockwise");
    }

    #[test]
    fn exif_that_says_nothing_sensible_leaves_a_photo_upright() {
        assert_eq!(exif_orientation(b""), 1);
        assert_eq!(exif_orientation(b"XX\0\x2a\0\0\0\x08"), 1, "not a TIFF header");
        assert_eq!(exif_orientation(b"II\x2a\0\xff\xff\0\0"), 1, "IFD past the end");
        let mut cut = with_orientation(COLOR, 6, false);
        cut.truncate(30); // inside the IFD
        assert_eq!(exif_orientation(&cut[12..]), 1);
        let img = decode(&with_orientation(COLOR, 9, false)).unwrap();
        assert_eq!((img.width, img.height), (32, 16), "no orientation 9");
    }

    #[test]
    fn a_jpeg_too_big_to_show_is_scaled_down_while_decoding() {
        let img = decode(WIDE).unwrap();
        // 8200 / 2 is still over 4096; a quarter fits.
        assert_eq!((img.width, img.height), (2050, 4));
        assert!(near(at(&img, 10, 2), [255, 0, 0]));
        assert!(near(at(&img, 2040, 2), [0, 0, 255]));
    }

    #[test]
    fn a_jpeg_decodes_only_as_big_as_it_is_shown() {
        let decoded = |need| {
            let d = decode_for(COLOR, need).unwrap();
            (d.image.width, d.image.height, d.can_grow)
        };
        // COLOR is 32x16: an eighth, a quarter, a half, whole.
        assert_eq!(decoded(Some((4, 2))), (4, 2, true));
        assert_eq!(decoded(Some((5, 2))), (8, 4, true), "the smallest that still covers it");
        assert_eq!(decoded(Some((16, 1))), (16, 8, true));
        assert_eq!(decoded(Some((17, 8))), (32, 16, false), "whole: it can't get bigger");
        assert_eq!(decoded(Some((999, 999))), (32, 16, false));
        assert_eq!(decoded(None), (32, 16, false));
        let small = decode_for(COLOR, Some((4, 2))).unwrap();
        assert_eq!(small.natural, (32, 16), "its own size, however small it decoded");
        assert!(near(at(&small.image, 0, 1), [255, 0, 0]) && near(at(&small.image, 3, 1), [0, 0, 255]));
        // A sideways photo's need is upright: it shows 16x32.
        let turned = decode_for(&with_orientation(COLOR, 6, false), Some((2, 4))).unwrap();
        assert_eq!((turned.image.width, turned.image.height, turned.natural), (2, 4, (16, 32)));
        // Too big to show whole, it's as big as MAX_SIDE allows, and no bigger.
        let wide = decode_for(WIDE, None).unwrap();
        assert_eq!((wide.image.width, wide.can_grow, wide.natural), (2050, false, (8200, 16)));
        let wide = decode_for(WIDE, Some((1000, 2))).unwrap();
        assert_eq!((wide.image.width, wide.can_grow), (1025, true));
        // A PNG decodes whole.
        let png = decode_for(&encode(3, 2, png::ColorType::Grayscale, &[1; 6]), Some((1, 1))).unwrap();
        assert_eq!((png.image.width, png.can_grow), (3, false));
    }

    #[test]
    fn an_images_size_comes_from_its_header() {
        assert_eq!(natural_size(COLOR), Ok((32, 16)));
        assert_eq!(natural_size(&with_orientation(COLOR, 6, false)), Ok((16, 32)), "upright");
        assert_eq!(natural_size(&with_orientation(COLOR, 3, true)), Ok((32, 16)));
        assert_eq!(natural_size(WIDE), Ok((8200, 16)));
        assert_eq!(natural_size(&encode(3, 2, png::ColorType::Rgb, &[0; 18])), Ok((3, 2)));
        assert!(natural_size(b"junk").is_err());
        assert!(natural_size(&[0xff, 0xd8, 0xff, 0xe0, 0, 0]).is_err());
        let big = encode(MAX_SIDE + 1, 1, png::ColorType::Grayscale, &vec![0; MAX_SIDE as usize + 1]);
        assert!(natural_size(&big).is_err(), "a PNG too big to show");
    }

    #[test]
    fn decode_tells_jpeg_from_png_and_refuses_neither() {
        assert!(decode(&encode(1, 1, png::ColorType::Grayscale, &[7])).is_ok());
        assert!(decode(&COLOR[..COLOR.len() / 2]).is_err(), "a cut-off JPEG");
        assert!(decode(&[0xff, 0xd8, 0xff, 0xe0, 0, 0]).is_err());
        assert!(decode(b"").is_err());
    }
}

#[cfg(test)]
mod tint_tests {
    use super::*;

    #[test]
    fn a_tinted_copy_has_a_name_of_its_own_that_says_what_its_made_of() {
        let name = tinted_blob("abc123", [0x33, 0x66, 0xcc, 0xff]);
        assert_eq!(name, "abc123#tint=3366ccff");
        assert_eq!(tint_of(&name), Some(("abc123", [0x33, 0x66, 0xcc, 0xff])));
        assert_eq!(tint_of("abc123"), None, "a plain blob");
        assert_eq!(tint_of("abc123#tint=zz"), None);
        assert_ne!(name, tinted_blob("abc123", [0, 0, 0, 0xff]), "another colour, another picture");
    }

    #[test]
    fn a_tinted_copy_is_all_one_colour_as_opaque_as_the_picture_was() {
        // Red, half see-through green, and nothing.
        let mask = Image { width: 3, height: 1, rgba: vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0] };
        let blue = tinted(&mask, [0x33, 0x66, 0xcc, 255]).unwrap();
        assert_eq!((blue.width, blue.height), (3, 1));
        assert_eq!(blue.rgba, [0x33, 0x66, 0xcc, 255, 0x33, 0x66, 0xcc, 128, 0x33, 0x66, 0xcc, 0]);
        // A see-through tint fades it all.
        assert_eq!(tinted(&mask, [0, 0, 0, 128]).unwrap().rgba[3..8], [128, 0, 0, 0, 64]);
        // Too big to be an icon.
        let big = Image { width: 1024, height: 1024, rgba: Vec::new() };
        assert_eq!(tinted(&big, [0, 0, 0, 255]), None);
    }
}
