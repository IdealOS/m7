//! A canvas as an SVG, PDF, JPEG or PNG file (#103).
//!
//! What's exported is what's drawn: [`Scene::sheet`] draws the canvas into layers
//! as a frame does, but all of it, at its own size and without selection handles;
//! [`write`] turns those into a [`drawing::Page`] and that into a file. Text is
//! shaped again here, by the same code as the renderer's, so letters land where
//! they do on screen.
//!
//! What a file can't hold (a video, a shader's effect, film grain) is left out, or
//! drawn plainly, and named in [`Made::left_out`].

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use drawing::{Along, Blend, File, Glyph, Group, How, Ink, Item, MaskBy, Page, Picture, Shape, Text};
use glyphon::FontSystem;
use glyphon::cosmic_text::{Buffer, CacheKeyFlags, fontdb};
use kurbo::{Affine, BezPath, Shape as _};
use protocol::NodeId;

use crate::outlines::GlyphKey;
use crate::paragraphs::Paragraphs;
use crate::scene::{
    self, BorderGradient, BorderMode, Dash, Gradient, ImageItem, Layer, Paint, PathItem, QuadItem, Rect,
    Rgba, Scene, TextItem,
};

/// What a picture that didn't load, or that it can't read, is left out as.
pub const NO_PICTURE: &str = "a picture that couldn't be read";
/// The largest side of a page, in its own units: what a PDF's page can be.
const MOST: f32 = 14_400.0;
/// The most pages in one file.
pub const MAX_PAGES: usize = 500;
/// The most places for pages on all of a file's sheets, and lines on one.
const MAX_PLACES: usize = 5_000;
const MAX_LINES: usize = 1_000;
/// How thick a cut or fold line is, and its colour.
const LINE: (f64, [u8; 4]) = (0.5, [110, 110, 110, 255]);

/// A canvas, or a page of a document, as it's to be exported: its layers, the part of
/// them that's the page (if not all that's drawn), and a canvas's own background.
#[derive(Debug, Clone)]
pub struct Sheet {
    pub layers: Vec<Layer>,
    pub page: Option<Rect>,
    pub back: Option<Back>,
}

pub use protocol::scene::ExportFormat as Format;
use protocol::scene::ExportSheet;

/// An exported file.
#[derive(Debug)]
pub struct Made {
    pub bytes: Vec<u8>,
    /// What isn't as it is on screen, and how many of each.
    pub left_out: BTreeMap<&'static str, u32>,
}

/// A canvas's own background.
#[derive(Debug, Clone)]
pub struct Back {
    node: NodeId,
    of: scene::Node,
    style: crate::style::Style,
}

impl Back {
    /// It, over `page`.
    pub fn over(&self, page: Rect) -> Layer {
        let mut layer = Layer::default();
        crate::draw::draw(self.node, &self.of, page, Rect::INFINITE, &self.style, None, &mut layer);
        layer
    }
}

