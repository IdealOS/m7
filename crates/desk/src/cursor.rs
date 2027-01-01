//! The pointer image. The KMS backend shows it on the display's cursor plane;
//! hosted windows use the system cursor.

/// A classic arrow: `X` is the black outline, `o` the white fill, space is clear.
/// The hotspot is the tip, at the top-left.
const ARROW: [&str; 17] = [
    "X",
    "XX",
    "XoX",
    "XooX",
    "XoooX",
    "XooooX",
    "XoooooX",
    "XooooooX",
    "XoooooooX",
    "XooooooooX",
    "XoooooXXXXX",
    "XooXooX",
    "XoX XooX",
    "XX  XooX",
    "X    XooX",
    "     XooX",
    "      XX",
];

/// A double-headed arrow, left to right; the up-down one is it turned. The hotspot
/// is the middle.
const RESIZE_EW: [&str; 7] = [
    "   X         X   ",
    "  XX         XX  ",
    " XoXXXXXXXXXXXoX ",
    "XoooooooooooooooX",
    " XoXXXXXXXXXXXoX ",
    "  XX         XX  ",
    "   X         X   ",
];

/// An I-beam, over text the pointer can select. The hotspot is the middle.
const TEXT: [&str; 17] = [
    "XXX XXX", "XoooooX", "XXXoXXX", "  XoX  ", "  XoX  ", "  XoX  ", "  XoX  ", "  XoX  ", "  XoX  ",
    "  XoX  ", "  XoX  ", "  XoX  ", "  XoX  ", "  XoX  ", "XXXoXXX", "XoooooX", "XXX XXX",
];

/// A diagonal double-headed arrow, top left to bottom right; the other diagonal
/// is it mirrored. The hotspot is the middle.
const RESIZE_NWSE: [&str; 11] = [
    "XXXXX      ",
    "XoooX      ",
    "XooX       ",
    "XoXoX      ",
    "XX XoX     ",
    "    XoX    ",
    "     XoX XX",
    "      XoXoX",
    "       XooX",
    "      XoooX",
    "      XXXXX",
];

/// An open hand, over a canvas that a drag moves. The hotspot is the middle.
const HAND: [&str; 17] = [
    "       XX        ",
    "   XX XooXXX     ",
    "  XooXXooXooX    ",
    "  XooXXooXooX X  ",
    "   XooXooXooXXoX ",
    "   XooXooXooXooX ",
    " XX XoooooooXooX ",
    "XooXXoooooooooooX",
    "XoooXoooooooooooX",
    " XooooooooooooooX",
    "  XoooooooooooooX",
    "  XooooooooooooX ",
    "   XoooooooooooX ",
    "    XoooooooooX  ",
    "     XooooooooX  ",
    "     XooooooooX  ",
    "      XXXXXXXX   ",
];

/// A pointing hand, over a link. The hotspot is the fingertip.
const LINK: [&str; 17] = [
    "     XX          ",
    "    XooX         ",
    "    XooX         ",
    "    XooX         ",
    "    XooX         ",
    "    XooXXX       ",
    "    XooXooXXX    ",
    " XX XooXooXooXX  ",
    "XooXXooXooXooXoX ",
    "XoooXooooooooXoX ",
    " XooXooooooooooX ",
    "  XooooooooooooX ",
    "  XooooooooooooX ",
    "   XooooooooooX  ",
    "    XoooooooooX  ",
    "    XooooooooX   ",
    "     XXXXXXXX    ",
];

/// A cross, for pointing out a part of the screen. The hotspot is the middle.
const CROSS: [&str; 17] = [
    "       XXX       ",
    "       XoX       ",
    "       XoX       ",
    "       XoX       ",
    "       XoX       ",
    "       XoX       ",
    "       XoX       ",
    "XXXXXXXXoXXXXXXXX",
    "XoooooooooooooooX",
    "XXXXXXXXoXXXXXXXX",
    "       XoX       ",
    "       XoX       ",
    "       XoX       ",
    "       XoX       ",
    "       XoX       ",
    "       XoX       ",
    "       XXX       ",
];

/// Where [`LINK`]'s fingertip is.
const LINK_TIP: (u32, u32) = (5, 1);

/// Which pointer image to show: the arrow, or one that says what dragging here
/// does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    #[default]
    Arrow,
    /// Resize left and right: a window's side edges, a vertical divider.
    ResizeEw,
    /// Resize up and down: a window's top and bottom edges, a horizontal divider.
    ResizeNs,
    /// A window's top-left and bottom-right corners.
    ResizeNwse,
    /// A window's top-right and bottom-left corners.
    ResizeNesw,
    /// An I-beam: text that the pointer selects.
    Text,
    /// An open hand: a canvas that a drag moves under the pointer.
    Hand,
    /// A pointing hand: a link in a page, which a click follows.
    Link,
    /// A cross: a part of the screen is being chosen.
    Cross,
    /// None: the pointer went back to the computer whose mouse it is.
    Away,
}

