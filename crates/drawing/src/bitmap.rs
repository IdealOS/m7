//! A page as pixels, in a JPEG or a PNG: its SVG, drawn here.

use jpeg_encoder::{ColorType, Encoder};
use resvg::{tiny_skia, usvg};

use crate::Page;

/// The most pixels along a side.
pub const MOST: f64 = 4096.0;
/// Of 100: a photo's grain survives, at about a sixth of a PNG's size.
const QUALITY: u8 = 92;

/// `page` as a JPEG, a pixel to a unit. What nothing is drawn on is white, as a JPEG
/// can't be seen through.
pub fn jpeg(page: &Page) -> Result<Vec<u8>, String> {
    let map = drawn(page, tiny_skia::Color::WHITE)?;
    let mut out = Vec::new();
    // On white nothing's see-through, so its colours are as they are, alpha or not.
    // `drawn` keeps the sides well under 65,536.
    Encoder::new(&mut out, QUALITY)
        .encode(map.data(), map.width() as u16, map.height() as u16, ColorType::Rgba)
        .map_err(|e| format!("encoding it: {e}"))?;
    Ok(out)
}

/// `page` as a PNG, a pixel to a unit: every pixel as it was drawn, and what nothing is
/// drawn on see-through.
pub fn png(page: &Page) -> Result<Vec<u8>, String> {
    let map = drawn(page, tiny_skia::Color::TRANSPARENT)?;
    let (w, h) = (map.width(), map.height());
    let rgba = map.take_demultiplied();
    // Most pictures can't be seen through, and are a quarter smaller to pack without alpha.
    let solid = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let (color, data) = if solid {
        (png::ColorType::Rgb, rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect())
    } else {
        (png::ColorType::Rgba, rgba)
    };
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(color);
    e.set_depth(png::BitDepth::Eight);
    e.write_header()
        .and_then(|mut to| to.write_image_data(&data))
        .map_err(|e| format!("encoding it: {e}"))?;
    Ok(out)
}

/// `page` over `under`, a pixel to a unit.
fn drawn(page: &Page, under: tiny_skia::Color) -> Result<tiny_skia::Pixmap, String> {
    let (w, h) = (page.width.round(), page.height.round());
    if !(1.0..=MOST).contains(&w) || !(1.0..=MOST).contains(&h) {
        return Err(format!("the canvas is {w} by {h}, and a picture is at most {MOST} each way"));
    }
    let svg = crate::svg(page, "");
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .map_err(|e| format!("drawing it: {e}"))?;
    let mut map = tiny_skia::Pixmap::new(w as u32, h as u32).ok_or("a canvas with no size")?;
    map.fill(under);
    let fit = tiny_skia::Transform::from_scale(w as f32 / page.width as f32, h as f32 / page.height as f32);
    resvg::render(&tree, fit, &mut map.as_mut());
    Ok(map)
}
