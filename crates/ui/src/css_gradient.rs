//! CSS gradients as a style sheet writes them (CSS Images 3): `linear-gradient()`
//! and `radial-gradient()`, and the `background` shorthand they appear in.
//!
//! ```css
//! button.primary { background: linear-gradient(to bottom, var(--accent), #1d4ed8) }
//! .halo          { background: radial-gradient(circle at 30% 20%, white, transparent 60%) #123 }
//! ```
//!
//! What it reads:
//!
//! - `linear-gradient([<angle> | to <side-or-corner>,] <stops>)`: angles in `deg`,
//!   `rad`, `grad` or `turn` (or a bare `0`); `to top`, `to bottom left`, ...
//! - `radial-gradient([<shape> || <size>] [at <position>], <stops>)`: `circle` or
//!   `ellipse`; `closest-side`, `farthest-side`, `closest-corner`,
//!   `farthest-corner` (the default); a radius in px for a circle, two lengths
//!   (px or %) for an ellipse; a position of one, two or four values (keywords,
//!   px, %).
//! - `conic-gradient([from <angle>] [at <position>], <stops>)`: round the
//!   position (the middle by default), clockwise from the angle (0, straight up,
//!   by default); its stops' positions are angles, or `%` of the turn.
//! - `in <colorspace>` in any of their first arguments, before or after the
//!   rest: `srgb` (the default), `oklab` or `oklch` (with `shorter hue`, the
//!   default, if it says).
//! - Stops: `<color>`, `<color> <pos>` or `<color> <pos> <pos>`, positions in `%`
//!   or `px`, past either end if need be; at least two, at most [`MAX_STOPS`].
//!   Between two stops, a position alone is a colour hint: where their colours
//!   are half and half.
//! - `repeating-linear-gradient()`, `repeating-radial-gradient()` and
//!   `repeating-conic-gradient()`: the same, with the run from the first stop to
//!   the last tiling the whole line (or turn), as in
//!   `repeating-linear-gradient(45deg, red 0 10px, white 10px 20px)`.
//!
//! - Two gradients stacked, as CSS writes background layers, the first on top:
//!   `background: <top>, <gradient> [<colour>]` (or `background-image: <top>,
//!   <gradient>`), the colour under both, as in
//!   `linear-gradient(to top, #0004 0px, transparent 12px), repeating-linear-gradient(...)`.
//!
//! - Gradient borders, the two ways CSS writes them:
//!   - `border-image: <gradient> [<slice>] [stretch]` (and its `-source` and
//!     `-slice` longhands): a slice is one number (px) or percentage, 100% if it
//!     doesn't say.
//!   - `background: <A> padding-box, <B> border-box`, the rounded gradient-border
//!     idiom: A fills inside the border, B lies under the whole box and shows in
//!     the border.
//!
//! What it doesn't, each with a message that says so: other colour spaces and
//! hue methods than those, other units, and
//! `url()` and the size, position and repeat parts of `background`; more than
//! two layers, other clips or origins; and `fill`, `round`, `space`, `repeat`,
//! more than one slice, and the width and outset of `border-image`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use crate::scene::{Extent, GradientShape, Interp, Length, MAX_STOPS, StopAt};
use crate::style::{ColorRef, parse_color_ref};

/// One of a gradient's stops as written: its colour, which may name a variable,
/// and where it is if it says.
#[derive(Debug, Clone, PartialEq)]
pub struct StopRef {
    pub color: ColorRef,
    pub at: Option<StopAt>,
    /// A colour hint after it, where its colour and the next one's are half and
    /// half.
    pub hint: Option<StopAt>,
}

/// A gradient as written: its shape, and stops whose colours are looked up per
/// node.
#[derive(Debug, Clone, PartialEq)]
pub struct GradientRef {
    pub shape: GradientShape,
    pub stops: Vec<StopRef>,
    /// Written `repeating-...-gradient()`.
    pub repeating: bool,
    /// What `in <colorspace>` says its colours blend in.
    pub space: Interp,
}

/// What a `background` declaration sets: its image (a gradient, or none) and
/// the colour under it, which as in CSS is `transparent` when it doesn't say;
/// and, written as `<A> padding-box, <B> border-box`, the gradient B under the
/// whole box, A being the image. Written `<A>, <B>`, with no boxes, A is
/// `top`, a second gradient drawn over the image B.
#[derive(Debug, Clone, PartialEq)]
pub struct Background {
    pub image: Option<GradientRef>,
    pub color: ColorRef,
    pub border_box: Option<GradientRef>,
    pub top: Option<GradientRef>,
}

/// `background-image`'s layers: the image and, written `<top>, <image>`, a
/// gradient over it.
#[derive(Debug, Clone, PartialEq)]
pub struct Images {
    pub image: Option<GradientRef>,
    pub top: Option<GradientRef>,
}

/// What a `border-image` declaration sets: its source (a gradient, or none) and
/// how far in it's sliced, which is 100% when it doesn't say, as in CSS.
#[derive(Debug, Clone, PartialEq)]
pub struct BorderImage {
    pub source: Option<GradientRef>,
    pub slice: Length,
}

/// `background-image`: a gradient or `none`, or two gradients, the first drawn
/// over the second.
pub fn images(text: &str) -> Result<Images, String> {
    match split_args(text).as_slice() {
        [one] => Ok(Images { image: image(one)?, top: None }),
        [top, under] => {
            let layer = |t: &str| gradient(t)?.ok_or_else(|| format!("{t:?}: {TWO_LAYERS}"));
            Ok(Images { top: Some(layer(top)?), image: Some(layer(under)?) })
        }
        _ => Err(TWO_LAYERS.into()),
    }
}

/// What's said of more layers, or a layer that isn't a gradient.
const TWO_LAYERS: &str = "background-image layers: at most two, each a gradient";

/// `background-image`: a gradient, or `none`.
pub fn image(text: &str) -> Result<Option<GradientRef>, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    gradient(text)?
        .map(Some)
        .ok_or_else(|| format!("{text:?}: a gradient (linear-gradient() or radial-gradient()) or none"))
}

/// The `background` shorthand: a gradient (or `none`) and a colour, in either
/// order, each at most once; or two layers, either the gradient-border idiom or
/// a gradient over that.
pub fn background(text: &str) -> Result<Background, String> {
    match split_args(text).as_slice() {
        [_] => one_layer(text),
        [top, bottom] if [top, bottom].iter().any(|l| words(l).iter().any(|w| is_box(w))) => {
            border_idiom(top, bottom)
        }
        [top, bottom] => {
            let alone = || format!("{top:?}: the top layer is one gradient, with no colour");
            let over = match words(top).as_slice() {
                [one] => gradient(one)?.ok_or_else(alone)?,
                _ => return Err(alone()),
            };
            let under = one_layer(bottom)?;
            if under.image.is_none() {
                return Err(format!("{bottom:?}: a gradient under the top layer"));
            }
            Ok(Background { top: Some(over), ..under })
        }
        _ => Err(LAYERS.into()),
    }
}