/// The bitmap for `shape`, for the KMS backend's cursor plane.
pub fn bitmap(shape: Shape) -> Bitmap {
    let rows: Vec<String> = match shape {
        Shape::Arrow => return arrow(),
        Shape::Away => return Bitmap { width: 1, height: 1, hotspot: (0, 0), pixels: vec![0] },
        Shape::ResizeEw => RESIZE_EW.iter().map(|r| r.to_string()).collect(),
        Shape::ResizeNs => transpose(&RESIZE_EW),
        Shape::ResizeNwse => RESIZE_NWSE.iter().map(|r| r.to_string()).collect(),
        Shape::ResizeNesw => RESIZE_NWSE.iter().map(|r| r.chars().rev().collect()).collect(),
        Shape::Hand => HAND.iter().map(|r| r.to_string()).collect(),
        Shape::Cross => CROSS.iter().map(|r| r.to_string()).collect(),
        Shape::Text => TEXT.iter().map(|r| r.to_string()).collect(),
        Shape::Link => {
            let mut b = from_art(&LINK.map(str::to_string));
            b.hotspot = LINK_TIP;
            return b;
        }
    };
    let mut b = from_art(&rows);
    b.hotspot = (b.width / 2, b.height / 2);
    b
}

fn transpose(rows: &[&str]) -> Vec<String> {
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    (0..width)
        .map(|x| rows.iter().map(|r| r.as_bytes().get(x).map_or(' ', |&b| b as char)).collect())
        .collect()
}

fn from_art(rows: &[String]) -> Bitmap {
    let width = rows.iter().map(|row| row.len()).max().unwrap_or(0);
    let mut pixels = vec![0u32; width * rows.len()];
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            pixels[y * width + x] = match c {
                b'X' => 0xff00_0000,
                b'o' => 0xffff_ffff,
                _ => 0,
            };
        }
    }
    Bitmap { width: width as u32, height: rows.len() as u32, hotspot: (0, 0), pixels }
}

/// A cursor bitmap: premultiplied ARGB8888, row by row.
#[derive(Debug)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub hotspot: (u32, u32),
    pub pixels: Vec<u32>,
}

impl Bitmap {
    /// The same picture through the screen's colour matrix (see [`crate::night`]):
    /// the display puts the hardware cursor over the frame, past the shader that
    /// tints everything else.
    pub fn tinted(mut self, tint: Option<&crate::night::Matrix>) -> Bitmap {
        let Some(m) = tint else { return self };
        for px in &mut self.pixels {
            let [b, g, r, a] = px.to_le_bytes().map(|v| f32::from(v) / 255.0);
            // Premultiplied, sRGB-encoded.
            let c = crate::night::apply(m, crate::scene::premultiplied_to_linear([r, g, b, a]));
            let encode = |v: f32| {
                let v = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
                (v * a * 255.0).round() as u8
            };
            *px = u32::from_le_bytes([encode(c[2]), encode(c[1]), encode(c[0]), (a * 255.0).round() as u8]);
        }
        self
    }
}

pub fn arrow() -> Bitmap {
    let width = ARROW.iter().map(|row| row.len()).max().unwrap_or(0);
    let mut pixels = vec![0u32; width * ARROW.len()];
    for (y, row) in ARROW.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            pixels[y * width + x] = match c {
                b'X' => 0xff00_0000,
                b'o' => 0xffff_ffff,
                _ => 0,
            };
        }
    }
    Bitmap { width: width as u32, height: ARROW.len() as u32, hotspot: (0, 0), pixels }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_cursors_fit_and_point_both_ways_from_the_middle() {
        use Shape::*;
        for shape in [ResizeEw, ResizeNs, ResizeNwse, ResizeNesw, Text, Hand, Link, Cross] {
            let b = bitmap(shape);
            assert!(b.width <= 64 && b.height <= 64, "{shape:?}");
            assert_eq!(b.pixels.len(), (b.width * b.height) as usize);
            let at = |x: u32, y: u32| b.pixels[(y * b.width + x) as usize];
            assert_eq!(
                at(b.hotspot.0, b.hotspot.1),
                0xffff_ffff,
                "{shape:?}: the middle is white: the arrow's or I-beam's shaft, or the palm"
            );
        }
        let ns = bitmap(Shape::ResizeNs);
        assert_eq!((ns.width, ns.height), (7, 17), "the left-right arrow turned");
        assert!(bitmap(Away).pixels.iter().all(|p| *p == 0), "nothing to see");
    }

    #[test]
    fn a_tint_colours_the_white_and_keeps_the_black_and_the_shape() {
        let warm = crate::night::warm(2700.0);
        let (plain, tinted) = (arrow(), arrow().tinted(Some(&warm)));
        for (a, b) in plain.pixels.iter().zip(&tinted.pixels) {
            match *a {
                0xffff_ffff => {
                    let [blue, green, red, alpha] = b.to_le_bytes();
                    assert_eq!((red, alpha), (255, 255));
                    assert!(green < 200 && blue < green, "{b:x}");
                }
                other => assert_eq!(*b, other),
            }
        }
        assert_eq!(arrow().tinted(None).pixels, plain.pixels);
    }

    #[test]
    fn arrow_fits_a_cursor_plane_and_its_tip_is_the_hotspot() {
        let a = arrow();
        assert!(a.width <= 64 && a.height <= 64);
        assert_eq!(a.pixels.len(), (a.width * a.height) as usize);
        let at = |x: u32, y: u32| a.pixels[(y * a.width + x) as usize];
        assert_eq!(at(a.hotspot.0, a.hotspot.1), 0xff00_0000, "tip is opaque");
        assert_eq!(at(2, 5), 0xffff_ffff, "inside is white");
        assert_eq!(at(a.width - 1, 0), 0, "outside is clear");
    }
}
