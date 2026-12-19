//! A first-party page written for a light theme, shown in a dark one: its
//! light fills turned dark and its dark text turned light, each keeping its
//! hue. Pictures, and untrusted content such as mail, stay as they are.
//!
//! [`dark_paint`] does it to one of a layout's paints; [`dark_fill`] and
//! [`dark_text`] to a colour, for a painter that turns paints into its own
//! shapes first.

use crate::Rgba;
use crate::layout::Paint;

/// `paint` for a dark theme: fills and borders through [`dark_fill`], text
/// through [`dark_text`]. Pictures and clips are unchanged.
pub fn dark_paint(paint: &Paint) -> Paint {
    let mut p = paint.clone();
    match &mut p {
        Paint::Fill { color, .. } | Paint::Line { color, .. } => *color = dark_fill(*color),
        Paint::Border { colors, .. } => *colors = colors.map(dark_fill),
        Paint::Text { color, .. } => *color = dark_text(*color),
        Paint::Image { .. } | Paint::Background { .. } | Paint::Clip { .. } | Paint::EndClip => {}
    }
    p
}

/// Whether `c` is a light colour (its relative luminance over a half): the
/// theme's text colour is, in a dark theme.
pub fn is_light(c: Rgba) -> bool {
    let [r, g, b, _] = c.0.map(|v| f32::from(v) / 255.0);
    0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5
}

/// A fill or border for a dark theme: a light one (a page's background, a
/// callout's, a rule) turned dark, keeping its hue; darker ones, such as a
/// code block's or a button's, stay.
pub fn dark_fill(c: Rgba) -> Rgba {
    let (h, s, l) = hsl(c);
    if l > 0.6 { from_hsl(h, s, 0.1 + 0.8 * (1.0 - l), c.0[3]) } else { c }
}

/// Text for a dark theme: dark text (the page's, a link's) turned light
/// enough to read on the dark fills, keeping its hue; light text (on a
/// button, in a code block) stays.
pub fn dark_text(c: Rgba) -> Rgba {
    let (h, s, l) = hsl(c);
    if l < 0.5 { from_hsl(h, s, (0.1 + 0.8 * (1.0 - l)).max(0.75), c.0[3]) } else { c }
}

/// `c`'s hue (degrees), saturation and lightness.
fn hsl(c: Rgba) -> (f32, f32, f32) {
    let [r, g, b] = [c.0[0], c.0[1], c.0[2]].map(|v| f32::from(v) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

/// The colour of hue `h` (degrees), saturation `s` and lightness `l`, with
/// alpha `a`.
fn from_hsl(h: f32, s: f32, l: f32, a: u8) -> Rgba {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let v = |f: f32| ((f + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgba([v(r), v(g), v(b), a])
}
