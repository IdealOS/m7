//! A page as SVG.

use std::fmt::Write as _;

use kurbo::{Affine, BezPath, Cap, Join, PathEl, Point, Rect, Shape as _};

use crate::gradient::{Along, Gradient, farthest};
use crate::{Blend, File, Group, How, Ink, Item, MaskBy, Page, Picture, Rgba, Shape, Text};

/// How many wedges a conic gradient is made of, as SVG has none.
const WEDGES: usize = 180;

/// `page` as an SVG file, called `title`.
///
/// Text is its letters' outlines, named by what it says for a screen reader: an SVG
/// can't count on the font.
pub fn svg(page: &Page, title: &str) -> String {
    let mut w = Writer { defs: String::new(), body: String::new(), made: 0 };
    w.items(&page.items);
    let (pw, ph) = (num(page.width, 3), num(page.height, 3));
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{pw}\" height=\"{ph}\" viewBox=\"0 0 {pw} {ph}\">\n"
    );
    if !title.is_empty() {
        let _ = writeln!(out, "<title>{}</title>", escaped(title));
    }
    if !w.defs.is_empty() {
        let _ = write!(out, "<defs>\n{}</defs>\n", w.defs);
    }
    out.push_str(&w.body);
    out.push_str("</svg>\n");
    out
}

struct Writer {
    defs: String,
    body: String,
    made: usize,
}

/// `v` with at most `places` decimals.
fn num(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" { "0".to_owned() } else { s.to_owned() }
}

/// The decimals it takes to place things to a hundred-thousandth of `size`.
fn places(size: f64) -> usize {
    (5.0 - size.max(1e-6).log10().ceil()).clamp(0.0, 9.0) as usize
}

fn data(path: &BezPath) -> String {
    let b = path.bounding_box();
    let places = places(b.width().max(b.height()));
    let mut out = String::new();
    let mut put = |letter: char, points: &[Point]| {
        out.push(letter);
        for (i, v) in points.iter().flat_map(|p| [p.x, p.y]).enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(&num(v, places));
        }
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => put('M', &[p]),
            PathEl::LineTo(p) => put('L', &[p]),
            PathEl::QuadTo(a, p) => put('Q', &[a, p]),
            PathEl::CurveTo(a, b, p) => put('C', &[a, b, p]),
            PathEl::ClosePath => put('Z', &[]),
        }
    }
    out
}

fn escaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // XML has no way to write the rest.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn alpha(c: Rgba) -> f64 {
    f64::from(c[3]) / 255.0
}

/// ` name="value"`, or nothing for what it is unless set.
fn unless(name: &str, value: f64, usual: f64) -> String {
    if (value - usual).abs() < 1e-6 { String::new() } else { format!(" {name}=\"{}\"", num(value, 4)) }
}

