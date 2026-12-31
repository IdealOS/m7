//! Colours as CSS writes them (CSS Color 4), for style sheets and colour props:
//! `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, the named colours, `transparent`,
//! `rgb()` / `rgba()` and `hsl()` / `hsla()`, each in the legacy form with commas
//! and the modern one with spaces and `/ alpha`, and in the modern form alone
//! `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()` and `color()` in each of its
//! spaces (`display-p3`, `rec2020`, `xyz`...). Keywords and function names are
//! matched without regard to case, as in CSS. Out-of-range values are clamped, and
//! a colour sRGB can't show has each channel clamped, as browsers do it.
//!
//! The SDK's `csscolor.ts` reads the same; `fixtures/css-colors.json`, what Chrome
//! makes of each form, holds both to it.
//!
//! `currentcolor` and `var()` depend on where a colour is used, so the style
//! sheet parser handles them ([`crate::style`]).

use crate::scene::Rgba;

/// The colour `text` names, or `None` if it isn't one of these forms.
pub fn parse(text: &str) -> Option<Rgba> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix('#') {
        return parse_hex(hex);
    }
    if let Some(open) = text.find('(') {
        let args = text[open + 1..].strip_suffix(')')?;
        return match text[..open].to_ascii_lowercase().as_str() {
            "rgb" | "rgba" => parse_rgb(args),
            "hsl" | "hsla" => parse_hsl(args),
            "hwb" => parse_hwb(args),
            "lab" => parse_lab(args, &LAB),
            "lch" => parse_lab(args, &LCH),
            "oklab" => parse_lab(args, &OKLAB),
            "oklch" => parse_lab(args, &OKLCH),
            "color" => parse_color_fn(args),
            _ => None,
        };
    }
    let name = text.to_ascii_lowercase();
    if name == "transparent" {
        return Some(Rgba::TRANSPARENT);
    }
    let i = NAMED.binary_search_by(|(n, _)| (*n).cmp(name.as_str())).ok()?;
    let [r, g, b] = NAMED[i].1;
    Some(Rgba([r, g, b, 255]))
}

/// The digits of a hex colour: 3, 4, 6 or 8 of them.
fn parse_hex(hex: &str) -> Option<Rgba> {
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|d| d * 17);
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    match hex.len() {
        3 => Some(Rgba([digit(0)?, digit(1)?, digit(2)?, 255])),
        4 => Some(Rgba([digit(0)?, digit(1)?, digit(2)?, digit(3)?])),
        6 => Some(Rgba([byte(0)?, byte(2)?, byte(4)?, 255])),
        8 => Some(Rgba([byte(0)?, byte(2)?, byte(4)?, byte(6)?])),
        _ => None,
    }
}

/// A function's arguments: the three components, and the alpha if given. The
/// legacy form separates all four by commas; the modern one separates the
/// components by spaces and puts `/` before the alpha. `legacy` says which.
fn split_args(args: &str) -> Option<(Vec<&str>, Option<&str>, bool)> {
    if args.contains(',') {
        if args.contains('/') {
            return None;
        }
        let mut parts: Vec<&str> = args.split(',').map(str::trim).collect();
        if parts.iter().any(|p| p.is_empty() || p.contains(char::is_whitespace)) {
            return None;
        }
        let alpha = match parts.len() {
            3 => None,
            4 => parts.pop(),
            _ => return None,
        };
        return Some((parts, alpha, true));
    }
    let (components, alpha) = match args.split_once('/') {
        Some((c, a)) => (c, Some(a.trim())),
        None => (args, None),
    };
    let parts: Vec<&str> = components.split_whitespace().collect();
    if parts.len() != 3 || alpha.is_some_and(|a| a.is_empty() || a.contains(char::is_whitespace)) {
        return None;
    }
    Some((parts, alpha, false))
}

/// A number, as CSS writes one: no units, no trailing junk.
fn number(s: &str) -> Option<f32> {
    let n: f32 = s.parse().ok()?;
    let ok = n.is_finite() && !s.contains(['i', 'I', 'n', 'N']);
    ok.then_some(n)
}