/// A box keyword, as `background-clip` and `background-origin` take.
fn is_box(word: &str) -> bool {
    ["border-box", "padding-box", "content-box"].iter().any(|b| word.eq_ignore_ascii_case(b))
}

/// One `background` layer: a gradient (or `none`) and a colour.
fn one_layer(text: &str) -> Result<Background, String> {
    let (mut image, mut color, mut none) = (None, None, false);
    for word in words(text) {
        let lower = word.to_ascii_lowercase();
        if lower == "none" && image.is_none() && !none {
            none = true;
        } else if let Some(g) = gradient(word)? {
            if image.replace(g).is_some() || none {
                return Err("one image only".into());
            }
        } else if let Some(c) = parse_color_ref(word, true) {
            if color.replace(c).is_some() {
                return Err("one colour only".into());
            }
        } else {
            return Err(unsupported_background_word(word));
        }
    }
    Ok(Background {
        image,
        color: color.unwrap_or(ColorRef::Value(crate::scene::Rgba::TRANSPARENT)),
        border_box: None,
        top: None,
    })
}

/// What's said of any background with more layers than two.
const LAYERS: &str = "background layers: two at most, a gradient over another \
    (`<gradient>, <gradient> [<colour>]`) or the gradient-border idiom, \
    `<gradient> padding-box, <gradient> border-box`";

/// `background: <top> padding-box, <bottom> border-box`: a gradient in each,
/// with its box once (or twice, as origin and clip both), and no colour.
fn border_idiom(top: &str, bottom: &str) -> Result<Background, String> {
    let layer = |text: &str, want: &str| -> Result<GradientRef, String> {
        let (mut image, mut boxes) = (None, 0);
        for word in words(text) {
            if word.eq_ignore_ascii_case(want) {
                boxes += 1;
            } else if let Some(g) = gradient(word)? {
                if image.replace(g).is_some() {
                    return Err(format!("{text:?}: one gradient a layer"));
                }
            } else if parse_color_ref(word, true).is_some() {
                return Err(format!("{word:?}: a colour isn't supported with the gradient-border idiom"));
            } else {
                return Err(format!("{text:?}: {LAYERS}"));
            }
        }
        match (image, boxes) {
            (Some(g), 1 | 2) => Ok(g),
            _ => Err(format!("{text:?}: {LAYERS}")),
        }
    };
    let image = layer(top, "padding-box")?;
    let border_box = layer(bottom, "border-box")?;
    Ok(Background {
        image: Some(image),
        color: ColorRef::Value(crate::scene::Rgba::TRANSPARENT),
        border_box: Some(border_box),
        top: None,
    })
}

/// `border-image-source`: a gradient, or `none`.
pub fn border_image_source(text: &str) -> Result<Option<GradientRef>, String> {
    image(text)
}

/// `border-image-slice`: one number (px of the box) or percentage, at least 0.
pub fn border_image_slice(text: &str) -> Result<Length, String> {
    let ws = words(text);
    if ws.iter().any(|w| w.eq_ignore_ascii_case("fill")) {
        return Err(FILL.into());
    }
    match ws.as_slice() {
        [one] => slice(one).unwrap_or_else(|| Err(format!("{one:?}: a slice is a number or a percentage"))),
        _ => Err(format!("{text:?}: one slice only, the same on every side")),
    }
}

const FILL: &str = "border-image's fill isn't supported: the background fills the box";

/// A slice, if `word` is a number or percentage: CSS's numbers are the image's
/// px, which for a gradient are the box's.
fn slice(word: &str) -> Option<Result<Length, String>> {
    let n = if let Some(p) = word.strip_suffix('%') {
        p.parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| Length::fraction((n / 100.0).min(MAX_FRACTION)))
    } else {
        word.parse::<f32>().ok().filter(|n| n.is_finite()).map(|n| Length::px(n.min(MAX_PX)))
    }?;
    Some(if n.fraction < 0.0 || n.px < 0.0 {
        Err(format!("{word:?}: a slice can't be negative"))
    } else {
        Ok(n)
    })
}

/// The `border-image` shorthand: a gradient (or `none`) and a slice, in either
/// order, and `stretch` (once or twice), the only repeat there is.
pub fn border_image(text: &str) -> Result<BorderImage, String> {
    if split_args(text).len() > 1 {
        return Err("one border image only".into());
    }
    let (mut source, mut none, mut cut, mut stretches) = (None, false, None, 0);
    for word in words(text) {
        let lower = word.to_ascii_lowercase();
        if lower == "none" && !none && source.is_none() {
            none = true;
        } else if lower == "stretch" && stretches < 2 {
            stretches += 1;
        } else if let Some(g) = gradient(word)? {
            if source.replace(g).is_some() || none {
                return Err("one image only".into());
            }
        } else if let Some(s) = slice(word) {
            if cut.replace(s?).is_some() {
                return Err(format!("{text:?}: one slice only, the same on every side"));
            }
        } else {
            let why = match lower.as_str() {
                "fill" => FILL,
                "round" | "space" | "repeat" => "border-image repeats other than stretch aren't supported",
                _ if lower.contains('/') => {
                    "border-image width and outset aren't supported: the border's width is used"
                }
                _ if lower.starts_with("url(") => "images from url() aren't supported, only gradients",
                _ => return Err(format!("{word:?} isn't a gradient, a slice or stretch")),
            };
            return Err(format!("{word:?}: {why}"));
        }
    }
    Ok(BorderImage { source, slice: cut.unwrap_or(Length::fraction(1.0)) })
}

/// Why a word of `background` that's neither a gradient nor a colour isn't read.
fn unsupported_background_word(word: &str) -> String {
    let lower = word.to_ascii_lowercase();
    let why = if lower.starts_with("url(") {
        "images from url() aren't supported, only gradients"
    } else if matches!(
        lower.as_str(),
        "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "space" | "round" | "cover" | "contain" | "auto"
    ) || lower == "/"
        || lower.contains('/')
    {
        "background size and repeat aren't supported: a gradient fills the whole box"
    } else if matches!(lower.as_str(), "left" | "right" | "top" | "bottom" | "center")
        || length(word).is_some()
    {
        "background position isn't supported: a gradient fills the whole box"
    } else if matches!(
        lower.as_str(),
        "fixed" | "scroll" | "local" | "border-box" | "padding-box" | "content-box" | "text"
    ) {
        "background attachment, origin and clip aren't supported"
    } else {
        return format!("{word:?} isn't a gradient or a colour");
    };
    format!("{word:?}: {why}")
}