fn matrix(t: Affine) -> String {
    if t == Affine::IDENTITY {
        return String::new();
    }
    let c = t.as_coeffs();
    if c[..4] == [1.0, 0.0, 0.0, 1.0] {
        return format!(" transform=\"translate({} {})\"", num(c[4], 4), num(c[5], 4));
    }
    let all: Vec<String> = c.iter().enumerate().map(|(i, v)| num(*v, if i < 4 { 8 } else { 4 })).collect();
    format!(" transform=\"matrix({})\"", all.join(" "))
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = u32::from(c[0]) << 16
            | u32::from(c.get(1).copied().unwrap_or(0)) << 8
            | u32::from(c.get(2).copied().unwrap_or(0));
        for i in 0..4 {
            out.push(if i <= c.len() { LETTERS[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

impl Writer {
    fn id(&mut self, kind: &str) -> String {
        self.made += 1;
        format!("{kind}{}", self.made)
    }

    fn items(&mut self, items: &[Item]) {
        for item in items {
            match item {
                Item::Shape(s) => self.shape(s),
                Item::Text(t) => self.text(t),
                Item::Picture(p) => self.picture(p),
                Item::Group(g) => self.group(g),
                Item::Link { .. } => {}
            }
        }
    }

    /// What `f` writes, apart from what's written so far.
    fn aside(&mut self, f: impl FnOnce(&mut Self)) -> String {
        let body = std::mem::take(&mut self.body);
        f(self);
        std::mem::replace(&mut self.body, body)
    }

    fn shape(&mut self, s: &Shape) {
        if let Ink::Gradient(g) = &s.ink
            && let Along::Turn { center, from } = g.along
        {
            return self.wedges(s, g, center, from);
        }
        let ink = self.ink(&s.ink, s.path.bounding_box());
        let look = match &s.how {
            How::Fill { even_odd } => {
                let (paint, seen) = ink;
                let rule = if *even_odd { " fill-rule=\"evenodd\"" } else { "" };
                format!(" fill=\"{paint}\"{}{rule}", unless("fill-opacity", seen, 1.0))
            }
            How::Stroke(k) => {
                let (paint, seen) = ink;
                let mut out = format!(" fill=\"none\" stroke=\"{paint}\"");
                out += &unless("stroke-opacity", seen, 1.0);
                out += &unless("stroke-width", k.width, 1.0);
                out += match k.start_cap {
                    Cap::Butt => "",
                    Cap::Round => " stroke-linecap=\"round\"",
                    Cap::Square => " stroke-linecap=\"square\"",
                };
                out += match k.join {
                    Join::Miter => "",
                    Join::Round => " stroke-linejoin=\"round\"",
                    Join::Bevel => " stroke-linejoin=\"bevel\"",
                };
                out += &unless("stroke-miterlimit", k.miter_limit, 4.0);
                if !k.dash_pattern.is_empty() {
                    let dash: Vec<String> = k.dash_pattern.iter().map(|d| num(*d, 4)).collect();
                    let _ = write!(out, " stroke-dasharray=\"{}\"", dash.join(" "));
                    out += &unless("stroke-dashoffset", k.dash_offset, 0.0);
                }
                out
            }
        };
        let blur = if s.blur > 0.0 {
            let id = self.id("blur");
            let around = Item::Shape(s.clone()).bounds().unwrap_or(Rect::ZERO).inflate(s.blur, s.blur);
            let _ = writeln!(
                self.defs,
                "<filter id=\"{id}\" filterUnits=\"userSpaceOnUse\"{} color-interpolation-filters=\"sRGB\">\
                 <feGaussianBlur stdDeviation=\"{}\"/></filter>",
                box_of(around),
                num(s.blur / 2.0, 4)
            );
            format!(" filter=\"url(#{id})\"")
        } else {
            String::new()
        };
        let _ = writeln!(self.body, "<path d=\"{}\"{look}{blur}/>", data(&s.path));
    }

    /// A shape in a conic gradient: wedges, cut to it.
    fn wedges(&mut self, s: &Shape, g: &Gradient, center: Point, from: f64) {
        let (path, even_odd) = match &s.how {
            How::Fill { even_odd } => (s.path.clone(), *even_odd),
            How::Stroke(k) => {
                let size = s.path.bounding_box();
                let fine = size.width().max(size.height()).max(1e-3) / 5000.0;
                (kurbo::stroke(s.path.iter(), k, &kurbo::StrokeOpts::default(), fine), false)
            }
        };
        let b = path.bounding_box();
        let clip = self.clip(&path, even_odd);
        let far = farthest(b, center, (1.0, 1.0)) * 1.01;
        let at = |turn: f64| {
            let (sin, cos) = (from + turn * 360.0).to_radians().sin_cos();
            Point::new(center.x + sin * far, center.y - cos * far)
        };
        let _ = writeln!(self.body, "<g{clip} shape-rendering=\"crispEdges\">");
        for i in 0..WEDGES {
            let (a, b) = (i as f64 / WEDGES as f64, (i + 1) as f64 / WEDGES as f64);
            let c = g.color((a + b) / 2.0);
            let mut wedge = BezPath::new();
            wedge.move_to(center);
            wedge.line_to(at(a));
            wedge.line_to(at(b));
            wedge.close_path();
            let seen = unless("fill-opacity", alpha(c), 1.0);
            let _ = writeln!(self.body, "<path d=\"{}\" fill=\"{}\"{seen}/>", data(&wedge), hex(c));
        }
        self.body.push_str("</g>\n");
    }

    /// What draws in `ink` over `on`, and how much it shows.
    fn ink(&mut self, ink: &Ink, on: Rect) -> (String, f64) {
        let g = match ink {
            Ink::Solid(c) => return (hex(*c), alpha(*c)),
            Ink::Gradient(g) => g,
        };
        let id = self.id("ink");
        let unrolled;
        let g = match g.along {
            Along::Rings { center, radii } if g.repeating => {
                unrolled = g.unrolled(farthest(on, center, radii));
                &unrolled
            }
            _ => g,
        };
        let Some((stops, from, to)) = g.fitted() else { return ("none".into(), 1.0) };
        let again = if g.repeating { " spreadMethod=\"repeat\"" } else { "" };
        let places = places(on.width().max(on.height()));
        let n = |v: f64| num(v, places);
        let (open, close) = match g.along {
            Along::Line { from: p, to: q } => {
                let (a, b) = (p.lerp(q, from), p.lerp(q, to));
                (
                    format!(
                        "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" \
                         x2=\"{}\" y2=\"{}\"{again}>",
                        n(a.x),
                        n(a.y),
                        n(b.x),
                        n(b.y)
                    ),
                    "</linearGradient>",
                )
            }
            Along::Rings { center, radii } => {
                let (rx, ry) = (radii.0.max(1e-6) * to, radii.1.max(1e-6) * to);
                let t = Affine::new([rx, 0.0, 0.0, ry, center.x, center.y]);
                let t = matrix(t).replacen("transform", "gradientTransform", 1);
                (
                    format!(
                        "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" cx=\"0\" cy=\"0\" r=\"1\"{t}>"
                    ),
                    "</radialGradient>",
                )
            }
            Along::Turn { .. } => return (hex(g.color(0.0)), alpha(g.color(0.0))),
        };
        self.defs += &open;
        for s in stops {
            let seen = unless("stop-opacity", alpha(s.color), 1.0);
            let _ = write!(
                self.defs,
                "<stop offset=\"{}\" stop-color=\"{}\"{seen}/>",
                num(s.at, 5),
                hex(s.color)
            );
        }
        let _ = writeln!(self.defs, "{close}");
        (format!("url(#{id})"), 1.0)
    }

    fn text(&mut self, t: &Text) {
        if t.unseen {
            return;
        }
        let mut path = BezPath::new();
        for g in &t.glyphs {
            if let Some(o) = &g.outline {
                path.extend(t.place(g) * &**o);
            }
        }
        if path.elements().is_empty() {
            return;
        }
        let label = escaped(t.text.trim());
        let _ = writeln!(self.body, "<g role=\"img\" aria-label=\"{label}\">");
        self.shape(&Shape::fill(path, t.ink.clone()));
        self.body.push_str("</g>\n");
    }

    fn picture(&mut self, p: &Picture) {
        let (kind, bytes) = match &*p.file {
            File::Jpeg { bytes, .. } => ("jpeg", std::borrow::Cow::Borrowed(&bytes[..])),
            File::Pixels(px) => {
                let mut out = Vec::new();
                let mut e = png::Encoder::new(&mut out, px.width, px.height);
                e.set_color(png::ColorType::Rgba);
                e.set_depth(png::BitDepth::Eight);
                let written = e.write_header().and_then(|mut w| w.write_image_data(&px.rgba));
                if written.is_err() {
                    return;
                }
                ("png", std::borrow::Cow::Owned(out))
            }
        };
        let (t, r) = p.placed();
        let _ = writeln!(
            self.body,
            "<image{}{} preserveAspectRatio=\"none\" href=\"data:image/{kind};base64,{}\"/>",
            box_of(r),
            matrix(t),
            base64(&bytes)
        );
    }

    fn clip(&mut self, path: &BezPath, even_odd: bool) -> String {
        let id = self.id("clip");
        let rule = if even_odd { " clip-rule=\"evenodd\"" } else { "" };
        let _ = writeln!(self.defs, "<clipPath id=\"{id}\"><path d=\"{}\"{rule}/></clipPath>", data(path));
        format!(" clip-path=\"url(#{id})\"")
    }

    fn group(&mut self, g: &Group) {
        let mut open = matrix(g.transform);
        open += &unless("opacity", g.opacity, 1.0);
        let mut style = Vec::new();
        if g.isolated {
            style.push("isolation:isolate".to_owned());
        }
        if g.blend != Blend::Normal {
            style.push(format!("mix-blend-mode:{}", format!("{:?}", g.blend).to_lowercase()));
        }
        if !style.is_empty() {
            let _ = write!(open, " style=\"{}\"", style.join(";"));
        }
        if let Some((path, even_odd)) = &g.clip {
            open += &self.clip(path, *even_odd);
        }
        if let Some((by, items)) = &g.mask {
            let id = self.id("mask");
            let inside = self.aside(|w| w.items(items));
            let r = crate::bounds(items).unwrap_or(Rect::ZERO).inflate(1.0, 1.0);
            let kind = if *by == MaskBy::Alpha { " style=\"mask-type:alpha\"" } else { "" };
            let _ = write!(
                self.defs,
                "<mask id=\"{id}\" maskUnits=\"userSpaceOnUse\"{}{kind}>\n{inside}</mask>\n",
                box_of(r)
            );
            let _ = write!(open, " mask=\"url(#{id})\"");
        }
        let _ = writeln!(self.body, "<g{open}>");
        self.items(&g.items);
        self.body.push_str("</g>\n");
    }
}

fn box_of(r: Rect) -> String {
    let n = |v| num(v, 3);
    format!(" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", n(r.x0), n(r.y0), n(r.width()), n(r.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short_and_text_is_escaped() {
        assert_eq!((num(1.50, 3), num(-0.0001, 2), num(100.0, 0)), ("1.5".into(), "0".into(), "100".into()));
        assert_eq!(escaped("a<b & \"c\"\u{1}"), "a&lt;b &amp; &quot;c&quot;");
        assert_eq!(
            (base64(b"Man"), base64(b"Ma"), base64(b"M")),
            ("TWFu".into(), "TWE=".into(), "TQ==".into())
        );
        // A shape 1 across keeps the places a big one doesn't need.
        assert_eq!(data(&BezPath::from_svg("M0 0L0.12345 1Z").unwrap()), "M0 0L0.12345 1Z");
        assert_eq!(data(&BezPath::from_svg("M0 0L1000.12345 1Z").unwrap()), "M0 0L1000.1 1Z");
    }
}
