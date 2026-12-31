//! A page as a JPEG: its SVG, drawn here.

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
    let (w, h) = (page.width.round(), page.height.round());
    if !(1.0..=MOST).contains(&w) || !(1.0..=MOST).contains(&h) {
        return Err(format!("the canvas is {w} by {h}, and a JPEG is at most {MOST} each way"));
    }
    let svg = crate::svg(page, "");
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .map_err(|e| format!("drawing it: {e}"))?;
    let mut map = tiny_skia::Pixmap::new(w as u32, h as u32).ok_or("a canvas with no size")?;
    map.fill(tiny_skia::Color::WHITE);
    let fit = tiny_skia::Transform::from_scale(w as f32 / page.width as f32, h as f32 / page.height as f32);
    resvg::render(&tree, fit, &mut map.as_mut());
    let mut out = Vec::new();
    // On white nothing's see-through, so its colours are as they are, alpha or not.
    Encoder::new(&mut out, QUALITY)
        .encode(map.data(), w as u16, h as u16, ColorType::Rgba)
        .map_err(|e| format!("encoding it: {e}"))?;
    Ok(out)
}
