//! Emoji on the GPU: in colour, with clean edges, and what happens to them in
//! text drawn from its outlines, which they don't have.

use compositor::headless::{Image, render};
use compositor::scene::{Align, Dash, DrawList, Layer, QuadItem, Rect, Rgba, TextItem};
use compositor::style::Font;
use compositor::transform::Affine;

const W: u32 = 400;
const H: u32 = 400;

/// `text` at `size` on `background`, or nothing where there's no GPU.
fn draw(text: &str, size: f32, background: Rgba, transform: Option<Affine>) -> Option<Image> {
    let rect = Rect { x: 0.0, y: 0.0, w: W as f32, h: H as f32 };
    let ground = QuadItem {
        rect,
        color: background,
        border_color: background,
        border_width: 0.0,
        radius: 0.0,
        clip: rect,
        gradient: None,
        blur: 0.0,
        border_gradient: None,
        square: 0,
        inset: None,
        corners: None,
        dash: Dash::default(),
    };
    let text = TextItem {
        node: 1,
        slot: 0,
        text: text.into(),
        font: Font { size, ..Font::default() },
        color: Rgba([128, 128, 128, 255]),
        align: Align::Left,
        icon: None,
        truncate: false,
        highlight: None,
        runs: None,
        stroke: None,
        effects: None,
        fill: None,
        rect,
        clip: rect,
    };
    let ground = Layer { quads: vec![ground], ..Layer::default() };
    let text = Layer { key: (1, 0), texts: vec![text], transform, ..Layer::default() };
    let list = DrawList { layers: vec![ground, text], ..DrawList::default() };
    match render(&list, W, H, 1.0) {
        Ok(image) => Some(image),
        Err(e) => {
            eprintln!("no GPU adapter ({e}): skipped");
            None
        }
    }
}

fn pixels(image: &Image) -> impl Iterator<Item = [i32; 3]> + '_ {
    image.pixels.chunks(4).map(|p| [p[0].into(), p[1].into(), p[2].into()])
}

const WHITE: Rgba = Rgba([255, 255, 255, 255]);
const BLACK: Rgba = Rgba([0, 0, 0, 255]);

/// The font's transparent pixels are green: scaled without regard to their alpha,
/// they'd show at every edge.
#[test]
fn a_red_heart_has_no_green_edge() {
    for background in [WHITE, BLACK] {
        for size in [14.0, 20.0, 33.0, 109.0, 200.0] {
            let Some(image) = draw("❤️", size, background, None) else { return };
            let red = pixels(&image).filter(|[r, g, _]| r - g > 100).count();
            assert!(red as f32 > size * size * 0.4, "{size}: {red} red pixels");
            let green = pixels(&image).filter(|[r, g, _]| g - r > 2).count();
            assert_eq!(green, 0, "at {size} on {background:?}");
        }
    }
}

#[test]
fn text_drawn_from_its_outlines_leaves_a_gap_for_an_emoji() {
    let turned = Affine { a: 0.9, b: 0.1, c: -0.1, d: 0.9, e: 40.0, f: 10.0 };
    for (size, transform) in [(260.0, None), (40.0, Some(turned))] {
        let Some(image) = draw("❤️", size, WHITE, transform) else { return };
        assert!(pixels(&image).all(|p| p == [255; 3]), "nothing drawn at {size}");
        // The letter after it is, past the gap.
        let image = draw("❤️l", size, WHITE, transform).unwrap();
        let first = (0..W).find(|&x| (0..H).any(|y| image.pixel(x, y)[0] < 200)).expect("the l");
        assert!(first as f32 > size, "{first}");
    }
}
