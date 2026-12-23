//! The pictures a page carries in itself: `data:` pictures, and its drawings
//! (`<svg>` in the page), which the sandboxed worker draws as PNGs
//! ([`draw`]). The service takes them out of the tree ([`take`]) to keep as
//! blobs, and names each in its place.

use simplehtml::{Doc, Image, ImageSrc, Kind};

/// The most markup of drawings a page keeps, in bytes: past it a drawing is
/// its label.
pub const MAX_SVG_BYTES: usize = 512 * 1024;

/// The most pictures a page carries in itself, each once.
pub const MAX_EMBEDDED: usize = 64;

/// The most they are together, in bytes: they're part of the worker's answer.
pub const MAX_EMBEDDED_BYTES: usize = 1024 * 1024;

/// Drawings are drawn for a screen with this many pixels per CSS pixel, so
/// small icons stay sharp.
const SCALE: f32 = 2.0;

/// A drawing as a PNG in base64, and its own width and height.
type Drawn = (String, u32, u32);

/// Draw `doc`'s drawings: each becomes a PNG in the tree, and one that can't
/// be drawn, or is one too many, a picture with no source (its label shows).
pub fn draw(doc: &mut Doc) {
    let mut drawn: Vec<(String, Option<Drawn>)> = Vec::new();
    let mut room = MAX_EMBEDDED_BYTES;
    for node in &mut doc.nodes {
        let Kind::Image(Image { src, width, height, .. }) = &mut node.kind else { continue };
        let ImageSrc::Svg(markup) = src else { continue };
        let png = match drawn.iter().find(|(m, _)| m == markup) {
            Some((_, png)) => png.clone(),
            None => {
                let png = (drawn.len() < MAX_EMBEDDED)
                    .then(|| crate::svg::png_at(markup, SCALE))
                    .flatten()
                    .filter(|(png, ..)| png.len() <= room)
                    .map(|(png, w, h)| {
                        room -= png.len();
                        (base64(&png), w, h)
                    });
                drawn.push((std::mem::take(markup), png.clone()));
                png
            }
        };
        *src = match png {
            Some((base64, w, h)) => {
                // One with no size of its own is as big as it was drawn.
                if width.is_none() && height.is_none() {
                    (*width, *height) = (Some(w), Some(h));
                }
                ImageSrc::Data { mime: "image/png".into(), base64 }
            }
            None => ImageSrc::None,
        };
    }
}