fn is_blob(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Pictures' own sizes, upright, by hash.
pub type Sizes = HashMap<String, (u32, u32)>;

/// Image node `node`, if its picture is one of `sizes`, as it is once that has
/// loaded: off screen, it may not have.
pub fn loaded(node: &scene::Node, sizes: &Sizes) -> Option<scene::Node> {
    let hash = node.props.get("blob").and_then(serde_json::Value::as_str)?;
    let &(w, h) = sizes.get(hash).filter(|_| node.kind == protocol::NodeKind::Image)?;
    let mut node = node.clone();
    for (k, v) in [("_px", true.into()), ("_iw", w.into()), ("_ih", h.into())] {
        node.props.insert(k.into(), v);
    }
    Some(node)
}

impl Scene {
    /// The blobs of the pictures on canvas `id`.
    pub fn pictures_on(&self, id: NodeId) -> Vec<String> {
        let mut out = Vec::new();
        let mut next = vec![id];
        while let Some(node) = next.pop().and_then(|id| self.node(id)) {
            let blob = node.props.get("blob").and_then(serde_json::Value::as_str);
            if let Some(b) = blob.filter(|b| node.kind == protocol::NodeKind::Image && is_blob(b)) {
                out.push(b.to_owned());
            }
            next.extend(&node.children);
        }
        out
    }

    /// Canvas `id`, whole, to export: its page, or all that's on it, with the
    /// pictures of `sizes`. An error says why it can't be.
    pub fn sheet(&self, id: NodeId, sizes: &Sizes) -> Result<Sheet, String> {
        let node = self.node(id).filter(|n| n.kind == protocol::NodeKind::Canvas).ok_or("not a canvas")?;
        let mut layers = self.canvas_layers(id, sizes);
        layers.retain(|l| l.items() > 0);
        let page = crate::canvas::page(&node.props).map(|(w, h)| Rect { x: 0.0, y: 0.0, w, h });
        Ok(Sheet { layers, page, back: Some(Back { node: id, style: self.style(id), of: node.clone() }) })
    }
}

/// Picture `bytes` as an export keeps it: a JPEG as it is, if every viewer would show
/// it the right way up.
pub fn picture(bytes: &[u8]) -> Result<File, String> {
    let (width, height) = crate::image::natural_size(bytes)?;
    let turned = bytes.windows(6).take(65_536).any(|w| w == b"Exif\0\0");
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) && !turned {
        return Ok(File::Jpeg { bytes: bytes.to_vec(), width, height });
    }
    Ok(pixels(&*crate::image::decode(bytes)?))
}

fn pixels(i: &crate::image::Image) -> File {
    File::Pixels(drawing::Pixels { width: i.width, height: i.height, rgba: i.rgba.clone() })
}

/// Why pages can't be placed on `sheets`, if they can't.
pub fn check(sheets: &[ExportSheet], format: Format) -> Result<(), String> {
    if !sheets.is_empty() && format != Format::Pdf {
        return Err("only a PDF has sheets".into());
    }
    if sheets.len() > MAX_PAGES {
        return Err(format!("a PDF has at most {MAX_PAGES} pages"));
    }
    if sheets.iter().map(|s| s.places.len()).sum::<usize>() > MAX_PLACES {
        return Err(format!("a PDF's sheets have at most {MAX_PLACES} places"));
    }
    for s in sheets {
        if ![s.w, s.h].iter().all(|v| *v > 0.0 && *v <= MOST) {
            return Err(format!("a sheet is {} by {}, and is at most {MOST}", s.w, s.h));
        }
        if s.lines.len() > MAX_LINES {
            return Err(format!("a sheet has at most {MAX_LINES} lines"));
        }
        let mut lengths = s.places.iter().flat_map(|p| [p.x, p.y]).chain(s.lines.iter().flatten().copied());
        if !lengths.all(|v| v.abs() <= MOST) {
            return Err("something is placed too far off a sheet".into());
        }
    }
    Ok(())
}

/// `pages` placed on `sheets`.
fn arrange(pages: &[Page], sheets: &[ExportSheet]) -> Vec<Page> {
    let on = |s: &ExportSheet| {
        let mut items = Vec::with_capacity(s.places.len() + 1);
        for p in &s.places {
            let Some(page) = pages.get(p.page as usize) else { continue };
            let (w, h) = (page.width, page.height);
            // Turned about its corner, it's moved back to where that was.
            let (quarter, back) = match p.turn % 4 {
                0 => (Affine::IDENTITY, (0.0, 0.0)),
                1 => (Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]), (h, 0.0)),
                2 => (Affine::new([-1.0, 0.0, 0.0, -1.0, 0.0, 0.0]), (w, h)),
                _ => (Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, 0.0]), (0.0, w)),
            };
            let at = (f64::from(p.x) + back.0, f64::from(p.y) + back.1);
            let transform = Affine::translate(at) * quarter;
            items.push(Item::Group(Group { transform, items: page.items.clone(), ..Group::default() }));
        }
        if !s.lines.is_empty() {
            let mut path = BezPath::new();
            for &[x1, y1, x2, y2] in &s.lines {
                path.move_to((f64::from(x1), f64::from(y1)));
                path.line_to((f64::from(x2), f64::from(y2)));
            }
            let how = How::Stroke(kurbo::Stroke::new(LINE.0));
            items.push(Item::Shape(Shape { path, ink: Ink::Solid(LINE.1), how, blur: 0.0 }));
        }
        Page { width: s.w.into(), height: s.h.into(), items }
    };
    sheets.iter().map(on).collect()
}