/// Most gradients [`prop`] keeps; past it, all are let go and read again.
const KEEP: usize = 1024;

/// A prop's gradient (a path's `fill` or `stroke`), as [`gradient`], read once
/// while it's kept: a canvas may draw thousands of paths every frame.
pub fn prop(text: &str) -> Result<Option<Arc<GradientRef>>, String> {
    type Read = Result<Option<Arc<GradientRef>>, String>;
    thread_local! {
        static CACHE: RefCell<HashMap<String, Read>> = RefCell::new(HashMap::new());
    }
    // Most are colours: say so without keeping them.
    if !text.contains('(') || !text.to_ascii_lowercase().contains("gradient") {
        return Ok(None);
    }
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(found) = c.get(text) {
            return found.clone();
        }
        if c.len() >= KEEP {
            c.clear();
        }
        let read = gradient(text).map(|g| g.map(Arc::new));
        c.insert(text.to_owned(), read.clone());
        read
    })
}

/// A gradient function, `Ok(None)` if `text` isn't one at all (a colour, say),
/// and an error for one that's written wrong or isn't supported.
pub fn gradient(text: &str) -> Result<Option<GradientRef>, String> {
    let text = text.trim();
    let Some(open) = text.find('(') else { return Ok(None) };
    let name = text[..open].trim().to_ascii_lowercase();
    #[derive(PartialEq)]
    enum Kind {
        Linear,
        Radial,
        Conic,
    }
    let (kind, repeating) = match name.as_str() {
        "linear-gradient" => (Kind::Linear, false),
        "radial-gradient" => (Kind::Radial, false),
        "conic-gradient" => (Kind::Conic, false),
        "repeating-linear-gradient" => (Kind::Linear, true),
        "repeating-radial-gradient" => (Kind::Radial, true),
        "repeating-conic-gradient" => (Kind::Conic, true),
        // rgb(), var(), url(), ...: not a gradient.
        _ => return Ok(None),
    };
    let conic = kind == Kind::Conic;
    let Some(inner) = text[open + 1..].strip_suffix(')') else {
        return Err(format!("{name}() never closes with `)`"));
    };
    let mut args = split_args(inner);
    if args.iter().any(|a| a.trim().is_empty()) {
        return Err(format!("{name}(): an empty argument (two commas, or one at an end)"));
    }
    let first = args.first().copied().unwrap_or_default();
    // A colour after the first word: a stop written the wrong way round.
    if words(first).iter().skip(1).any(|w| parse_color_ref(w, true).is_some()) {
        stop(first, conic)?;
    }
    // The first argument is the shape (and maybe its colour space) unless it's
    // a colour stop.
    let prelude = if stop_color(first).is_some() { None } else { Some(args.remove(0)) };
    let (prelude, space) = match prelude {
        Some(p) => {
            let (rest, space) = color_space(p)?;
            (Some(rest).filter(|r| !r.is_empty()), space)
        }
        None => (None, Interp::Srgb),
    };
    let center = [Length::fraction(0.5); 2];
    let shape = match (prelude, kind) {
        (Some(p), Kind::Linear) => linear_shape(&p)?,
        (Some(p), Kind::Radial) => radial_shape(&p)?,
        (Some(p), Kind::Conic) => conic_shape(&p)?,
        (None, Kind::Linear) => GradientShape::Linear { angle: 180.0 },
        (None, Kind::Radial) => GradientShape::Radial { circle: false, center, size: Extent::FarthestCorner },
        (None, Kind::Conic) => GradientShape::Conic { from: 0.0, center },
    };
    if args.len() < 2 {
        return Err(format!("{name}(): at least two colour stops"));
    }
    let mut stops: Vec<StopRef> = Vec::new();
    let mut hint_last = false;
    let count = args.len();
    for (i, arg) in args.into_iter().enumerate() {
        if stop_color(arg).is_none() && words(arg).len() == 1 && position_of(arg, conic).is_some() {
            // A hint: between two stops, never two together.
            let at = position_of(arg, conic).and_then(Result::ok);
            let (Some(at), Some(before)) = (at, stops.last_mut()) else {
                return Err(format!("{arg:?}: a colour hint goes between two colour stops"));
            };
            if hint_last || i + 1 == count {
                return Err(format!("{arg:?}: a colour hint goes between two colour stops"));
            }
            before.hint = Some(at);
            hint_last = true;
            continue;
        }
        hint_last = false;
        stops.extend(stop(arg, conic)?);
    }
    if stops.len() > MAX_STOPS {
        return Err(format!("{name}(): at most {MAX_STOPS} stops (a colour with two positions is two)"));
    }
    Ok(Some(GradientRef { shape, stops, repeating, space }))
}

/// A gradient's first argument without its `in <colorspace>`, if it has one,
/// and the colour space that says (sRGB if none).
fn color_space(text: &str) -> Result<(String, Interp), String> {
    let ws: Vec<&str> = text.split_whitespace().collect();
    let Some(i) = ws.iter().position(|w| w.eq_ignore_ascii_case("in")) else {
        return Ok((text.trim().to_owned(), Interp::Srgb));
    };
    let bad = |why: &str| Err(format!("{text:?}: {why}"));
    let Some(name) = ws.get(i + 1).map(|w| w.to_ascii_lowercase()) else {
        return bad("`in` takes a colour space: srgb, oklab or oklch");
    };
    let mut used = 2;
    let space = match name.as_str() {
        "srgb" => Interp::Srgb,
        "oklab" => Interp::Oklab,
        "oklch" => {
            let method = ws.get(i + 2).map(|w| w.to_ascii_lowercase());
            match method.as_deref() {
                Some("shorter") if ws.get(i + 3).is_some_and(|w| w.eq_ignore_ascii_case("hue")) => used = 4,
                Some("longer" | "increasing" | "decreasing") => {
                    return bad("only the shorter hue: longer, increasing and decreasing aren't supported");
                }
                _ => {}
            }
            Interp::Oklch
        }
        _ => return bad("colour spaces other than srgb, oklab and oklch aren't supported"),
    };
    let rest: Vec<&str> =
        ws.iter().enumerate().filter(|(k, _)| *k < i || *k >= i + used).map(|(_, w)| *w).collect();
    Ok((rest.join(" "), space))
}