/// A percentage's number (`50%` is 50).
fn percentage(s: &str) -> Option<f32> {
    number(s.strip_suffix('%')?)
}

/// An alpha value, 0 to 1: a number, a percentage, or `none` (0) in the modern form.
fn alpha(s: Option<&str>, legacy: bool) -> Option<f32> {
    let Some(s) = s else { return Some(1.0) };
    if !legacy && s.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    let a = percentage(s).map(|p| p / 100.0).or_else(|| number(s))?;
    Some(a.clamp(0.0, 1.0))
}

/// A channel from 0 to 1 as a byte, rounded as browsers round it.
fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn parse_rgb(args: &str) -> Option<Rgba> {
    let (parts, a, legacy) = split_args(args)?;
    let percents = parts.iter().filter(|p| p.ends_with('%')).count();
    // The legacy form takes three numbers or three percentages, not a mix.
    if legacy && percents != 0 && percents != 3 {
        return None;
    }
    let channel = |s: &str| -> Option<f32> {
        if !legacy && s.eq_ignore_ascii_case("none") {
            return Some(0.0);
        }
        percentage(s).map(|p| p / 100.0).or_else(|| number(s).map(|n| n / 255.0))
    };
    Some(Rgba([
        byte(channel(parts[0])?),
        byte(channel(parts[1])?),
        byte(channel(parts[2])?),
        byte(alpha(a, legacy)?),
    ]))
}

/// A hue in degrees: a number, or an angle in `deg`, `rad`, `grad` or `turn`.
fn hue(s: &str) -> Option<f32> {
    let lower = s.to_ascii_lowercase();
    let unit =
        |suffix: &str, per_degree: f32| lower.strip_suffix(suffix).and_then(number).map(|n| n / per_degree);
    unit("deg", 1.0)
        .or_else(|| unit("grad", 400.0 / 360.0))
        .or_else(|| unit("rad", std::f32::consts::PI / 180.0))
        .or_else(|| unit("turn", 1.0 / 360.0))
        .or_else(|| number(s))
}

fn parse_hsl(args: &str) -> Option<Rgba> {
    let (parts, a, legacy) = split_args(args)?;
    let none = |s: &str| !legacy && s.eq_ignore_ascii_case("none");
    let h = if none(parts[0]) { 0.0 } else { hue(parts[0])? };
    // Saturation and lightness: percentages, or (in the modern form) plain numbers
    // read as percentages.
    let pct = |s: &str| -> Option<f32> {
        if none(s) {
            return Some(0.0);
        }
        percentage(s).or_else(|| if legacy { None } else { number(s) }).map(|p| (p / 100.0).clamp(0.0, 1.0))
    };
    let (s, l) = (pct(parts[1])?, pct(parts[2])?);
    let [r, g, b] = hsl_to_rgb(h, s, l);
    Some(Rgba([byte(r), byte(g), byte(b), byte(alpha(a, legacy)?)]))
}

/// The CSS Color 4 conversion: hue in degrees, saturation and lightness 0 to 1.
fn hsl_to_rgb(hue: f32, sat: f32, light: f32) -> [f32; 3] {
    let hue = hue.rem_euclid(360.0);
    let f = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        let a = sat * light.min(1.0 - light);
        light - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}

/// `hwb()`: a hue, and how much white and black is mixed into it. More than the
/// whole of the two together is a grey.
fn parse_hwb(args: &str) -> Option<Rgba> {
    let (parts, a) = modern_args(args)?;
    let h = if is_none(parts[0]) { 0.0 } else { hue(parts[0])? };
    let part = |s: &str| amount(s, 100.0).map(|p| (p / 100.0).clamp(0.0, 1.0));
    let (w, k) = (part(parts[1])?, part(parts[2])?);
    let rgb =
        if w + k >= 1.0 { [w / (w + k); 3] } else { hsl_to_rgb(h, 1.0, 0.5).map(|c| c * (1.0 - w - k) + w) };
    Some(Rgba([byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), byte(alpha(a, false)?)]))
}

/// One of the Lab family's functions: what 100% of its lightness and of its other
/// components is, whether those are a chroma and a hue, and whether it's Oklab.
struct LabForm {
    light: f32,
    other: f32,
    polar: bool,
    ok: bool,
}