/// `sheets` as one file: an SVG, a JPEG or a PNG is one of them, a PDF has a page for each, or they're
/// placed on the sheets of `on`, if there are any.
/// `pictures` are the files of those on them, by hash.
pub fn write(
    sheets: &[Sheet],
    pictures: &HashMap<String, Arc<File>>,
    fonts: &mut FontSystem,
    format: Format,
    title: &str,
    on: &[ExportSheet],
) -> Result<Made, String> {
    let mut maker = Maker {
        fonts,
        context: swash::scale::ScaleContext::new(),
        outlines: HashMap::new(),
        keys: HashMap::new(),
        pictures,
        left_out: BTreeMap::new(),
    };
    let mut pages: Vec<Page> = Vec::with_capacity(sheets.len());
    for s in sheets {
        let mut items = maker.layers(&s.layers, 1.0);
        let r = match s.page {
            Some(r) => r,
            None => {
                // Measured from what it drew: an unwrapped label's box has no width.
                let b = drawing::bounds(&items).ok_or("there's nothing on the canvas")?;
                let (x, y) = (b.x0.floor() as f32, b.y0.floor() as f32);
                Rect { x, y, w: b.x1.ceil() as f32 - x, h: b.y1.ceil() as f32 - y }
            }
        };
        if ![r.w, r.h].iter().all(|v| v.is_finite() && *v > 0.0 && *v <= MOST) {
            return Err(format!("the canvas is {:.0} by {:.0}, and a page is at most {MOST}", r.w, r.h));
        }
        let mut all = s.back.as_ref().map_or_else(Vec::new, |b| maker.layers(&[b.over(r)], 1.0));
        all.append(&mut items);
        let to = Affine::translate((-f64::from(r.x), -f64::from(r.y)));
        let clip = Some((kurbo_rect(r).to_path(0.1), false));
        let all = Group { transform: to, clip, items: all, isolated: true, ..Group::default() };
        pages.push(Page { width: r.w.into(), height: r.h.into(), items: vec![Item::Group(all)] });
    }
    let left_out = maker.left_out;
    if !on.is_empty() {
        pages = arrange(&pages, on);
    }
    let bytes = match (format, &pages[..]) {
        (Format::Svg, [page]) => drawing::svg(page, title).into_bytes(),
        (Format::Jpeg, [page]) => drawing::jpeg(page)?,
        (Format::Png, [page]) => drawing::png(page)?,
        (Format::Svg | Format::Jpeg | Format::Png, _) => {
            return Err("an SVG, a JPEG or a PNG is one canvas".into());
        }
        (Format::Pdf, []) => return Err("no canvas to export".into()),
        (Format::Pdf, _) => drawing::pdf(&pages, title)?,
    };
    Ok(Made { bytes, left_out })
}

struct Maker<'a> {
    fonts: &'a mut FontSystem,
    context: swash::scale::ScaleContext,
    outlines: HashMap<GlyphKey, Option<Arc<BezPath>>>,
    /// A number for each font used.
    keys: HashMap<fontdb::ID, u64>,
    pictures: &'a HashMap<String, Arc<File>>,
    left_out: BTreeMap<&'static str, u32>,
}

fn kurbo_rect(r: Rect) -> kurbo::Rect {
    kurbo::Rect::new(r.x.into(), r.y.into(), (r.x + r.w).into(), (r.y + r.h).into())
}

fn ink(c: Rgba) -> Ink {
    Ink::Solid(c.0)
}

