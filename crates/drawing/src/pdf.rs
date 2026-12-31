//! Pages as a PDF.

use std::collections::HashMap;
use std::sync::Arc;

use krilla::Document;
use krilla::action::LinkAction;
use krilla::annotation::{LinkAnnotation, Target};
use krilla::blend::BlendMode;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point as At, Size, Transform};
use krilla::image::Image;
use krilla::mask::{Mask, MaskType};
use krilla::metadata::Metadata;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{
    Fill, FillRule, LineCap, LineJoin, LinearGradient, Paint, RadialGradient, SpreadMethod, Stop, Stroke,
    StrokeDash, SweepGradient,
};
use krilla::surface::Surface;
use krilla::text::{Font as PdfFont, GlyphId, KrillaGlyph, Tag};
use kurbo::{Affine, BezPath, Cap, Join, PathEl, Rect, Shape as _};

use crate::gradient::{Along, farthest};
use crate::{Blend, File, Font, Group, How, Ink, Item, MaskBy, Page, Picture, Shape, Text, raster};

/// The most links written in one PDF, and the longest address of one, in bytes.
const MAX_LINKS: usize = 5_000;
const MAX_ADDRESS: usize = 4_096;

/// Points in a CSS pixel: 96 to the inch.
const PX: f64 = 0.75;

/// `pages` as a PDF called `title`, a page each. Text is text.
pub fn pdf(pages: &[Page], title: &str) -> Result<Vec<u8>, String> {
    let mut w = Writer { fonts: HashMap::new(), pictures: HashMap::new() };
    let mut out = Document::new();
    out.set_metadata(Metadata::new().title(title.to_owned()));
    let mut room = MAX_LINKS;
    for page in pages {
        let size = ((page.width * PX) as f32, (page.height * PX) as f32);
        let settings = PageSettings::from_wh(size.0, size.1).ok_or("a page with no size")?;
        let mut to = out.start_page_with(settings);
        let mut s = to.surface();
        s.push_transform(&Transform::from_scale(PX as f32, PX as f32));
        // As the page isolates what's on it in an SVG.
        w.items(&mut s, &page.items);
        s.pop();
        s.finish();
        let mut found = Vec::new();
        links(&page.items, Affine::IDENTITY, Rect::new(0.0, 0.0, page.width, page.height), &mut found);
        found.truncate(room);
        room -= found.len();
        for (r, address) in found {
            let [x0, y0, x1, y1] = [r.x0, r.y0, r.x1, r.y1].map(|v| (v * PX) as f32);
            let Some(r) = krilla::geom::Rect::from_ltrb(x0, y0, x1, y1) else { continue };
            to.add_annotation(LinkAnnotation::new(r, Target::Action(LinkAction::new(address).into())).into());
        }
        to.finish();
    }
    out.finish().map_err(|e| format!("writing the PDF: {e:?}"))
}

/// The links in `items`, drawn through `t`, and where they are on the page: only what
/// shows of them, inside `shown`.
fn links(items: &[Item], t: Affine, shown: Rect, out: &mut Vec<(Rect, String)>) {
    for item in items {
        match item {
            Item::Link { rect, address } => {
                let r = t.transform_rect_bbox(*rect).intersect(shown);
                if let Some(address) = address_in_pdf(address).filter(|_| r.width() > 0.0 && r.height() > 0.0)
                {
                    out.push((r, address));
                }
            }
            Item::Group(g) => {
                let t = t * g.transform;
                let clip = g.clip.as_ref().map(|(c, _)| t.transform_rect_bbox(c.bounding_box()));
                let shown = clip.map_or(shown, |c| c.intersect(shown));
                if shown.area() > 0.0 {
                    links(&g.items, t, shown, out);
                }
            }
            _ => {}
        }
    }
}

