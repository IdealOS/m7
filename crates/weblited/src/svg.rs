//! An SVG picture as a PNG, drawn by resvg in the sandboxed worker, so nothing
//! outside it ever reads SVG: the compositor gets a PNG, checked as any other.
//!
//! It's drawn at the size the file gives itself. Text isn't drawn (the worker
//! has no fonts; logos mostly have theirs as shapes), and nothing it refers to
//! outside the file is loaded.

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{ImageHrefResolver, Options, Resolvers, Tree};

/// The longest side drawn, in pixels: a bigger picture is drawn smaller. Small
/// icons often say they're thousands of pixels wide, and a page of those would
/// take much of the compositor's 128 MB of decoded pictures.
pub const MAX_SIDE: f32 = 1024.0;

/// `svg` as a PNG; `None` if it isn't an SVG with a size, or has nothing to draw.
pub fn png(svg: &str) -> Option<Vec<u8>> {
    png_at(svg, 1.0).map(|(png, ..)| png)
}

/// `svg` as a PNG with `density` pixels for each of its own, and its own
/// width and height.
pub fn png_at(svg: &str, density: f32) -> Option<(Vec<u8>, u32, u32)> {
    let nothing = ImageHrefResolver {
        resolve_data: Box::new(|_, _, _, _| None),
        resolve_string: Box::new(|_, _, _| None),
    };
    let tree = Tree::from_str(svg, &Options::default(), &Resolvers { image_href: nothing }).ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let scale = (MAX_SIDE / w.max(h)).min(density);
    let side = |s: f32| (s * scale).round().clamp(1.0, MAX_SIDE) as u32;
    let mut map = Pixmap::new(side(w), side(h))?;
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut map.as_mut());
    if map.data().iter().all(|&b| b == 0) {
        return None;
    }
    let own = |s: f32| s.round().clamp(1.0, 16384.0) as u32;
    Some((map.encode_png().ok()?, own(w), own(h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(attrs: &str, inside: &str) -> String {
        format!(
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' {attrs}>{inside}</svg>"
        )
    }

    fn size(svg: &str) -> Option<(u32, u32)> {
        let c = webimage::check(&png(svg)?).unwrap();
        Some((c.width, c.height))
    }

    #[test]
    fn a_drawing_has_the_size_it_says_up_to_a_limit() {
        let rect = "<rect width='100%' height='100%' fill='red'/>";
        assert_eq!(size(&svg("width='40' height='30'", rect)), Some((40, 30)));
        assert_eq!(size(&svg("viewBox='0 0 24 12'", rect)), Some((24, 12)));
        assert_eq!(size(&svg("width='8192' height='4096'", rect)), Some((1024, 512)));
        // Too thin to see at the most it may be: nothing, and no huge bitmap.
        assert_eq!(size(&svg("width='1e9' height='1'", rect)), None);
        assert_eq!(size(&svg("width='0' height='5'", rect)), None);
        assert_eq!(size("<p>not one</p>"), None);
    }

    #[test]
    fn nothing_outside_the_file_is_loaded() {
        let dir = std::env::temp_dir().join(format!("weblited-svg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inner = dir.join("inner.svg");
        std::fs::write(&inner, svg("width='9' height='9'", "<rect width='9' height='9'/>")).unwrap();
        let path = inner.display();
        for href in [format!("{path}"), format!("file://{path}")] {
            let image = format!("<image xlink:href='{href}' href='{href}' width='9' height='9'/>");
            assert_eq!(size(&svg("width='9' height='9'", &image)), None, "{href} was drawn");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