/// `g` laid out across `r`, in `k` of the page's units each, the box's corner at
/// `at`.
fn gradient(g: &Gradient, r: (f32, f32), k: f32, at: (f32, f32)) -> Ink {
    let p = |x: f32, y: f32| kurbo::Point::new((at.0 + x * k).into(), (at.1 + y * k).into());
    let laid = g.geometry(r.0, r.1);
    let along = match laid {
        scene::Geometry::Line { dir: [x, y], len } => {
            let (cx, cy, half) = (r.0 / 2.0, r.1 / 2.0, len / 2.0);
            Along::Line { from: p(cx - x * half, cy - y * half), to: p(cx + x * half, cy + y * half) }
        }
        scene::Geometry::Ellipse { center: [x, y], radii: [rx, ry] } => {
            Along::Rings { center: p(x, y), radii: ((rx * k).into(), (ry * k).into()) }
        }
        scene::Geometry::Conic { center: [x, y], from } => Along::Turn { center: p(x, y), from: from.into() },
    };
    let stops =
        g.stops(laid.len()).iter().map(|s| drawing::Stop { at: s.at.into(), color: s.color.0 }).collect();
    Ink::Gradient(Arc::new(drawing::Gradient { along, stops, repeating: g.repeating }))
}

/// `items`, those in a row that draw out past the same clip together in it.
fn clipped(items: Vec<(Rect, Item)>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut last: Option<Rect> = None;
    for (clip, item) in items {
        let Some(b) = item.bounds() else { continue };
        let c = kurbo_rect(clip);
        if c.intersect(b).inflate(1e-3, 1e-3).contains_rect(b) {
            last = None;
            out.push(item);
            continue;
        }
        if clip.is_empty() || c.intersect(b).area() <= 0.0 && b.area() > 0.0 {
            continue;
        }
        match (last == Some(clip), out.last_mut()) {
            (true, Some(Item::Group(g))) => g.items.push(item),
            _ => out.push(Item::Group(Group {
                clip: Some((c.to_path(0.1), false)),
                items: vec![item],
                ..Group::default()
            })),
        }
        last = Some(clip);
    }
    out
}