const LAB: LabForm = LabForm { light: 100.0, other: 125.0, polar: false, ok: false };
const LCH: LabForm = LabForm { light: 100.0, other: 150.0, polar: true, ok: false };
const OKLAB: LabForm = LabForm { light: 1.0, other: 0.4, polar: false, ok: true };
const OKLCH: LabForm = LabForm { light: 1.0, other: 0.4, polar: true, ok: true };

fn parse_lab(args: &str, form: &LabForm) -> Option<Rgba> {
    let (parts, a) = modern_args(args)?;
    let l = f64::from(amount(parts[0], form.light)?.clamp(0.0, form.light));
    let first = f64::from(amount(parts[1], form.other)?);
    let (x, y) = if form.polar {
        let h = if is_none(parts[2]) { 0.0 } else { hue(parts[2])? };
        let (sin, cos) = f64::from(h).to_radians().sin_cos();
        (first.max(0.0) * cos, first.max(0.0) * sin)
    } else {
        (first, f64::from(amount(parts[2], form.other)?))
    };
    let linear =
        if form.ok { oklab_to_linear([l, x, y]) } else { times(&XYZ_TO_SRGB, lab_to_xyz([l, x, y])) };
    Some(from_linear(linear, alpha(a, false)?))
}

/// `color(space r g b / alpha)`, its components 0 to 1 or percentages.
fn parse_color_fn(args: &str) -> Option<Rgba> {
    let (space, rest) = args.trim_start().split_once(char::is_whitespace)?;
    let (parts, a) = modern_args(rest)?;
    let mut c = [0.0; 3];
    for (to, part) in c.iter_mut().zip(&parts) {
        *to = f64::from(amount(part, 1.0)?);
    }
    let a = alpha(a, false)?;
    // `curve` undoes a space's own gamma, keeping the sign of what's out of range.
    let curve = |f: fn(f64) -> f64| c.map(|v| f(v.abs()).copysign(v));
    let xyz = match space.to_ascii_lowercase().as_str() {
        "srgb" => return Some(from_linear(curve(srgb_to_linear), a)),
        "srgb-linear" => return Some(from_linear(c, a)),
        "display-p3" => times(&P3_TO_XYZ, curve(srgb_to_linear)),
        "a98-rgb" => times(&A98_TO_XYZ, curve(|v| v.powf(563.0 / 256.0))),
        "prophoto-rgb" => {
            let linear = curve(|v| if v <= 16.0 / 512.0 { v / 16.0 } else { v.powf(1.8) });
            times(&D50_TO_D65, times(&PROPHOTO_TO_XYZ_D50, linear))
        }
        "rec2020" => times(&REC2020_TO_XYZ, curve(rec2020_to_linear)),
        "xyz" | "xyz-d65" => c,
        "xyz-d50" => times(&D50_TO_D65, c),
        _ => return None,
    };
    Some(from_linear(times(&XYZ_TO_SRGB, xyz), a))
}

/// The arguments of a function that has no legacy form.
fn modern_args(args: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let (parts, a, legacy) = split_args(args)?;
    (!legacy).then_some((parts, a))
}

fn is_none(s: &str) -> bool {
    s.eq_ignore_ascii_case("none")
}

/// A component of a modern function: a number, a percentage of `whole`, or `none` (0).
fn amount(s: &str, whole: f32) -> Option<f32> {
    if is_none(s) {
        return Some(0.0);
    }
    percentage(s).map(|p| p / 100.0 * whole).or_else(|| number(s))
}

type Matrix = [[f64; 3]; 3];