/// Take the pictures `doc` carries in itself out of it: each is named in its
/// place (`embedded:0`, …) and answered with its name, checked as any picture
/// is. One that isn't a picture the compositor draws is left with no source.
pub fn take(doc: &mut Doc) -> Vec<(String, Vec<u8>)> {
    let mut seen: Vec<(String, Option<String>)> = Vec::new();
    let mut out = Vec::new();
    let mut room = MAX_EMBEDDED_BYTES;
    for node in &mut doc.nodes {
        let Kind::Image(Image { src, .. }) = &mut node.kind else { continue };
        let ImageSrc::Data { base64, .. } = src else { continue };
        let name = match seen.iter().find(|(b, _)| b == base64) {
            Some((_, name)) => name.clone(),
            None => {
                let bytes = (out.len() < MAX_EMBEDDED && base64.len() / 4 * 3 <= room)
                    .then(|| unbase64(base64))
                    .flatten()
                    .filter(|bytes| webimage::check(bytes).is_ok());
                let name = bytes.map(|bytes| {
                    room -= bytes.len();
                    let name = format!("embedded:{}", out.len());
                    out.push((name.clone(), bytes));
                    name
                });
                seen.push((std::mem::take(base64), name.clone()));
                name
            }
        };
        *src = name.map_or(ImageSrc::None, ImageSrc::Relative);
    }
    out
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The bytes of `text`, base64 as pages write it (white space anywhere, with
/// or without padding); `None` if it isn't.
fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\t' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        n = n << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pictures(doc: &Doc) -> Vec<&Image> {
        doc.nodes.iter().filter_map(|n| if let Kind::Image(i) = &n.kind { Some(i) } else { None }).collect()
    }

    fn page(html: &str) -> Doc {
        let limits = simplehtml::Limits {
            inline_svg: MAX_SVG_BYTES,
            ..simplehtml::Limits::of(simplehtml::Profile::Web)
        };
        simplehtml::normalize_web(html, None, &limits)
    }

    #[test]
    fn base64_goes_both_ways() {
        for bytes in [&b""[..], b"a", b"ab", b"abc", b"\x00\xff\x10\x80\x7f"] {
            assert_eq!(unbase64(&base64(bytes)).as_deref(), Some(bytes));
        }
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(unbase64("YW\n I").as_deref(), Some(&b"ab"[..]), "split over lines, no padding");
        assert_eq!(unbase64("a!b"), None);
    }

    #[test]
    fn a_pages_drawings_are_drawn_and_taken_out_of_it() {
        let star = "<svg width=12 height=10 viewBox='0 0 12 10'><path d='M0 0h12v10z'/></svg>";
        let mut doc = page(&format!(
            "<style>p {{ color: #0000ff }} .i {{ fill: currentColor }}</style>\
             <p>{star}{star}<svg class=i viewBox='0 0 8 8'><circle cx=4 cy=4 r=4 /></svg>\
             <svg aria-label=Nothing width=5 height=5></svg><svg>&</svg></p>"
        ));
        draw(&mut doc);
        doc.validate(&simplehtml::Limits::of(simplehtml::Profile::Web)).expect("no drawing left as markup");
        let taken = take(&mut doc);
        let srcs: Vec<_> = pictures(&doc).iter().map(|i| (i.src.clone(), i.width, i.height)).collect();
        let named = |n: usize| ImageSrc::Relative(format!("embedded:{n}"));
        assert_eq!(
            srcs,
            [
                // The same drawing twice is one picture.
                (named(0), Some(12), Some(10)),
                (named(0), Some(12), Some(10)),
                (named(1), Some(8), Some(8)),
                // Nothing to draw: its label.
                (ImageSrc::None, Some(5), Some(5)),
                (ImageSrc::None, None, None),
            ]
        );
        assert_eq!(taken.len(), 2);
        // Twice the size, for a sharp icon.
        let size = |png: &[u8]| webimage::check(png).map(|c| (c.width, c.height)).unwrap();
        assert_eq!((size(&taken[0].1), size(&taken[1].1)), ((24, 20), (16, 16)));
        // In the colour of the text around it.
        let mut pixels = png::Decoder::new(std::io::Cursor::new(&taken[1].1[..])).read_info().unwrap();
        let mut buf = vec![0; pixels.output_buffer_size().unwrap()];
        pixels.next_frame(&mut buf).unwrap();
        let middle = (8 * 16 + 8) * 4;
        assert_eq!(buf[middle..middle + 4], [0, 0, 255, 255]);
    }

    #[test]
    fn a_pages_data_pictures_are_taken_out_too() {
        let png = crate::svg::png(
            "<svg xmlns='http://www.w3.org/2000/svg' width='3' height='3'><rect width='3' height='3'/></svg>",
        )
        .unwrap();
        let data = format!("data:image/png;base64,{}", base64(&png));
        let mut doc = page(&format!(
            "<p><img src='{data}'><img src='{data}'><img src='data:image/png;base64,AAAA'><img src='https://a.example/b.png'></p>"
        ));
        let taken = take(&mut doc);
        assert_eq!(taken, [("embedded:0".to_string(), png)]);
        let srcs: Vec<_> = pictures(&doc).iter().map(|i| i.src.clone()).collect();
        let named = ImageSrc::Relative("embedded:0".into());
        assert_eq!(
            srcs,
            [named.clone(), named, ImageSrc::None, ImageSrc::Remote("https://a.example/b.png".into())]
        );
    }

    #[test]
    fn no_more_is_carried_than_allowed() {
        let many: String = (0..MAX_EMBEDDED + 5)
            .map(|i| format!("<svg width=80 height=2><rect width={} height=2 /></svg>", i + 1))
            .collect();
        let mut doc = page(&many);
        draw(&mut doc);
        assert_eq!(take(&mut doc).len(), MAX_EMBEDDED);
        assert_eq!(pictures(&doc).iter().filter(|i| i.src == ImageSrc::None).count(), 5);
    }
}