/// A conic gradient's first argument: `from` an angle, `at` a position, or both.
fn conic_shape(text: &str) -> Result<GradientShape, String> {
    let ws: Vec<&str> = text.split_whitespace().collect();
    let (mut from, mut center, mut i) = (None, None, 0);
    let bad = || Err(format!("{text:?}: `from` an angle, then `at` a position"));
    while i < ws.len() {
        match ws[i].to_ascii_lowercase().as_str() {
            "from" if from.is_none() && center.is_none() => {
                let Some(a) = ws.get(i + 1) else { return bad() };
                from = Some(angle(a)?);
                i += 2;
            }
            "at" if center.is_none() => {
                center = Some(position(&ws[i + 1..]).map_err(|why| format!("{text:?}: {why}"))?);
                i = ws.len();
            }
            _ => return bad(),
        }
    }
    Ok(GradientShape::Conic {
        from: from.unwrap_or(0.0),
        center: center.unwrap_or([Length::fraction(0.5); 2]),
    })
}

/// A linear gradient's first argument: an angle or `to <side-or-corner>`.
fn linear_shape(text: &str) -> Result<GradientShape, String> {
    let ws: Vec<String> = text.split_whitespace().map(str::to_ascii_lowercase).collect();
    if ws.first().map(String::as_str) == Some("to") {
        let (mut x, mut y) = (None, None);
        for w in &ws[1..] {
            let slot = match w.as_str() {
                "left" | "right" => &mut x,
                "top" | "bottom" => &mut y,
                _ => return Err(format!("{text:?}: `to` takes left or right, and top or bottom")),
            };
            if slot.replace(w.clone()).is_some() {
                return Err(format!("{text:?}: `to` takes left or right, and top or bottom"));
            }
        }
        return Ok(match (x.as_deref(), y.as_deref()) {
            (None, None) => return Err(format!("{text:?}: `to` takes a side or a corner")),
            (None, Some(y)) => GradientShape::Linear { angle: if y == "top" { 0.0 } else { 180.0 } },
            (Some(x), None) => GradientShape::Linear { angle: if x == "right" { 90.0 } else { 270.0 } },
            (Some(x), Some(y)) => GradientShape::ToCorner { right: x == "right", bottom: y == "bottom" },
        });
    }
    match ws.as_slice() {
        [a] => angle(a).map(|angle| GradientShape::Linear { angle }),
        _ => Err(format!("{text:?}: an angle (deg, rad, grad or turn) or `to` a side or corner")),
    }
}

/// An angle in degrees: `deg`, `rad`, `grad`, `turn`, or a bare 0.
fn angle(text: &str) -> Result<f32, String> {
    let bad = || format!("{text:?}: an angle in deg, rad, grad or turn, or `to` a side or corner");
    if text == "0" {
        return Ok(0.0);
    }
    let split = text.find(|c: char| c.is_ascii_alphabetic()).ok_or_else(bad)?;
    let n: f32 = text[..split].parse().map_err(|_| bad())?;
    let deg = match &text[split..] {
        "deg" => n,
        "rad" => n.to_degrees(),
        "grad" => n * 0.9,
        "turn" => n * 360.0,
        _ => return Err(bad()),
    };
    deg.is_finite().then_some(deg).ok_or_else(bad)
}

/// A radial gradient's first argument: its shape and size, and `at` where.
fn radial_shape(text: &str) -> Result<GradientShape, String> {
    let ws: Vec<&str> = text.split_whitespace().collect();
    let at = ws.iter().position(|w| w.eq_ignore_ascii_case("at"));
    let (shape_words, position) = match at {
        Some(i) => (&ws[..i], Some(&ws[i + 1..])),
        None => (&ws[..], None),
    };
    let (mut circle, mut keyword, mut lengths) = (None, None, Vec::new());
    for w in shape_words {
        let lower = w.to_ascii_lowercase();
        let bad = |why: &str| Err(format!("{text:?}: {why}"));
        match lower.as_str() {
            "circle" | "ellipse" => {
                if circle.replace(lower == "circle").is_some() {
                    return bad("circle or ellipse, once");
                }
            }
            "closest-side" | "farthest-side" | "closest-corner" | "farthest-corner" => {
                if keyword.is_some() || !lengths.is_empty() {
                    return bad("one size: a keyword or lengths");
                }
                keyword = Some(match lower.as_str() {
                    "closest-side" => Extent::ClosestSide,
                    "farthest-side" => Extent::FarthestSide,
                    "closest-corner" => Extent::ClosestCorner,
                    _ => Extent::FarthestCorner,
                });
            }
            _ => match length(w) {
                Some(l) if l.fraction < 0.0 || l.px < 0.0 => return bad("a radius can't be negative"),
                Some(l) if keyword.is_none() && lengths.len() < 2 => lengths.push(l),
                Some(_) => return bad("one size: a keyword, a radius, or an ellipse's two"),
                None => {
                    return bad(&format!(
                        "{w:?} isn't circle, ellipse, a size keyword or a length (px or %); then `at` a position"
                    ));
                }
            },
        }
    }
    // As in CSS: one length makes a circle, two an ellipse.
    let circle = circle.unwrap_or(lengths.len() == 1);
    let size = match (circle, lengths.as_slice()) {
        (_, []) => keyword.unwrap_or(Extent::FarthestCorner),
        (true, [r]) if r.fraction == 0.0 => Extent::Px(r.px, r.px),
        (true, [_]) => return Err(format!("{text:?}: a circle's radius is in px, not %")),
        (true, _) => return Err(format!("{text:?}: a circle has one radius")),
        (false, [x, y]) => Extent::Lengths(*x, *y),
        (false, _) => return Err(format!("{text:?}: an ellipse has two radii")),
    };
    let center = match position {
        Some(p) => self::position(p).map_err(|why| format!("{text:?}: {why}"))?,
        None => [Length::fraction(0.5); 2],
    };
    Ok(GradientShape::Radial { circle, center, size })
}