/// `address` as a PDF may say it, if it's a web or mail one: in ASCII.
fn address_in_pdf(address: &str) -> Option<String> {
    let (scheme, rest) = address.split_once(':')?;
    let known = match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => {
            rest.strip_prefix("//").is_some_and(|r| !r.is_empty() && !r.starts_with(['/', '?', '#']))
        }
        "mailto" => !rest.is_empty(),
        _ => false,
    };
    if !known || address.chars().any(char::is_control) {
        return None;
    }
    let mut out = String::with_capacity(address.len());
    for b in address.bytes() {
        if b.is_ascii_graphic() {
            out.push(b.into());
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    (out.len() <= MAX_ADDRESS).then_some(out)
}

struct Writer {
    fonts: HashMap<(u64, u16), Option<PdfFont>>,
    /// Pictures read, by where they are in memory: each is kept by its page.
    pictures: HashMap<usize, Option<Image>>,
}

fn path(p: &BezPath) -> Option<krilla::geom::Path> {
    let mut b = PathBuilder::new();
    for el in p.elements() {
        match *el {
            PathEl::MoveTo(p) => b.move_to(p.x as f32, p.y as f32),
            PathEl::LineTo(p) => b.line_to(p.x as f32, p.y as f32),
            PathEl::QuadTo(a, p) => b.quad_to(a.x as f32, a.y as f32, p.x as f32, p.y as f32),
            PathEl::CurveTo(a, c, p) => {
                b.cubic_to(a.x as f32, a.y as f32, c.x as f32, c.y as f32, p.x as f32, p.y as f32);
            }
            PathEl::ClosePath => b.close(),
        }
    }
    b.finish()
}

fn part(v: f64) -> NormalizedF32 {
    NormalizedF32::new(v.clamp(0.0, 1.0) as f32).unwrap_or(NormalizedF32::ONE)
}

fn transform(t: Affine) -> Transform {
    let [a, b, c, d, e, f] = t.as_coeffs().map(|v| v as f32);
    Transform::from_row(a, b, c, d, e, f)
}

fn rule(even_odd: bool) -> FillRule {
    if even_odd { FillRule::EvenOdd } else { FillRule::NonZero }
}

/// What draws in `ink` over `on`, and how much it shows. `None` for nothing.
fn paint(ink: &Ink, on: Rect) -> Option<(Paint, NormalizedF32)> {
    let g = match ink {
        Ink::Solid(c) => {
            return (c[3] > 0)
                .then(|| (rgb::Color::new(c[0], c[1], c[2]).into(), part(f64::from(c[3]) / 255.0)));
        }
        Ink::Gradient(g) => g,
    };
    let unrolled;
    // Only straight ones repeat.
    let g = match g.along {
        Along::Rings { center, radii } if g.repeating => {
            unrolled = g.unrolled(farthest(on, center, radii));
            &unrolled
        }
        Along::Turn { .. } if g.repeating => {
            unrolled = g.unrolled(1.0);
            &unrolled
        }
        _ => &**g,
    };
    let (mut stops, from, to) = g.fitted()?;
    if let Along::Turn { .. } = g.along {
        // All the way round, wherever its stops are.
        stops = (0..=128)
            .map(|i| f64::from(i) / 128.0)
            .map(|at| crate::Stop { at, color: g.color(at) })
            .collect();
        stops.extend(g.stops.iter().filter(|s| s.at > 0.0 && s.at < 1.0));
        stops.sort_by(|a, b| a.at.total_cmp(&b.at));
    }
    let stops = stops
        .iter()
        .map(|s| Stop {
            offset: part(s.at),
            color: rgb::Color::new(s.color[0], s.color[1], s.color[2]).into(),
            opacity: part(f64::from(s.color[3]) / 255.0),
        })
        .collect();
    let spread_method = if g.repeating { SpreadMethod::Repeat } else { SpreadMethod::Pad };
    let paint: Paint = match g.along {
        Along::Line { from: p, to: q } => {
            let (a, b) = (p.lerp(q, from), p.lerp(q, to));
            LinearGradient {
                x1: a.x as f32,
                y1: a.y as f32,
                x2: b.x as f32,
                y2: b.y as f32,
                transform: Transform::identity(),
                spread_method,
                stops,
                anti_alias: false,
            }
            .into()
        }
        Along::Rings { center, radii } => {
            let (rx, ry) = (radii.0.max(1e-6) * to, radii.1.max(1e-6) * to);
            RadialGradient {
                fx: 0.0,
                fy: 0.0,
                fr: 0.0,
                cx: 0.0,
                cy: 0.0,
                cr: 1.0,
                transform: transform(Affine::new([rx, 0.0, 0.0, ry, center.x, center.y])),
                spread_method,
                stops,
                anti_alias: false,
            }
            .into()
        }
        Along::Turn { center, from } => SweepGradient {
            cx: 0.0,
            cy: 0.0,
            start_angle: 0.0,
            end_angle: 360.0,
            // Its turn starts to the right.
            transform: transform(
                Affine::translate(center.to_vec2()) * Affine::rotate((from - 90.0).to_radians()),
            ),
            spread_method: SpreadMethod::Pad,
            stops,
            anti_alias: false,
        }
        .into(),
    };
    Some((paint, NormalizedF32::ONE))
}

impl Writer {
    fn items(&mut self, s: &mut Surface, items: &[Item]) {
        for item in items {
            match item {
                Item::Shape(x) => self.shape(s, x),
                Item::Text(t) => self.text(s, t),
                Item::Picture(p) => self.picture(s, p),
                Item::Group(g) => self.group(s, g),
                Item::Link { .. } => {}
            }
        }
    }

    fn shape(&mut self, s: &mut Surface, x: &Shape) {
        if x.blur > 0.0 {
            return self.blurred(s, x);
        }
        let on = x.path.bounding_box();
        let (Some(p), Some((paint, opacity))) = (path(&x.path), paint(&x.ink, on)) else { return };
        match &x.how {
            How::Fill { even_odd } => {
                s.set_stroke(None);
                s.set_fill(Some(Fill { paint, opacity, rule: rule(*even_odd) }));
            }
            How::Stroke(k) => {
                s.set_fill(None);
                s.set_stroke(Some(Stroke {
                    paint,
                    width: k.width as f32,
                    miter_limit: k.miter_limit as f32,
                    line_cap: match k.start_cap {
                        Cap::Butt => LineCap::Butt,
                        Cap::Round => LineCap::Round,
                        Cap::Square => LineCap::Square,
                    },
                    line_join: match k.join {
                        Join::Miter => LineJoin::Miter,
                        Join::Round => LineJoin::Round,
                        Join::Bevel => LineJoin::Bevel,
                    },
                    opacity,
                    dash: (!k.dash_pattern.is_empty()).then(|| StrokeDash {
                        array: k.dash_pattern.iter().map(|d| *d as f32).collect(),
                        offset: k.dash_offset as f32,
                    }),
                }));
            }
        }
        s.draw_path(&p);
    }

    /// A PDF has no blur: a picture of it.
    fn blurred(&mut self, s: &mut Surface, x: &Shape) {
        let (How::Fill { even_odd }, Ink::Solid(color)) = (&x.how, &x.ink) else { return };
        let Some((px, at)) = raster::blurred(&x.path, *even_odd, *color, x.blur) else { return };
        let image = Image::from_rgba8(px.rgba, px.width, px.height);
        self.image(s, image, Affine::IDENTITY, at);
    }

    fn image(&mut self, s: &mut Surface, image: Image, t: Affine, r: Rect) {
        let Some(size) = Size::from_wh(r.width() as f32, r.height() as f32) else { return };
        s.push_transform(&transform(t * Affine::translate((r.x0, r.y0))));
        s.draw_image(image, size);
        s.pop();
    }

    fn picture(&mut self, s: &mut Surface, p: &Picture) {
        let read = || match &*p.file {
            File::Pixels(px) => Some(Image::from_rgba8(px.rgba.clone(), px.width, px.height)),
            File::Jpeg { bytes, .. } => Image::from_jpeg(bytes.clone().into(), true).ok(),
        };
        let kept = self.pictures.entry(Arc::as_ptr(&p.file) as usize).or_insert_with(read).clone();
        if let Some(image) = kept {
            let (t, r) = p.placed();
            self.image(s, image, t, r);
        }
    }

    fn font(&mut self, f: &Font) -> Option<PdfFont> {
        let read = || {
            // Only a variable font has the axis; another ignores it.
            let weight = [(Tag::new(b"wght"), f32::from(f.weight))];
            PdfFont::new_variable(f.file.clone().into(), f.index, &weight)
        };
        self.fonts.entry((f.key, f.weight)).or_insert_with(read).clone()
    }

    fn text(&mut self, s: &mut Surface, t: &Text) {
        let w = t.glyphs.last().map_or(0.0, |g| g.x + g.advance);
        let on = Rect::new(t.at.0, t.at.1 - t.size, t.at.0 + w, t.at.1 + t.size * 0.3);
        // Text that's only to select has no colour that shows.
        let ink = if t.unseen { Ink::Solid([0, 0, 0, 255]) } else { t.ink.clone() };
        let (Some((paint, opacity)), Some(font)) = (paint(&ink, on), self.font(&t.font)) else { return };
        s.set_stroke(None);
        let opacity = if t.unseen { NormalizedF32::ZERO } else { opacity };
        s.set_fill(Some(Fill { paint, opacity, rule: FillRule::NonZero }));
        let glyphs: Vec<KrillaGlyph> = t
            .glyphs
            .iter()
            .map(|g| {
                KrillaGlyph::new(
                    GlyphId::new(g.id),
                    (g.advance / t.size) as f32,
                    (g.offset.0 / t.size) as f32,
                    (g.offset.1 / t.size) as f32,
                    0.0,
                    g.range.clone(),
                    None,
                )
            })
            .collect();
        let x = t.at.0 + t.glyphs.first().map_or(0.0, |g| g.x);
        if t.slanted {
            s.push_transform(&transform(t.slant()));
        }
        s.draw_glyphs(At::from_xy(x as f32, t.at.1 as f32), &glyphs, font, &t.text, t.size as f32, false);
        if t.slanted {
            s.pop();
        }
    }

    fn group(&mut self, s: &mut Surface, g: &Group) {
        let mut pushed = 1;
        s.push_transform(&transform(g.transform));
        if let Some((clip, even_odd)) = &g.clip {
            // Cut to nothing.
            let Some(p) = path(clip) else {
                s.pop();
                return;
            };
            s.push_clip_path(&p, &rule(*even_odd));
            pushed += 1;
        }
        let blend = match g.blend {
            Blend::Normal => None,
            Blend::Multiply => Some(BlendMode::Multiply),
            Blend::Screen => Some(BlendMode::Screen),
            Blend::Overlay => Some(BlendMode::Overlay),
            Blend::Darken => Some(BlendMode::Darken),
            Blend::Lighten => Some(BlendMode::Lighten),
        };
        if let Some(b) = blend {
            s.push_blend_mode(b);
            pushed += 1;
        }
        if g.opacity < 1.0 {
            s.push_opacity(part(g.opacity));
            pushed += 1;
        }
        if g.isolated || (blend.is_some() && g.opacity >= 1.0) {
            s.push_isolated();
            pushed += 1;
        }
        if let Some((by, items)) = &g.mask {
            let stream = {
                let mut b = s.stream_builder();
                let mut inside = b.surface();
                self.items(&mut inside, items);
                inside.finish();
                b.finish()
            };
            let kind = if *by == MaskBy::Alpha { MaskType::Alpha } else { MaskType::Luminosity };
            s.push_mask(Mask::new(stream, kind));
            pushed += 1;
        }
        self.items(s, &g.items);
        for _ in 0..pushed {
            s.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_where_they_show() {
        let link = |x: f64, address: &str| Item::Link {
            rect: Rect::new(x, 10.0, x + 20.0, 20.0),
            address: address.to_owned(),
        };
        let clip = Some((Rect::new(0.0, 0.0, 50.0, 50.0).to_path(0.1), false));
        let items = vec![
            link(40.0, "https://a.example/é"),
            link(60.0, "https://b.example/"),
            link(0.0, "file:///etc"),
        ];
        // Turned a quarter about its corner, as a card on a sheet is, and moved back.
        let transform = Affine::translate((100.0, 0.0)) * Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
        let group = Item::Group(Group { transform, clip, items, ..Group::default() });
        let mut out = Vec::new();
        links(&[group], Affine::IDENTITY, Rect::new(0.0, 0.0, 200.0, 200.0), &mut out);
        assert_eq!(out, [(Rect::new(80.0, 40.0, 90.0, 50.0), "https://a.example/%C3%A9".to_owned())]);
    }

    #[test]
    fn only_web_and_mail_addresses_are_written() {
        assert!(address_in_pdf("MailTo:x@y.example").is_some());
        for bad in ["https://", "https:///x", "javascript:x", "mailto:", "x", "https://a\nb"] {
            assert_eq!(address_in_pdf(bad), None, "{bad}");
        }
    }
}