impl Maker<'_> {
    fn leave_out(&mut self, what: &'static str) {
        *self.left_out.entry(what).or_default() += 1;
    }

    /// `layers` drawn where a unit is `stretch` of the page's.
    fn layers(&mut self, layers: &[Layer], stretch: f32) -> Vec<Item> {
        let mut out = Vec::new();
        for l in layers {
            let stretch = stretch * l.transform.map_or(1.0, |t| t.stretch().1);
            // In the order a layer draws.
            let mut items: Vec<(Rect, Item)> = Vec::new();
            for q in &l.quads {
                items.extend(self.quad(q).into_iter().map(|i| (q.clip, i)));
            }
            for i in &l.images {
                items.extend(self.image(i, stretch).into_iter().map(|x| (i.clip, x)));
            }
            for p in &l.paths {
                items.push((p.clip, self.path(p, stretch)));
            }
            for t in &l.texts {
                items.extend(self.text(t).into_iter().map(|i| (t.clip, i)));
            }
            let mut items = clipped(items);
            let links = l.links.iter().flat_map(|l| l.iter());
            items.extend(links.map(|(r, a)| Item::Link { rect: kurbo_rect(*r), address: a.clone() }));
            match l.transform {
                Some(_) if items.is_empty() => {}
                Some(t) => {
                    let transform = Affine::new([t.a, t.b, t.c, t.d, t.e, t.f].map(f64::from));
                    out.push(Item::Group(Group { transform, items, ..Group::default() }));
                }
                None => out.extend(items),
            }
        }
        out
    }

    fn grained(&mut self, g: &Gradient) {
        if g.grain > 0.0 {
            self.leave_out("film grain over a gradient");
        }
    }

    fn quad(&mut self, q: &QuadItem) -> Vec<Item> {
        let r = kurbo_rect(q.rect);
        let corners: [[f64; 2]; 4] = match q.corners {
            Some(c) => c.get().map(|c| c.map(f64::from)),
            None => {
                std::array::from_fn(|i| [if q.square & (1 << i) != 0 { 0.0 } else { f64::from(q.radius) }; 2])
            }
        };
        let smaller = |by: f64| {
            let c = corners.map(|c| c.map(|v| (v - by).max(0.0)));
            let r = r.inflate(-by, -by);
            (r.width() > 0.0 && r.height() > 0.0).then(|| drawing::rounded(r, c))
        };
        let blur = f64::from(q.blur);
        if let Some(inset) = q.inset {
            let spread = f64::from(inset.spread);
            let mut ring = r.inflate(r.width() + blur + 100.0, r.height() + blur + 100.0).to_path(0.1);
            if let Some(hole) = smaller(spread) {
                let to = Affine::translate((f64::from(inset.dx), f64::from(inset.dy)));
                ring.extend((to * hole).iter());
            }
            let how = How::Fill { even_odd: true };
            let shadow = Item::Shape(Shape { path: ring, ink: ink(q.color), how, blur });
            let clip = Some((drawing::rounded(r, corners), false));
            return vec![Item::Group(Group { clip, items: vec![shadow], ..Group::default() })];
        }
        if blur > 0.0 {
            let r = r.inflate(-blur, -blur);
            if r.width() <= 0.0 || r.height() <= 0.0 {
                return Vec::new();
            }
            let path = drawing::rounded(r, corners);
            return vec![Item::Shape(Shape { blur, ..Shape::fill(path, ink(q.color)) })];
        }
        let mut out = Vec::new();
        let border = f64::from(q.border_width);
        let layered = |b: &BorderGradient| matches!(b.mode, BorderMode::Layered);
        let bordered = border > 0.0 && (q.border_color.0[3] > 0 || q.border_gradient.is_some());
        let fill = match &q.gradient {
            Some(g) => {
                self.grained(g);
                Some(gradient(g, (q.rect.w, q.rect.h), 1.0, (q.rect.x, q.rect.y)))
            }
            None => (q.color.0[3] > 0).then(|| ink(q.color)),
        };
        if let Some(b) = q.border_gradient.as_ref().filter(|b| bordered && layered(b)) {
            self.grained(&b.gradient);
            let under = gradient(&b.gradient, (q.rect.w, q.rect.h), 1.0, (q.rect.x, q.rect.y));
            out.push(Item::Shape(Shape::fill(drawing::rounded(r, corners), under)));
            if let (Some(fill), Some(inside)) = (fill, smaller(border)) {
                out.push(Item::Shape(Shape::fill(inside, fill)));
            }
            return out;
        }
        if let Some(fill) = fill {
            // Under a solid border's middle, so none of it shows round the edge.
            let solid = bordered && q.dash == Dash::Solid && q.border_color.0[3] == 255;
            let path = if solid { smaller(border / 2.0) } else { Some(drawing::rounded(r, corners)) };
            out.extend(path.map(|p| Item::Shape(Shape::fill(p, fill))));
        }
        if let Some(middle) = smaller(border / 2.0).filter(|_| bordered) {
            let line = match &q.border_gradient {
                Some(b) => {
                    self.leave_out("a border image, drawn as a gradient");
                    gradient(&b.gradient, (q.rect.w, q.rect.h), 1.0, (q.rect.x, q.rect.y))
                }
                None => ink(q.border_color),
            };
            let k = kurbo::Stroke::new(border).with_miter_limit(4.0).with_caps(kurbo::Cap::Butt);
            let k = match q.dash {
                Dash::Solid => k.with_join(kurbo::Join::Miter),
                Dash::Dashed => k.with_dashes(0.0, [border * 3.0; 2]),
                Dash::Dotted => k.with_caps(kurbo::Cap::Round).with_dashes(0.0, [0.0, border * 2.0]),
            };
            out.push(Item::Shape(Shape { path: middle, ink: line, how: How::Stroke(k), blur: 0.0 }));
        }
        out
    }

    fn image(&mut self, i: &ImageItem, stretch: f32) -> Option<Item> {
        let at = Affine::translate((f64::from(i.rect.x), f64::from(i.rect.y)));
        if let Some(g) = &i.group {
            let clip = g.clip.as_ref().map(|p| {
                let even_odd = matches!(p.paint, Paint::Fill { even_odd: true });
                (placed(p), even_odd)
            });
            let mask = g.mask.as_ref().map(|(by, layers)| {
                let by = match by {
                    crate::groups::MaskBy::Alpha => MaskBy::Alpha,
                    crate::groups::MaskBy::Luminance => MaskBy::Luminance,
                };
                (by, self.layers(layers, stretch))
            });
            use crate::groups::Blend as B;
            let blend = match g.blend {
                B::Normal => Blend::Normal,
                B::Multiply => Blend::Multiply,
                B::Screen => Blend::Screen,
                B::Overlay => Blend::Overlay,
                B::Darken => Blend::Darken,
                B::Lighten => Blend::Lighten,
            };
            let items = self.layers(&g.layers, stretch);
            let opacity = f64::from(g.opacity);
            return Some(Item::Group(Group {
                transform: at,
                clip,
                mask,
                opacity,
                blend,
                isolated: true,
                items,
            }));
        }
        if i.shader.is_some() {
            self.leave_out("a shader's effect");
            return None;
        }
        let file = match (self.pictures.get(&i.blob), &i.pixels) {
            (Some(f), _) => f.clone(),
            // A video's or web page's frame, as it was.
            (None, Some(p)) => Arc::new(pixels(p)),
            (None, None) => {
                let blob = is_blob(&i.blob);
                self.leave_out(if blob { NO_PICTURE } else { "a video or web page" });
                return None;
            }
        };
        let r = kurbo_rect(i.rect);
        let (u, v) = (f64::from(i.uv.w).max(1e-6), f64::from(i.uv.h).max(1e-6));
        let (w, h) = (r.width() / u, r.height() / v);
        let (x, y) = (r.x0 - f64::from(i.uv.x) * w, r.y0 - f64::from(i.uv.y) * h);
        let rect = kurbo::Rect::new(x, y, x + w, y + h);
        let picture = Item::Picture(Picture { file, rect, turn: i.turn });
        if i.radius <= 0.0 && i.uv == Rect::UNIT {
            return Some(picture);
        }
        let clip = Some((drawing::rounded(r, [[f64::from(i.radius); 2]; 4]), false));
        Some(Item::Group(Group { clip, items: vec![picture], ..Group::default() }))
    }

    fn path(&mut self, p: &PathItem, stretch: f32) -> Item {
        let k = f64::from(p.scale);
        let ink = match &p.gradient {
            Some(g) => {
                self.grained(g);
                let b = p.geometry.bounds;
                gradient(g, (b.w, b.h), p.scale, (p.origin.0 + b.x * p.scale, p.origin.1 + b.y * p.scale))
            }
            None => ink(p.color),
        };
        let mut shape = Shape::fill(placed(p), ink);
        match &p.paint {
            Paint::Fill { even_odd } => shape.how = How::Fill { even_odd: *even_odd },
            Paint::Stroke(s) => {
                // A hairline is a pixel wide whatever the zoom: here, at the page's own size.
                let width = if s.width > 0.0 { f64::from(s.width) } else { 1.0 / (k * f64::from(stretch)) };
                shape.how = How::Stroke(stroke(s, k, width * k));
            }
            Paint::Spread { by, even_odd, blur } => {
                if *by > 0.0 {
                    let b = p.geometry.bounds;
                    let fine = f64::from(b.w.max(b.h).max(1e-3)) / 2000.0;
                    let grown = crate::paths::spread_path(&p.geometry.path, *even_odd, (*by).into(), fine);
                    shape.path = place(p) * grown;
                } else {
                    shape.how = How::Fill { even_odd: *even_odd };
                }
                shape.blur = f64::from(*blur) * k;
            }
        }
        Item::Shape(shape)
    }

    /// The letters of `buffer`, whose corner is at `at`.
    fn letters(&mut self, buffer: &Buffer, at: (f64, f64), t: &TextItem, out: &mut Vec<Letters>) {
        for run in buffer.layout_runs() {
            let mut from = 0;
            while from < run.glyphs.len() {
                let first = &run.glyphs[from];
                let look = |g: &glyphon::LayoutGlyph| {
                    (
                        g.font_id,
                        g.font_weight,
                        g.cache_key_flags,
                        g.font_size.to_bits(),
                        g.color_opt.map(|c| c.0),
                    )
                };
                let count = run.glyphs[from..].iter().take_while(|g| look(g) == look(first)).count();
                let glyphs = &run.glyphs[from..from + count];
                from += count;
                let color = first.color_opt.map_or(t.color, |c| Rgba([c.r(), c.g(), c.b(), c.a()]));
                // What only holds an icon's place.
                if first.color_opt.is_some_and(|c| c.a() == 0) {
                    continue;
                }
                let Some(index) = self.fonts.db().face(first.font_id).map(|f| f.index) else { continue };
                let Some(font) = self.fonts.get_font(first.font_id, first.font_weight) else { continue };
                let next = self.keys.len() as u64;
                let key = *self.keys.entry(first.font_id).or_insert(next);
                let slanted = first.cache_key_flags.contains(CacheKeyFlags::FAKE_ITALIC);
                let size = f64::from(first.font_size);
                let start = f64::from(first.x);
                let mut made: Vec<Glyph> = Vec::with_capacity(count);
                for (i, g) in glyphs.iter().enumerate() {
                    let next = glyphs.get(i + 1).map_or(g.x + g.w, |n| n.x);
                    let glyph = GlyphKey {
                        font: g.font_id,
                        glyph: g.glyph_id,
                        weight: g.font_weight.0,
                        fake_italic: false,
                    };
                    let (fonts, context) = (&mut *self.fonts, &mut self.context);
                    let outline = self.outlines.entry(glyph).or_insert_with(|| {
                        let p = crate::outlines::glyph_path(fonts, context, glyph)?;
                        (!p.elements().is_empty()).then(|| Arc::new(p))
                    });
                    made.push(Glyph {
                        id: g.glyph_id.into(),
                        x: f64::from(g.x) - start,
                        advance: f64::from(next - g.x),
                        offset: (size * f64::from(g.x_offset), size * f64::from(g.y_offset) - f64::from(g.y)),
                        range: g.start..g.end,
                        outline: outline.clone(),
                    });
                }
                let text = Text {
                    text: run.text.to_owned(),
                    font: drawing::Font {
                        file: Arc::new(FontFile(font)),
                        index,
                        weight: first.font_weight.0,
                        key,
                    },
                    size,
                    ink: ink(color),
                    slanted,
                    at: (at.0 + start, at.1 + f64::from(run.line_y)),
                    glyphs: made,
                    unseen: false,
                };
                out.push(Letters { text, color });
            }
        }
    }

    fn text(&mut self, t: &TextItem) -> Vec<Item> {
        use crate::scene::Align as A;
        use glyphon::cosmic_text::Align;
        let width = (t.rect.w > 0.0).then_some(t.rect.w);
        let align = match t.align {
            A::Left => None,
            A::Center => Some(Align::Center),
            A::Right => Some(Align::Right),
            A::Justified => Some(Align::Justified),
            A::FlushLeft => Some(Align::Left),
        };
        // As the renderer shapes it (`Renderer::shape`).
        let fonts = &mut *self.fonts;
        let mut paras = if t.icon.is_some() || t.truncate {
            Paragraphs::label(fonts, t.icon, &t.text, &t.font, width, align, t.truncate)
        } else if let Some(runs) = &t.runs {
            Paragraphs::rich(fonts, &t.text, &t.font, width, align, runs.clone())
        } else {
            Paragraphs::styled(fonts, &t.text, &t.font, width, align, t.highlight)
        };
        let shown = crate::scene::text_bounds(t);
        let from = (shown.y - t.rect.y).max(0.0);
        paras.show(fonts, from, shown.h.max(0.0));
        let at = (f64::from(t.rect.x), f64::from(t.rect.y + from));
        let mut all = Vec::new();
        self.letters(paras.buffer(), at, t, &mut all);
        if let (Some(c), Some((x, y))) = (t.icon, paras.icon_x()) {
            let buffer = crate::fonts::icon_buffer(self.fonts, c, t.font.size);
            self.letters(&buffer, (at.0 + f64::from(x), at.1 + f64::from(y)), t, &mut all);
        }
        let mut out = Vec::new();
        // Under its letters, its shadows and outlines, as `render::curve_glyphs`.
        let from = t.stroke.as_ref().map_or(0.0, |(_, s)| s.width / 2.0);
        if let Some(fx) = &t.effects {
            for h in fx.shadows.iter().rev() {
                let by = fx.spread() + h.spread + from;
                let to = Affine::translate((f64::from(h.dx), f64::from(h.dy)));
                let path = to * spread(&all, by);
                out.push(Item::Shape(Shape { blur: h.blur.into(), ..Shape::fill(path, ink(h.color)) }));
            }
            for &(color, by) in fx.outlines.iter().rev() {
                out.push(Item::Shape(Shape::fill(spread(&all, by + from), ink(color))));
            }
        }
        let filled = t.fill.as_ref().map(|f| {
            self.grained(&f.gradient);
            gradient(&f.gradient, (f.rect.w, f.rect.h), 1.0, (f.rect.x, f.rect.y))
        });
        for l in &all {
            let mut text = l.text.clone();
            if let Some(f) = &filled {
                text.ink = f.clone();
            } else {
                text.unseen = l.color.0[3] == 0;
            }
            out.push(Item::Text(text));
        }
        if let Some((color, s)) = &t.stroke {
            let mut path = BezPath::new();
            for l in &all {
                l.each(|to, p| path.extend(to * p));
            }
            let how = How::Stroke(stroke(s, 1.0, s.width.into()));
            out.push(Item::Shape(Shape { path, ink: ink(*color), how, blur: 0.0 }));
        }
        out.retain(|i| !matches!(i, Item::Shape(s) if s.path.elements().is_empty()));
        out
    }
}