fn times(m: &Matrix, v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn srgb_to_linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn rec2020_to_linear(v: f64) -> f64 {
    const ALPHA: f64 = 1.09929682680944;
    const BETA: f64 = 0.018053968510807;
    if v < BETA * 4.5 { v / 4.5 } else { ((v + ALPHA - 1.0) / ALPHA).powf(1.0 / 0.45) }
}

/// A colour in linear sRGB as bytes, what's out of range clamped.
fn from_linear(rgb: [f64; 3], alpha: f32) -> Rgba {
    let [r, g, b] = rgb.map(|v| {
        let v = v.clamp(0.0, 1.0);
        byte((if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) as f32)
    });
    Rgba([r, g, b, byte(alpha)])
}

/// Björn Ottosson's matrices, as [`crate::anim`] has them for bytes.
fn oklab_to_linear([l, a, b]: [f64; 3]) -> [f64; 3] {
    let lms = [
        l + 0.3963377774 * a + 0.2158037573 * b,
        l - 0.1055613458 * a - 0.0638541728 * b,
        l - 0.0894841775 * a - 1.291485548 * b,
    ];
    times(
        &[
            [4.0767416621, -3.3077115913, 0.2309699292],
            [-1.2684380046, 2.6097574011, -0.3413193965],
            [-0.0041960863, -0.7034186147, 1.707614701],
        ],
        lms.map(|v| v * v * v),
    )
}

/// CIE Lab, whose white is D50, as XYZ with a D65 white.
fn lab_to_xyz([l, a, b]: [f64; 3]) -> [f64; 3] {
    const KAPPA: f64 = 24389.0 / 27.0;
    const EPSILON: f64 = 216.0 / 24389.0;
    let fy = (l + 16.0) / 116.0;
    let f = |v: f64| if v.powi(3) > EPSILON { v.powi(3) } else { (116.0 * v - 16.0) / KAPPA };
    let y = if l > KAPPA * EPSILON { fy.powi(3) } else { l / KAPPA };
    // D50's own x and z, for a y of 1.
    let white = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];
    times(&D50_TO_D65, [f(fy + a / 500.0) * white[0], y, f(fy - b / 200.0) * white[2]])
}

// CSS Color 4's matrices (section 17, "Sample code for colour conversions").
const XYZ_TO_SRGB: Matrix = [
    [12831.0 / 3959.0, -329.0 / 214.0, -1974.0 / 3959.0],
    [-851781.0 / 878810.0, 1648619.0 / 878810.0, 36519.0 / 878810.0],
    [705.0 / 12673.0, -2585.0 / 12673.0, 705.0 / 667.0],
];
const D50_TO_D65: Matrix = [
    [0.955473421488075, -0.02309845494876471, 0.06325924320057072],
    [-0.0283697093338637, 1.0099953980813041, 0.021041441191917323],
    [0.012314014864481998, -0.020507649298898964, 1.330365926242124],
];
const P3_TO_XYZ: Matrix = [
    [608311.0 / 1250200.0, 189793.0 / 714400.0, 198249.0 / 1000160.0],
    [35783.0 / 156275.0, 247089.0 / 357200.0, 198249.0 / 2500400.0],
    [0.0, 32229.0 / 714400.0, 5220557.0 / 5000800.0],
];
const A98_TO_XYZ: Matrix = [
    [573536.0 / 994567.0, 263643.0 / 1420810.0, 187206.0 / 994567.0],
    [591459.0 / 1989134.0, 6239551.0 / 9945670.0, 374412.0 / 4972835.0],
    [53769.0 / 1989134.0, 351524.0 / 4972835.0, 4929758.0 / 4972835.0],
];
const PROPHOTO_TO_XYZ_D50: Matrix = [
    [0.7977666449006423, 0.13518129740053308, 0.0313477341283922],
    [0.2880748288194013, 0.711835234241873, 0.00008993693872564],
    [0.0, 0.0, 0.8251046025104602],
];
const REC2020_TO_XYZ: Matrix = [
    [63426534.0 / 99577255.0, 20160776.0 / 139408157.0, 47086771.0 / 278816314.0],
    [26158966.0 / 99577255.0, 472592308.0 / 697040785.0, 8267143.0 / 139408157.0],
    [0.0, 19567812.0 / 697040785.0, 295819943.0 / 278816314.0],
];