/// `at` a position: one value, two, or four (each side keyword with an offset).
fn position(ws: &[&str]) -> Result<[Length; 2], String> {
    #[derive(Clone, Copy, PartialEq)]
    enum Axis {
        X,
        Y,
        Either,
    }
    let keyword = |w: &str| -> Option<(Axis, f32)> {
        Some(match w.to_ascii_lowercase().as_str() {
            "left" => (Axis::X, 0.0),
            "right" => (Axis::X, 1.0),
            "top" => (Axis::Y, 0.0),
            "bottom" => (Axis::Y, 1.0),
            "center" => (Axis::Either, 0.5),
            _ => return None,
        })
    };
    const WHAT: &str = "a position is one or two values (left, center, right, top, bottom, px or %), \
                        or four (a side and its offset, twice)";
    let value = |w: &str| -> Result<(Axis, Length), String> {
        if let Some((axis, f)) = keyword(w) {
            Ok((axis, Length::fraction(f)))
        } else if let Some(l) = length(w) {
            Ok((Axis::Either, l))
        } else {
            Err(format!("{w:?}: {WHAT}"))
        }
    };
    match ws {
        [a] => {
            let (axis, l) = value(a)?;
            Ok(if axis == Axis::Y { [Length::fraction(0.5), l] } else { [l, Length::fraction(0.5)] })
        }
        [a, b] => {
            let ((ka, la), (kb, lb)) = (value(a)?, value(b)?);
            match (ka, kb) {
                // `top left`, `bottom center`: the vertical one first.
                (Axis::Y, Axis::X | Axis::Either) if keyword(b).is_some() => Ok([lb, la]),
                (Axis::Y, _) => Err(format!("{a:?} {b:?}: after top or bottom, left, center or right")),
                (_, Axis::X) if keyword(a).is_some() => Ok([lb, la]),
                (_, Axis::X) => Err(format!("{a:?} {b:?}: a length then left or right isn't a position")),
                _ => Ok([la, lb]),
            }
        }
        [s1, o1, s2, o2] => {
            let side = |s: &str, o: &str| -> Result<(Axis, Length), String> {
                let (axis, f) =
                    keyword(s).filter(|(a, _)| *a != Axis::Either).ok_or_else(|| WHAT.to_owned())?;
                let off = length(o).ok_or_else(|| WHAT.to_owned())?;
                // From the far side, an offset counts back.
                let l = if f == 1.0 { Length { fraction: 1.0 - off.fraction, px: -off.px } } else { off };
                Ok((axis, l))
            };
            match (side(s1, o1)?, side(s2, o2)?) {
                ((Axis::X, x), (Axis::Y, y)) | ((Axis::Y, y), (Axis::X, x)) => Ok([x, y]),
                _ => Err(WHAT.to_owned()),
            }
        }
        _ => Err(WHAT.to_owned()),
    }
}

/// Where a stop or hint is, if `word` is a position: an angle or `%` of the
/// turn for a `conic` gradient, `%` or px otherwise. `Some(Err)` for one that's
/// the wrong kind.
fn position_of(word: &str, conic: bool) -> Option<Result<StopAt, String>> {
    if conic {
        if let Some(l) = length(word).filter(|l| l.px == 0.0) {
            return Some(Ok(StopAt::Fraction(l.fraction)));
        }
        if length(word).is_some() {
            return Some(Err(format!("{word:?}: a conic gradient's stops are angles or %, not px")));
        }
        return angle(word).ok().map(|deg| Ok(StopAt::Fraction(deg / 360.0)));
    }
    length(word).map(|l| Ok(if l.px != 0.0 { StopAt::Px(l.px) } else { StopAt::Fraction(l.fraction) }))
}

/// A colour stop: a colour and none, one or two positions (two make two stops).
fn stop(text: &str, conic: bool) -> Result<Vec<StopRef>, String> {
    let ws = words(text);
    let Some(color) = stop_color(text) else {
        return Err(if ws.len() > 1 && ws.iter().skip(1).any(|w| parse_color_ref(w, true).is_some()) {
            format!("{text:?}: a stop is its colour, then its position")
        } else {
            format!("{text:?}: a stop is a colour and up to two positions (px or %)")
        });
    };
    let at = |w: &str| match position_of(w, conic) {
        Some(at) => at,
        None if conic => Err(format!("{w:?}: a conic gradient's stop is at an angle or a %")),
        None => Err(format!("{w:?}: a stop's position is in % or px")),
    };
    let one = |color, at| StopRef { color, at, hint: None };
    Ok(match &ws[1..] {
        [] => vec![one(color, None)],
        [a] => vec![one(color, Some(at(a)?))],
        [a, b] => {
            let c2 = color.clone();
            vec![one(color, Some(at(a)?)), one(c2, Some(at(b)?))]
        }
        _ => return Err(format!("{text:?}: a stop is a colour and up to two positions")),
    })
}

/// The colour a stop starts with, if its first word is one.
fn stop_color(text: &str) -> Option<ColorRef> {
    words(text).first().and_then(|w| parse_color_ref(w, true))
}

/// The farthest a length may reach, either way: far past any screen, but short
/// enough that working it out for a box can't overflow to infinity (a sheet is
/// an app's, so untrusted). Past it is held at it, which looks the same.
const MAX_PX: f32 = 1e6;
const MAX_FRACTION: f32 = 1e4;

/// A length as a gradient takes one: `N%`, `Npx` or a bare `0`.
fn length(text: &str) -> Option<Length> {
    let finite = |n: f32| n.is_finite().then_some(n);
    if text == "0" {
        return Some(Length::fraction(0.0));
    }
    if let Some(n) = text.strip_suffix('%') {
        return finite(n.parse().ok()?)
            .map(|n| Length::fraction((n / 100.0).clamp(-MAX_FRACTION, MAX_FRACTION)));
    }
    let n = text.strip_suffix("px").or_else(|| text.strip_suffix("PX"))?;
    finite(n.parse().ok()?).map(|n| Length::px(n.clamp(-MAX_PX, MAX_PX)))
}

/// Arguments separated by commas outside brackets.
fn split_args(text: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, 0);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}

