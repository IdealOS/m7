//! A JPEG or PNG as a PDF of one page, so a picture is printed as a document is.
//!
//! The page is far bigger than any paper, in the picture's shape: printing shrinks a
//! page that's too big to fit inside the margins, so a picture fills its sheet.

use std::io::Cursor;

/// The page's longer side, in points.
const SIDE: f32 = 14_400.0;
/// The most pixels kept. A bigger JPEG is halved while it's decoded until it fits;
/// this is still 400 dots an inch on Letter paper.
const MAX_PIXELS: u64 = 4096 * 4096;
/// The most pixels a JPEG may have: as many as a photo of 8192 × 12288.
const MAX_JPEG_PIXELS: u64 = 96 * 1024 * 1024;

/// Whether `bytes` begin as a picture [`page`] takes.
pub fn is_picture(bytes: &[u8]) -> bool {
    is_jpeg(bytes) || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8, 0xff])
}

/// Pixels as RGB, and the EXIF orientation to show them by.
struct Pixels {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
    orientation: u16,
}

/// A PDF whose one page is the picture in `bytes`, the right way up.
pub fn page(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let p = if is_jpeg(bytes) { jpeg(bytes)? } else { png(bytes)? };
    if p.width == 0 || p.height == 0 || p.rgb.len() as u64 != u64::from(p.width) * u64::from(p.height) * 3 {
        return Err("the picture is empty or cut short".into());
    }
    let sideways = p.orientation >= 5;
    let (w, h) = if sideways { (p.height, p.width) } else { (p.width, p.height) };
    let scale = SIDE / w.max(h) as f32;
    let (w, h) = ((w as f32 * scale).max(1.0), (h as f32 * scale).max(1.0));
    // Where the unit square an image is drawn in goes on the page (up is up), as TIFF
    // numbers the orientations.
    let [a, b, c, d, e, f] = match p.orientation {
        2 => [-w, 0.0, 0.0, h, w, 0.0],
        3 => [-w, 0.0, 0.0, -h, w, h],
        4 => [w, 0.0, 0.0, -h, 0.0, h],
        5 => [0.0, -h, -w, 0.0, w, h],
        6 => [0.0, -h, w, 0.0, 0.0, h],
        7 => [0.0, h, w, 0.0, 0.0, 0.0],
        8 => [0.0, h, -w, 0.0, w, 0.0],
        _ => [w, 0.0, 0.0, h, 0.0, 0.0],
    };
    let draw = format!("{a} {b} {c} {d} {e} {f} cm /P Do");
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Length {} >>\nstream\n",
        p.width,
        p.height,
        p.rgb.len()
    );
    Ok(crate::write::pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents 4 0 R \
                 /Resources << /XObject << /P 5 0 R >> >> >>"
            )
            .as_bytes(),
            format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()).as_bytes(),
            &[image.as_bytes(), &p.rgb, b"\nendstream"].concat(),
        ],
        "/Root 1 0 R",
    ))
}

fn jpeg(bytes: &[u8]) -> Result<Pixels, String> {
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
    Ok(Pixels { width, height, rgb, orientation })
}

/// The orientation in a photo's EXIF, 1 (upright) if it doesn't say.
fn orientation(tiff: &[u8]) -> u16 {
    let Ok(exif) = exif::Reader::new().read_raw(tiff.to_vec()) else { return 1 };
    exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1) as u16
}

fn png(bytes: &[u8]) -> Result<Pixels, String> {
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
    Ok(Pixels { width, height, rgb, orientation: 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;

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
        let doc = Document::open(page(picture).unwrap()).unwrap();
        assert_eq!(doc.page_count(), 1);
        let (w, h, rgba) = doc.render(0, 40, 40).unwrap();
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
        let doc = Document::open(page(&png).unwrap()).unwrap();
        assert_eq!(doc.page_size(0), Some((14_400.0, 7_200.0)));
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
    fn see_through_parts_show_the_paper() {
        let (.., at) = drawn(&png_of(2, 1, png::ColorType::Rgba, &[0, 0, 0, 0, 0, 0, 255, 255]));
        assert!(near(at(4, 10), [255; 3]) && near(at(35, 10), BLUE));
        let (.., at) = drawn(&png_of(2, 1, png::ColorType::GrayscaleAlpha, &[0, 0, 0, 255]));
        assert!(near(at(4, 10), [255; 3]) && near(at(35, 10), [0; 3]));
    }

    #[test]
    fn what_cant_be_read_is_refused() {
        let png = png_of(2, 1, png::ColorType::Grayscale, &[0, 255]);
        assert!(page(&png[..40]).is_err());
        assert!(page(&jpeg_of(1)[..60]).is_err());
        // A header that says 60000 × 60000.
        let mut big = png;
        big[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        assert!(page(&big).is_err());
    }
}