/// The named colours of CSS Color 4, sorted by name for a binary search.
const NAMED: [(&str, [u8; 3]); 148] = [
    ("aliceblue", [0xf0, 0xf8, 0xff]),
    ("antiquewhite", [0xfa, 0xeb, 0xd7]),
    ("aqua", [0x00, 0xff, 0xff]),
    ("aquamarine", [0x7f, 0xff, 0xd4]),
    ("azure", [0xf0, 0xff, 0xff]),
    ("beige", [0xf5, 0xf5, 0xdc]),
    ("bisque", [0xff, 0xe4, 0xc4]),
    ("black", [0x00, 0x00, 0x00]),
    ("blanchedalmond", [0xff, 0xeb, 0xcd]),
    ("blue", [0x00, 0x00, 0xff]),
    ("blueviolet", [0x8a, 0x2b, 0xe2]),
    ("brown", [0xa5, 0x2a, 0x2a]),
    ("burlywood", [0xde, 0xb8, 0x87]),
    ("cadetblue", [0x5f, 0x9e, 0xa0]),
    ("chartreuse", [0x7f, 0xff, 0x00]),
    ("chocolate", [0xd2, 0x69, 0x1e]),
    ("coral", [0xff, 0x7f, 0x50]),
    ("cornflowerblue", [0x64, 0x95, 0xed]),
    ("cornsilk", [0xff, 0xf8, 0xdc]),
    ("crimson", [0xdc, 0x14, 0x3c]),
    ("cyan", [0x00, 0xff, 0xff]),
    ("darkblue", [0x00, 0x00, 0x8b]),
    ("darkcyan", [0x00, 0x8b, 0x8b]),
    ("darkgoldenrod", [0xb8, 0x86, 0x0b]),
    ("darkgray", [0xa9, 0xa9, 0xa9]),
    ("darkgreen", [0x00, 0x64, 0x00]),
    ("darkgrey", [0xa9, 0xa9, 0xa9]),
    ("darkkhaki", [0xbd, 0xb7, 0x6b]),
    ("darkmagenta", [0x8b, 0x00, 0x8b]),
    ("darkolivegreen", [0x55, 0x6b, 0x2f]),
    ("darkorange", [0xff, 0x8c, 0x00]),
    ("darkorchid", [0x99, 0x32, 0xcc]),
    ("darkred", [0x8b, 0x00, 0x00]),
    ("darksalmon", [0xe9, 0x96, 0x7a]),
    ("darkseagreen", [0x8f, 0xbc, 0x8f]),
    ("darkslateblue", [0x48, 0x3d, 0x8b]),
    ("darkslategray", [0x2f, 0x4f, 0x4f]),
    ("darkslategrey", [0x2f, 0x4f, 0x4f]),
    ("darkturquoise", [0x00, 0xce, 0xd1]),
    ("darkviolet", [0x94, 0x00, 0xd3]),
    ("deeppink", [0xff, 0x14, 0x93]),
    ("deepskyblue", [0x00, 0xbf, 0xff]),
    ("dimgray", [0x69, 0x69, 0x69]),
    ("dimgrey", [0x69, 0x69, 0x69]),
    ("dodgerblue", [0x1e, 0x90, 0xff]),
    ("firebrick", [0xb2, 0x22, 0x22]),
    ("floralwhite", [0xff, 0xfa, 0xf0]),
    ("forestgreen", [0x22, 0x8b, 0x22]),
    ("fuchsia", [0xff, 0x00, 0xff]),
    ("gainsboro", [0xdc, 0xdc, 0xdc]),
    ("ghostwhite", [0xf8, 0xf8, 0xff]),
    ("gold", [0xff, 0xd7, 0x00]),
    ("goldenrod", [0xda, 0xa5, 0x20]),
    ("gray", [0x80, 0x80, 0x80]),
    ("green", [0x00, 0x80, 0x00]),
    ("greenyellow", [0xad, 0xff, 0x2f]),
    ("grey", [0x80, 0x80, 0x80]),
    ("honeydew", [0xf0, 0xff, 0xf0]),
    ("hotpink", [0xff, 0x69, 0xb4]),
    ("indianred", [0xcd, 0x5c, 0x5c]),
    ("indigo", [0x4b, 0x00, 0x82]),
    ("ivory", [0xff, 0xff, 0xf0]),
    ("khaki", [0xf0, 0xe6, 0x8c]),
    ("lavender", [0xe6, 0xe6, 0xfa]),
    ("lavenderblush", [0xff, 0xf0, 0xf5]),
    ("lawngreen", [0x7c, 0xfc, 0x00]),
    ("lemonchiffon", [0xff, 0xfa, 0xcd]),
    ("lightblue", [0xad, 0xd8, 0xe6]),
    ("lightcoral", [0xf0, 0x80, 0x80]),
    ("lightcyan", [0xe0, 0xff, 0xff]),
    ("lightgoldenrodyellow", [0xfa, 0xfa, 0xd2]),
    ("lightgray", [0xd3, 0xd3, 0xd3]),
    ("lightgreen", [0x90, 0xee, 0x90]),
    ("lightgrey", [0xd3, 0xd3, 0xd3]),
    ("lightpink", [0xff, 0xb6, 0xc1]),
    ("lightsalmon", [0xff, 0xa0, 0x7a]),
    ("lightseagreen", [0x20, 0xb2, 0xaa]),
    ("lightskyblue", [0x87, 0xce, 0xfa]),
    ("lightslategray", [0x77, 0x88, 0x99]),
    ("lightslategrey", [0x77, 0x88, 0x99]),
    ("lightsteelblue", [0xb0, 0xc4, 0xde]),
    ("lightyellow", [0xff, 0xff, 0xe0]),
    ("lime", [0x00, 0xff, 0x00]),
    ("limegreen", [0x32, 0xcd, 0x32]),
    ("linen", [0xfa, 0xf0, 0xe6]),
    ("magenta", [0xff, 0x00, 0xff]),
    ("maroon", [0x80, 0x00, 0x00]),
    ("mediumaquamarine", [0x66, 0xcd, 0xaa]),
    ("mediumblue", [0x00, 0x00, 0xcd]),
    ("mediumorchid", [0xba, 0x55, 0xd3]),
    ("mediumpurple", [0x93, 0x70, 0xdb]),
    ("mediumseagreen", [0x3c, 0xb3, 0x71]),
    ("mediumslateblue", [0x7b, 0x68, 0xee]),
    ("mediumspringgreen", [0x00, 0xfa, 0x9a]),
    ("mediumturquoise", [0x48, 0xd1, 0xcc]),
    ("mediumvioletred", [0xc7, 0x15, 0x85]),
    ("midnightblue", [0x19, 0x19, 0x70]),
    ("mintcream", [0xf5, 0xff, 0xfa]),
    ("mistyrose", [0xff, 0xe4, 0xe1]),
    ("moccasin", [0xff, 0xe4, 0xb5]),
    ("navajowhite", [0xff, 0xde, 0xad]),
    ("navy", [0x00, 0x00, 0x80]),
    ("oldlace", [0xfd, 0xf5, 0xe6]),
    ("olive", [0x80, 0x80, 0x00]),
    ("olivedrab", [0x6b, 0x8e, 0x23]),
    ("orange", [0xff, 0xa5, 0x00]),
    ("orangered", [0xff, 0x45, 0x00]),
    ("orchid", [0xda, 0x70, 0xd6]),
    ("palegoldenrod", [0xee, 0xe8, 0xaa]),
    ("palegreen", [0x98, 0xfb, 0x98]),
    ("paleturquoise", [0xaf, 0xee, 0xee]),
    ("palevioletred", [0xdb, 0x70, 0x93]),
    ("papayawhip", [0xff, 0xef, 0xd5]),
    ("peachpuff", [0xff, 0xda, 0xb9]),
    ("peru", [0xcd, 0x85, 0x3f]),
    ("pink", [0xff, 0xc0, 0xcb]),
    ("plum", [0xdd, 0xa0, 0xdd]),
    ("powderblue", [0xb0, 0xe0, 0xe6]),
    ("purple", [0x80, 0x00, 0x80]),
    ("rebeccapurple", [0x66, 0x33, 0x99]),
    ("red", [0xff, 0x00, 0x00]),
    ("rosybrown", [0xbc, 0x8f, 0x8f]),
    ("royalblue", [0x41, 0x69, 0xe1]),
    ("saddlebrown", [0x8b, 0x45, 0x13]),
    ("salmon", [0xfa, 0x80, 0x72]),
    ("sandybrown", [0xf4, 0xa4, 0x60]),
    ("seagreen", [0x2e, 0x8b, 0x57]),
    ("seashell", [0xff, 0xf5, 0xee]),
    ("sienna", [0xa0, 0x52, 0x2d]),
    ("silver", [0xc0, 0xc0, 0xc0]),
    ("skyblue", [0x87, 0xce, 0xeb]),
    ("slateblue", [0x6a, 0x5a, 0xcd]),
    ("slategray", [0x70, 0x80, 0x90]),
    ("slategrey", [0x70, 0x80, 0x90]),
    ("snow", [0xff, 0xfa, 0xfa]),
    ("springgreen", [0x00, 0xff, 0x7f]),
    ("steelblue", [0x46, 0x82, 0xb4]),
    ("tan", [0xd2, 0xb4, 0x8c]),
    ("teal", [0x00, 0x80, 0x80]),
    ("thistle", [0xd8, 0xbf, 0xd8]),
    ("tomato", [0xff, 0x63, 0x47]),
    ("turquoise", [0x40, 0xe0, 0xd0]),
    ("violet", [0xee, 0x82, 0xee]),
    ("wheat", [0xf5, 0xde, 0xb3]),
    ("white", [0xff, 0xff, 0xff]),
    ("whitesmoke", [0xf5, 0xf5, 0xf5]),
    ("yellow", [0xff, 0xff, 0x00]),
    ("yellowgreen", [0x9a, 0xcd, 0x32]),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> Option<Rgba> {
        Some(Rgba([r, g, b, a]))
    }

    #[test]
    fn the_named_colours_are_sorted_and_complete() {
        assert!(NAMED.windows(2).all(|w| w[0].0 < w[1].0), "sorted, no repeats");
        assert_eq!(parse("rebeccapurple"), rgba(0x66, 0x33, 0x99, 255));
        assert_eq!(parse("RED"), rgba(255, 0, 0, 255), "keywords ignore case");
        assert_eq!(parse("Transparent"), Some(Rgba::TRANSPARENT));
        assert_eq!(parse("grey"), parse("gray"));
        assert_eq!(parse("reddish"), None);
    }

    #[test]
    fn hex_takes_three_four_six_or_eight_digits() {
        assert_eq!(parse("#f80"), rgba(0xff, 0x88, 0x00, 255));
        assert_eq!(parse("#f808"), rgba(0xff, 0x88, 0x00, 0x88));
        assert_eq!(parse("#FF8800"), rgba(0xff, 0x88, 0x00, 255));
        assert_eq!(parse("#ff880080"), rgba(0xff, 0x88, 0x00, 0x80));
        for bad in ["#", "#ff", "#fffff", "#fffffff", "#ggg", "#+12", "#ff 88"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn rgb_in_the_legacy_and_the_modern_form() {
        let orange = rgba(255, 128, 0, 255);
        assert_eq!(parse("rgb(255, 128, 0)"), orange);
        assert_eq!(parse("rgb(255 128 0)"), orange);
        assert_eq!(parse("RGB(100%, 50.2%, 0%)"), orange);
        assert_eq!(parse("rgba(255, 128, 0, 0.5)"), rgba(255, 128, 0, 128));
        assert_eq!(parse("rgb(255 128 0 / 50%)"), rgba(255, 128, 0, 128));
        assert_eq!(parse("rgba(255 128 0)"), orange, "rgba is rgb");
        // The modern form mixes numbers and percentages, and takes `none`.
        assert_eq!(parse("rgb(100% 128 none / none)"), rgba(255, 128, 0, 0));
        // Out of range is clamped; fractions round.
        assert_eq!(parse("rgb(300, -20, 127.5)"), rgba(255, 0, 128, 255));
        assert_eq!(parse("rgb(0 0 0 / 2)"), rgba(0, 0, 0, 255));
        for bad in [
            "rgb(255, 50%, 0)",   // legacy mixes
            "rgb(255, 128)",      // too few
            "rgb(1, 2, 3, 4, 5)", // too many
            "rgb(1 2 3, 4)",      // both forms
            "rgb(1, 2, 3 / 4)",   // both forms
            "rgb(none, 0, 0)",    // none is modern only
            "rgb(1 2 3 4)",       // alpha needs its slash
            "rgb(1 2 3 /)",       // and a value after it
            "rgb(1px 2 3)",       // no units
            "rgb(1 2 3",          // unclosed
            "rgb(nan 2 3)",
            "rgb(inf 2 3)",
            "color-mix(in srgb, red, blue)", // other functions
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn hsl_in_the_legacy_and_the_modern_form() {
        let red = rgba(255, 0, 0, 255);
        assert_eq!(parse("hsl(0, 100%, 50%)"), red);
        assert_eq!(parse("hsl(0 100% 50%)"), red);
        assert_eq!(parse("hsl(360deg 100 50)"), red, "modern takes plain numbers");
        assert_eq!(parse("hsl(120, 100%, 25%)"), rgba(0, 128, 0, 255));
        assert_eq!(parse("hsl(240 100% 50%)"), rgba(0, 0, 255, 255));
        assert_eq!(parse("hsl(0.5turn 100% 50%)"), rgba(0, 255, 255, 255));
        assert_eq!(parse("hsl(3.14159rad 100% 50%)"), rgba(0, 255, 255, 255));
        assert_eq!(parse("hsl(200grad 100% 50%)"), rgba(0, 255, 255, 255));
        assert_eq!(parse("hsl(-120 100% 50%)"), rgba(0, 0, 255, 255), "hues wrap");
        assert_eq!(parse("hsla(30, 100%, 50%, 0.5)"), rgba(255, 128, 0, 128));
        assert_eq!(parse("hsl(30 100% 50% / 25%)"), rgba(255, 128, 0, 64));
        assert_eq!(parse("hsl(0 0% 50%)"), rgba(128, 128, 128, 255), "grey");
        assert_eq!(parse("hsl(0 150% 120%)"), rgba(255, 255, 255, 255), "clamped");
        assert_eq!(parse("hsl(none none 50%)"), rgba(128, 128, 128, 255));
        for bad in
            ["hsl(0, 100, 50)", "hsl(0, 100%)", "hsl(0deg, 100% 50%)", "hsl(red 100% 50%)", "hsl(0 1px 50%)"]
        {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    /// What Chrome makes of each form (and csscolor.ts, held to the same file).
    #[test]
    fn every_form_comes_to_what_chrome_shows() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../../fixtures/css-colors.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let css = case["css"].as_str().unwrap();
            let Some(Rgba([r, g, b, 255])) = parse(css) else { panic!("{css}: {:?}", parse(css)) };
            for (got, want) in [r, g, b].iter().zip(case["rgb"].as_array().unwrap()) {
                let off = i64::from(*got) - want.as_i64().unwrap();
                assert!(off.abs() <= 1, "{css}: {:?}, not {}", [r, g, b], case["rgb"]);
            }
        }
    }

    #[test]
    fn the_modern_functions_take_alpha_and_refuse_what_css_does() {
        assert_eq!(parse("OKLCH(100% 0 0 / 50%)"), rgba(255, 255, 255, 128));
        assert_eq!(parse("color(display-p3 1 1 1 / 0.25)"), rgba(255, 255, 255, 64));
        assert_eq!(parse("hwb(0 0% 0% / none)"), rgba(255, 0, 0, 0));
        for bad in [
            "hwb(0, 0%, 0%)",       // no legacy form
            "oklab(0.5, 0.1, 0.1)", // no legacy form
            "oklch(0.5 0.1)",       // too few
            "oklch(0.5 0.1 20%)",   // a hue isn't a percentage
            "oklab(0.5 0.1 20deg)", // nor is b an angle
            "lab(50% 1px 2)",       // no units
            "color(0.1 0.2 0.3)",   // no space
            "color(srgb 0.1 0.2)",  // too few
            "color(cmyk 0.1 0.2 0.3)",
            "color()",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