/// Words separated by spaces outside brackets.
fn words(text: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, None);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c.is_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(&text[s..i]);
                }
                continue;
            }
            _ => {}
        }
        start.get_or_insert(i);
    }
    out.extend(start.map(|s| &text[s..]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Rgba;

    fn rgb(r: u8, g: u8, b: u8) -> ColorRef {
        ColorRef::Value(Rgba([r, g, b, 255]))
    }
    fn g(text: &str) -> GradientRef {
        gradient(text)
            .unwrap_or_else(|e| panic!("{text}: {e}"))
            .unwrap_or_else(|| panic!("{text}: not a gradient"))
    }
    fn err(text: &str) -> String {
        match gradient(text) {
            Err(e) => e,
            Ok(g) => panic!("{text}: read as {g:?}"),
        }
    }
    fn radial(circle: bool, center: [Length; 2], size: Extent) -> GradientShape {
        GradientShape::Radial { circle, center, size }
    }
    const MID: [Length; 2] = [Length::fraction(0.5); 2];

    #[test]
    fn linear_gradients_take_angles_in_every_unit_and_sides_and_corners() {
        let angle = |t: &str| match g(t).shape {
            GradientShape::Linear { angle } => angle,
            s => panic!("{t}: {s:?}"),
        };
        assert_eq!(angle("linear-gradient(red, blue)"), 180.0, "downwards unless told otherwise");
        assert_eq!(angle("linear-gradient(90deg, red, blue)"), 90.0);
        assert_eq!(angle("linear-gradient(-45deg, red, blue)"), -45.0);
        assert!((angle("linear-gradient(0.25turn, red, blue)") - 90.0).abs() < 1e-4);
        assert!((angle("linear-gradient(100grad, red, blue)") - 90.0).abs() < 1e-4);
        assert!((angle("linear-gradient(1.5707964rad, red, blue)") - 90.0).abs() < 1e-3);
        assert_eq!(angle("linear-gradient(0, red, blue)"), 0.0, "a bare 0 is an angle");
        assert_eq!(angle("LINEAR-GRADIENT(to top, red, blue)"), 0.0);
        assert_eq!(angle("linear-gradient(to right, red, blue)"), 90.0);
        assert_eq!(angle("linear-gradient(to bottom, red, blue)"), 180.0);
        assert_eq!(angle("linear-gradient(to left, red, blue)"), 270.0);
        // A corner's angle depends on the box, so it's kept as the corner.
        assert_eq!(
            g("linear-gradient(to top right, red, blue)").shape,
            GradientShape::ToCorner { right: true, bottom: false }
        );
        assert_eq!(
            g("linear-gradient(to left bottom, red, blue)").shape,
            GradientShape::ToCorner { right: false, bottom: true }
        );
    }

    #[test]
    fn stops_take_colours_of_every_kind_and_one_or_two_positions() {
        let stops =
            g("linear-gradient(#ff0000, rgb(0 128 0) 25%, var(--x, blue) 10px 60%, transparent)").stops;
        assert_eq!(stops.len(), 5, "a colour with two positions is two stops");
        assert_eq!(stops[0], StopRef { color: rgb(255, 0, 0), at: None, hint: None });
        assert_eq!(stops[1], StopRef { color: rgb(0, 128, 0), at: Some(StopAt::Fraction(0.25)), hint: None });
        let var = ColorRef::Var("x".into(), Some(Box::new(rgb(0, 0, 255))));
        assert_eq!(stops[2], StopRef { color: var.clone(), at: Some(StopAt::Px(10.0)), hint: None });
        assert_eq!(stops[3], StopRef { color: var, at: Some(StopAt::Fraction(0.6)), hint: None });
        assert_eq!(stops[4].color, ColorRef::Value(Rgba::TRANSPARENT));
        // Past either end, and currentcolor.
        let past = g("linear-gradient(red -50%, currentcolor 150%)").stops;
        assert_eq!(past[0].at, Some(StopAt::Fraction(-0.5)));
        assert_eq!(
            past[1],
            StopRef { color: ColorRef::Current, at: Some(StopAt::Fraction(1.5)), hint: None }
        );
        assert_eq!(g("linear-gradient(red 0, blue 0)").stops[1].at, Some(StopAt::Fraction(0.0)));
    }

    #[test]
    fn repeating_forms_read_as_the_plain_ones_that_repeat() {
        let r = g("repeating-linear-gradient(45deg, red 0px 9px, white 10px 19px, red 20px)");
        assert!(r.repeating);
        assert_eq!(r.shape, GradientShape::Linear { angle: 45.0 });
        assert_eq!(r.stops.len(), 5);
        assert_eq!(r.stops[4].at, Some(StopAt::Px(20.0)));
        let rings = g("Repeating-Radial-Gradient(circle, red, blue 10px)");
        assert!(rings.repeating && matches!(rings.shape, GradientShape::Radial { circle: true, .. }));
        assert!(!g("linear-gradient(red, blue)").repeating);
        // And in a background, with a colour under it.
        let b = background("repeating-linear-gradient(red 0 5px, blue 5px 10px) white").unwrap();
        assert!(b.image.is_some_and(|i| i.repeating));
    }

    #[test]
    fn radial_gradients_take_shapes_sizes_and_positions() {
        let shape = |t: &str| g(t).shape;
        assert_eq!(shape("radial-gradient(red, blue)"), radial(false, MID, Extent::FarthestCorner));
        assert_eq!(shape("radial-gradient(circle, red, blue)"), radial(true, MID, Extent::FarthestCorner));
        assert_eq!(
            shape("radial-gradient(closest-side, red, blue)"),
            radial(false, MID, Extent::ClosestSide)
        );
        assert_eq!(
            shape("radial-gradient(farthest-side circle, red, blue)"),
            radial(true, MID, Extent::FarthestSide)
        );
        // One length is a circle, two an ellipse, and an ellipse may use %.
        assert_eq!(shape("radial-gradient(40px, red, blue)"), radial(true, MID, Extent::Px(40.0, 40.0)));
        assert_eq!(
            shape("radial-gradient(50% 20px, red, blue)"),
            radial(false, MID, Extent::Lengths(Length::fraction(0.5), Length::px(20.0)))
        );
        assert_eq!(
            shape("radial-gradient(ellipse 30px 10px, red, blue)"),
            radial(false, MID, Extent::Lengths(Length::px(30.0), Length::px(10.0)))
        );
        // Positions: one value, two, keywords either way round, four.
        let at = |t: &str| match g(&format!("radial-gradient({t}, red, blue)")).shape {
            GradientShape::Radial { center, .. } => center,
            s => panic!("{t}: {s:?}"),
        };
        let (f, px) = (Length::fraction, Length::px);
        assert_eq!(at("at left"), [f(0.0), f(0.5)]);
        assert_eq!(at("at top"), [f(0.5), f(0.0)]);
        assert_eq!(at("at 30%"), [f(0.3), f(0.5)]);
        assert_eq!(at("at 30% 20px"), [f(0.3), px(20.0)]);
        assert_eq!(at("at right bottom"), [f(1.0), f(1.0)]);
        assert_eq!(at("at top right"), [f(1.0), f(0.0)]);
        assert_eq!(at("at center left"), [f(0.0), f(0.5)]);
        assert_eq!(at("at left 25%"), [f(0.0), f(0.25)]);
        assert_eq!(at("circle at right 10px bottom 20%"), [Length { fraction: 1.0, px: -10.0 }, f(0.8)]);
        assert_eq!(at("at top 5px left 15px"), [px(15.0), px(5.0)]);
        assert_eq!(at("at -10% 150%"), [f(-0.1), f(1.5)], "outside the box");
    }

    #[test]
    fn conic_gradients_turn_from_an_angle_round_a_position_their_stops_at_angles() {
        let plain = g("conic-gradient(red, blue)");
        assert_eq!(plain.shape, GradientShape::Conic { from: 0.0, center: MID });
        let placed =
            g("repeating-conic-gradient(from 0.25turn at 30% 10px, red 0deg, blue 45deg, red 12.5%)");
        assert!(placed.repeating);
        assert_eq!(
            placed.shape,
            GradientShape::Conic { from: 90.0, center: [Length::fraction(0.3), Length::px(10.0)] }
        );
        let at: Vec<_> = placed.stops.iter().map(|s| s.at).collect();
        assert_eq!(
            at,
            [Some(StopAt::Fraction(0.0)), Some(StopAt::Fraction(0.125)), Some(StopAt::Fraction(0.125))]
        );
        // Either part alone, and `in` a colour space with them.
        assert_eq!(
            g("conic-gradient(at top left, red, blue)").shape,
            GradientShape::Conic { from: 0.0, center: [Length::fraction(0.0); 2] }
        );
        let spaced = g("conic-gradient(in oklch from 45deg, red, blue)");
        assert_eq!(
            (spaced.shape, spaced.space),
            (GradientShape::Conic { from: 45.0, center: MID }, Interp::Oklch)
        );
    }

    #[test]
    fn a_colour_space_and_hints_are_read_where_css_writes_them() {
        assert_eq!(g("linear-gradient(red, blue)").space, Interp::Srgb);
        assert_eq!(g("linear-gradient(in oklab, red, blue)").space, Interp::Oklab);
        let both = g("linear-gradient(to right in oklch shorter hue, red, blue)");
        assert_eq!((both.shape, both.space), (GradientShape::Linear { angle: 90.0 }, Interp::Oklch));
        assert_eq!(
            g("linear-gradient(in srgb 45deg, red, blue)").shape,
            GradientShape::Linear { angle: 45.0 }
        );
        let r = g("radial-gradient(circle in oklab at 10% 20%, red, blue)");
        assert_eq!(r.space, Interp::Oklab);
        assert!(matches!(r.shape, GradientShape::Radial { circle: true, .. }));
        // A hint goes on the stop before it.
        let hinted = g("linear-gradient(red, 20%, blue 50%, 12px, green)");
        let hints: Vec<_> = hinted.stops.iter().map(|s| s.hint).collect();
        assert_eq!(hints, [Some(StopAt::Fraction(0.2)), Some(StopAt::Px(12.0)), None]);
        assert_eq!(g("conic-gradient(red, 90deg, blue)").stops[0].hint, Some(StopAt::Fraction(0.25)));
    }

    #[test]
    fn what_isnt_supported_says_so() {
        for (text, says) in [
            ("conic-gradient(red, blue 10px)", "angles or %, not px"),
            ("conic-gradient(from 10px, red, blue)", "an angle"),
            ("conic-gradient(at left from 10deg, red, blue)", "a position is"),
            ("conic-gradient(sideways, red, blue)", "`from` an angle"),
            ("linear-gradient(red, 30%, 40%, blue)", "between two colour stops"),
            ("linear-gradient(red, blue, 30%)", "between two colour stops"),
            ("linear-gradient(to right in hsl, red, blue)", "other than srgb, oklab and oklch"),
            ("linear-gradient(in oklch longer hue, red, blue)", "only the shorter hue"),
            ("linear-gradient(in, red, blue)", "takes a colour space"),
            ("linear-gradient(red 2em, blue)", "% or px"),
            ("linear-gradient(red, blue 1vw)", "% or px"),
            ("linear-gradient(45, red, blue)", "an angle in deg"),
            ("linear-gradient(1.2fr, red, blue)", "an angle in deg"),
            ("linear-gradient(to top bottom, red, blue)", "left or right, and top or bottom"),
            ("linear-gradient(to, red, blue)", "a side or a corner"),
            ("linear-gradient(red)", "at least two colour stops"),
            ("linear-gradient(red, , blue)", "an empty argument"),
            ("linear-gradient(red, blue", "never closes"),
            ("linear-gradient(10% red, blue)", "its colour, then its position"),
            ("linear-gradient(red 1% 2% 3%, blue)", "up to two positions"),
            ("linear-gradient(a, b, c, d, e, f, g, h, i)", "an angle"),
            (
                "linear-gradient(red, red, red, red, red, red, red, red, red, red, red, red, red, red, red, red, red)",
                "at most 16 stops",
            ),
            (
                "linear-gradient(red 0 10%, red 0 10%, red 0 10%, red 0 10%, red 0 10%, red 0 10%, red 0 10%, red 0 10%, red)",
                "at most 16 stops",
            ),
            ("radial-gradient(circle 50%, red, blue)", "in px, not %"),
            ("radial-gradient(circle 10px 20px, red, blue)", "one radius"),
            ("radial-gradient(ellipse 10px, red, blue)", "two radii"),
            ("radial-gradient(-10px, red, blue)", "can't be negative"),
            ("radial-gradient(circle circle, red, blue)", "once"),
            ("radial-gradient(closest-side 10px, red, blue)", "one size"),
            ("radial-gradient(square, red, blue)", "isn't circle, ellipse"),
            ("radial-gradient(at middle, red, blue)", "a position is"),
            ("radial-gradient(at 10px left, red, blue)", "isn't a position"),
            ("radial-gradient(at top 10px, red, blue)", "after top or bottom"),
            ("radial-gradient(at left 1px 2px 3px, red, blue)", "a position is"),
        ] {
            let e = err(text);
            assert!(e.contains(says), "{text}: {e:?} should say {says:?}");
        }
        // Huge lengths are held to what a box can't overflow on.
        let huge = g("radial-gradient(circle 1e30px at 1e38% -1e38px, red 1e37px, blue)");
        assert_eq!(
            huge.shape,
            radial(true, [Length::fraction(MAX_FRACTION), Length::px(-MAX_PX)], Extent::Px(MAX_PX, MAX_PX))
        );
        assert_eq!(huge.stops[0].at, Some(StopAt::Px(MAX_PX)));
        // Not a gradient at all: someone else's to read.
        assert_eq!(gradient("rgb(1 2 3)"), Ok(None));
        assert_eq!(gradient("#123456"), Ok(None));
    }

    #[test]
    fn background_takes_a_gradient_and_a_colour_in_either_order() {
        let red = || rgb(255, 0, 0);
        let b = background("linear-gradient(red, blue) #00ff00").unwrap();
        assert_eq!(b.color, rgb(0, 255, 0));
        assert_eq!(b.image.map(|i| i.stops.len()), Some(2));
        let b = background("var(--under) radial-gradient(circle, red, blue)").unwrap();
        assert_eq!(b.color, ColorRef::Var("under".into(), None));
        assert!(b.image.is_some());
        // A colour alone: no image, as today; a gradient alone: transparent under it.
        assert_eq!(
            background("red").unwrap(),
            Background { image: None, color: red(), border_box: None, top: None }
        );
        assert_eq!(
            background("linear-gradient(red, blue)").unwrap().color,
            ColorRef::Value(Rgba::TRANSPARENT)
        );
        assert_eq!(
            background("none red").unwrap(),
            Background { image: None, color: red(), border_box: None, top: None }
        );
        for (text, says) in [
            ("url(a.png)", "url() aren't supported"),
            ("linear-gradient(red, blue) no-repeat", "size and repeat"),
            ("linear-gradient(red, blue) center / cover", "background position"),
            ("linear-gradient(red, blue) 10px 20px", "background position"),
            ("linear-gradient(red, blue) fixed", "attachment"),
            ("red, blue", "the top layer is one gradient"),
            ("red padding-box, blue border-box", "a colour isn't supported with the gradient-border idiom"),
            ("red blue", "one colour only"),
            ("linear-gradient(red, blue) linear-gradient(red, blue)", "one image only"),
            ("linear-gradient(red)", "at least two"),
            ("wobbly", "isn't a gradient or a colour"),
        ] {
            let e = background(text).expect_err(text);
            assert!(e.contains(says), "{text}: {e:?} should say {says:?}");
        }
        assert_eq!(image("none"), Ok(None));
        assert!(image("radial-gradient(red, blue)").unwrap().is_some());
        assert!(image("red").unwrap_err().contains("a gradient"), "background-image takes no colour");
    }

    #[test]
    fn the_gradient_border_idiom_is_two_layers_and_nothing_else() {
        let b = background(
            "linear-gradient(white, white) padding-box, linear-gradient(90deg, red, blue) border-box",
        )
        .unwrap();
        assert_eq!(b.image.map(|g| g.stops.len()), Some(2));
        assert_eq!(b.border_box.map(|g| g.shape), Some(GradientShape::Linear { angle: 90.0 }));
        assert_eq!(b.color, ColorRef::Value(Rgba::TRANSPARENT));
        // Origin and clip both, as a browser takes a box twice; any case.
        let twice = "linear-gradient(red, red) padding-box padding-box, \
                     radial-gradient(red, blue) BORDER-BOX border-box";
        assert!(background(twice).unwrap().border_box.is_some());
        for (text, says) in [
            ("linear-gradient(red, red) border-box, linear-gradient(red, blue) padding-box", "idiom"),
            ("linear-gradient(red, red) padding-box, linear-gradient(red, blue)", "idiom"),
            ("linear-gradient(red, red), linear-gradient(red, blue) border-box", "idiom"),
            ("linear-gradient(red, red) content-box, linear-gradient(red, blue) border-box", "idiom"),
            ("linear-gradient(red, red) padding-box, linear-gradient(red, blue) border-box #fff", "a colour"),
            ("white padding-box, linear-gradient(red, blue) border-box", "a colour"),
            ("linear-gradient(red, red) padding-box, linear-gradient(red, blue) border-box, red", "idiom"),
            ("linear-gradient(red, red) padding-box, url(a.png) border-box", "idiom"),
        ] {
            let e = background(text).expect_err(text);
            assert!(e.contains(says), "{text}: {e:?} should say {says:?}");
        }
    }

    #[test]
    fn two_layers_without_boxes_put_a_gradient_over_another() {
        let b = background(
            "linear-gradient(to top, #0004 0px, transparent 12px), linear-gradient(red, blue) white",
        )
        .unwrap();
        assert_eq!(b.top.map(|g| g.shape), Some(GradientShape::Linear { angle: 0.0 }));
        assert_eq!(b.image.map(|g| g.stops.len()), Some(2));
        assert_eq!(b.color, parse_color_ref("white", true).unwrap());
        assert_eq!(b.border_box, None);
        assert_eq!(background("linear-gradient(red, blue)").unwrap().top, None);
        let i = images("radial-gradient(red, blue), repeating-linear-gradient(red 0 5px, blue 5px 10px)")
            .unwrap();
        assert!(i.top.is_some() && i.image.is_some_and(|g| g.repeating));
        assert_eq!(images("none").unwrap(), Images { image: None, top: None });
        for (text, says) in [
            ("red, linear-gradient(red, blue)", "top layer"),
            ("linear-gradient(red, blue) red, linear-gradient(red, blue)", "top layer"),
            ("linear-gradient(red, blue), white", "a gradient under"),
            (
                "linear-gradient(red, blue), linear-gradient(red, blue), linear-gradient(red, blue)",
                "two at most",
            ),
        ] {
            let e = background(text).expect_err(text);
            assert!(e.contains(says), "{text}: {e:?} should say {says:?}");
        }
        assert!(images("linear-gradient(red, blue), red").unwrap_err().contains("each a gradient"));
        assert!(images("linear-gradient(red, blue), none").is_err());
    }

    #[test]
    fn a_border_image_is_a_gradient_and_one_slice() {
        let b = border_image("linear-gradient(red, blue) 1").unwrap();
        assert_eq!((b.source.map(|g| g.stops.len()), b.slice), (Some(2), Length::px(1.0)));
        // Either order, a percentage, stretch; 100% when it doesn't say, as in CSS.
        assert_eq!(
            border_image("25% stretch radial-gradient(red, blue)").unwrap().slice,
            Length::fraction(0.25)
        );
        assert_eq!(
            border_image("linear-gradient(red, blue) stretch stretch").unwrap().slice,
            Length::fraction(1.0)
        );
        assert_eq!(border_image("none").unwrap(), BorderImage { source: None, slice: Length::fraction(1.0) });
        for (text, says) in [
            ("linear-gradient(red, blue) 1 fill", "fill isn't supported"),
            ("linear-gradient(red, blue) 1 round", "other than stretch"),
            ("linear-gradient(red, blue) 1 space", "other than stretch"),
            ("linear-gradient(red, blue) 1 repeat", "other than stretch"),
            ("linear-gradient(red, blue) 1 / 2px", "width and outset"),
            ("linear-gradient(red, blue) 1 / 2px / 3px", "width and outset"),
            ("linear-gradient(red, blue) 1 2", "one slice only"),
            ("linear-gradient(red, blue) -1", "can't be negative"),
            ("url(a.png) 1", "url()"),
            ("linear-gradient(red, blue) linear-gradient(red, blue) 1", "one image only"),
            ("red 1", "isn't a gradient, a slice or stretch"),
            ("linear-gradient(red, blue) 1, linear-gradient(red, blue) 1", "one border image"),
        ] {
            let e = border_image(text).expect_err(text);
            assert!(e.contains(says), "{text}: {e:?} should say {says:?}");
        }
        assert_eq!(border_image_slice("30%"), Ok(Length::fraction(0.3)));
        assert_eq!(border_image_slice("12"), Ok(Length::px(12.0)));
        assert!(border_image_slice("12 fill").unwrap_err().contains("fill"));
        assert!(border_image_slice("1 2 3 4").unwrap_err().contains("one slice"));
        assert!(border_image_slice("12px").unwrap_err().contains("a number or a percentage"));
        assert_eq!(border_image_source("none"), Ok(None));
    }
}