/// A run of letters, and the colour they'd be on their own.
struct Letters {
    text: Text,
    color: Rgba,
}

impl Letters {
    /// Each letter's outline, and what places it.
    fn each(&self, mut f: impl FnMut(Affine, &BezPath)) {
        for g in &self.text.glyphs {
            if let Some(o) = &g.outline {
                f(self.text.place(g), o);
            }
        }
    }
}

/// `letters`' shapes, each grown `by` all round.
fn spread(letters: &[Letters], by: f32) -> BezPath {
    let mut out = BezPath::new();
    for l in letters {
        let em = f64::from(by) / l.text.size;
        l.each(|to, p| {
            // Upright, as a grown shape is wound for y down.
            let grown = crate::paths::spread_path(p, false, em, 1e-3);
            out.extend(to * grown);
        });
    }
    out
}

struct FontFile(Arc<glyphon::cosmic_text::Font>);

impl AsRef<[u8]> for FontFile {
    fn as_ref(&self) -> &[u8] {
        self.0.data()
    }
}

/// From a path's units to where it's drawn.
fn place(p: &PathItem) -> Affine {
    Affine::translate((f64::from(p.origin.0), f64::from(p.origin.1))) * Affine::scale(p.scale.into())
}

fn placed(p: &PathItem) -> BezPath {
    place(p) * p.geometry.path.clone()
}

/// Stroke `s`, `width` wide, its lengths times `k`.
fn stroke(s: &crate::paths::Stroke, k: f64, width: f64) -> kurbo::Stroke {
    kurbo::Stroke::new(width)
        .with_caps(s.cap)
        .with_join(s.join)
        .with_miter_limit(s.miter_limit.into())
        .with_dashes(f64::from(s.dash_offset) * k, s.dash.iter().map(|d| f64::from(*d) * k))
}
