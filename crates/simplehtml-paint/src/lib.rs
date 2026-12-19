//! A CPU painter for [simplehtml](https://crates.io/crates/simplehtml).
//!
//! simplehtml lays a page out but never draws it: its [`Layout`] is a list of
//! draw commands, [`Paint`]s. This crate is the other half for programs with
//! no GPU, or that want pixels in memory: a [`Painter`] measures text for
//! layout (it is a [`Measure`]) and draws a layout's paints into a
//! [`tiny_skia`] pixmap, shaping and rasterizing text with
//! [cosmic-text](https://crates.io/crates/cosmic-text).
//!
//! ```
//! use simplehtml_paint::{NoImages, Painter, View};
//!
//! let doc = simplehtml::normalize("<h1>Hello</h1><p>From <b>simplehtml</b>.</p>");
//! let mut painter = Painter::new();
//! let pixmap = painter.render(&doc, 400.0, 2000.0, &NoImages, View::default()).unwrap();
//! assert_eq!(pixmap.width(), 400);
//! ```
//!
//! # Fonts
//!
//! With the `fonts` feature (on by default), [`Painter::new`] draws with the
//! fonts of `simplehtml-fonts` only, built in: Liberation Sans, Serif and Mono
//! for the generic families and the faces metric-compatible with Arial, Times,
//! Courier, Calibri, Cambria and Georgia. A page then looks the same on every
//! machine. [`Painter::with_font_system`] draws with any fonts you load.
//!
//! # What it draws
//!
//! Everything `PAINT.md` in simplehtml describes: fills with rounded corners,
//! solid, dashed and dotted borders, dashed text decorations, text (with its
//! letter spacing), pictures stretched or repeated, and nested clips. Colours
//! are blended in sRGB, as browsers do. Pictures come from your [`Images`]
//! ([`Pictures`] holds those a `simplehtml::pictures::PictureLoader` loaded);
//! an image with none draws as a faint grey box, as in IdealOS. The note a
//! truncated layout needs ([`Layout::truncated`]) is the caller's to draw.

#![warn(missing_docs)]

mod canvas;
mod text;

use cosmic_text::FontSystem;
use simplehtml::layout::{Font, Intrinsics, Layout, Measure, Paint, fitting_width, layout, layout_in_view};
use simplehtml::pictures::Picture;
use simplehtml::{Doc, NodeId, Rgba};
use tiny_skia::{Pixmap, PixmapMut, PixmapRef};

pub use cosmic_text;
pub use tiny_skia;

/// The pictures a page's images and backgrounds show, by image node.
pub trait Images {
    /// The decoded picture for image node `node`, if there is one.
    fn picture(&self, node: NodeId) -> Option<PixmapRef<'_>>;

    /// Its natural size in CSS pixels, which layout gives it room by: by
    /// default the picture's size in pixels.
    fn size(&self, node: NodeId) -> Option<(f32, f32)> {
        self.picture(node).map(|p| (p.width() as f32, p.height() as f32))
    }
}

/// No pictures: every image draws as a placeholder.
pub struct NoImages;

impl Images for NoImages {
    fn picture(&self, _: NodeId) -> Option<PixmapRef<'_>> {
        None
    }
}

/// Decoded pictures by node, ready to draw: what
/// `simplehtml::pictures::load_all` loaded, as pixmaps.
#[derive(Default)]
pub struct Pictures {
    by_node: std::collections::HashMap<NodeId, std::sync::Arc<Pixmap>>,
}

impl Pictures {
    /// `pictures` made into pixmaps, each picture once however many nodes
    /// show it.
    pub fn new(pictures: &std::collections::HashMap<NodeId, std::sync::Arc<Picture>>) -> Pictures {
        let mut made: Vec<(*const Picture, std::sync::Arc<Pixmap>)> = Vec::new();
        let mut by_node = std::collections::HashMap::new();
        for (&node, picture) in pictures {
            let key = std::sync::Arc::as_ptr(picture);
            let pixmap = match made.iter().find(|(k, _)| *k == key) {
                Some((_, p)) => p.clone(),
                None => {
                    let Some(p) = pixmap(picture) else { continue };
                    let p = std::sync::Arc::new(p);
                    made.push((key, p.clone()));
                    p
                }
            };
            by_node.insert(node, pixmap);
        }
        Pictures { by_node }
    }
}

impl Images for Pictures {
    fn picture(&self, node: NodeId) -> Option<PixmapRef<'_>> {
        self.by_node.get(&node).map(|p| p.as_ref().as_ref())
    }
}

/// A decoded picture as a pixmap (premultiplied), if it's the size it says.
pub fn pixmap(picture: &Picture) -> Option<Pixmap> {
    let size = tiny_skia::IntSize::from_wh(picture.width, picture.height)?;
    if picture.rgba.len() != size.width() as usize * size.height() as usize * 4 {
        return None;
    }
    let premultiplied = picture
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|c| {
            let p = tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
            [p.red(), p.green(), p.blue(), p.alpha()]
        })
        .collect();
    Pixmap::from_vec(premultiplied, size)
}

/// Where and how a layout is drawn into a pixmap.
#[derive(Clone, Copy, Debug)]
pub struct View {
    /// Device pixels per CSS pixel: 2 for a Retina screen.
    pub scale: f32,
    /// How far down the page the pixmap's top is, in CSS pixels.
    pub scroll: f32,
    /// What fills the pixmap first, under the page's own background.
    pub background: Rgba,
}

impl Default for View {
    /// 1:1, from the top, on white.
    fn default() -> View {
        View { scale: 1.0, scroll: 0.0, background: Rgba([255, 255, 255, 255]) }
    }
}

/// Measures text for simplehtml's layout and draws layouts into pixels, with
/// one set of fonts so what's drawn fits what was measured.
pub struct Painter {
    fonts: FontSystem,
    text: text::Text,
}

impl Default for Painter {
    fn default() -> Painter {
        Painter::new()
    }
}

impl Painter {
    /// A painter with the built-in fonts only (the `fonts` feature), or,
    /// without them, the system's.
    pub fn new() -> Painter {
        #[cfg(feature = "fonts")]
        let fonts = bundled_fonts();
        #[cfg(not(feature = "fonts"))]
        let fonts = FontSystem::new();
        Painter::with_font_system(fonts)
    }

    /// A painter that measures and draws with `fonts`. Text in a family it
    /// lacks is set in its sans-serif one.
    pub fn with_font_system(fonts: FontSystem) -> Painter {
        Painter { fonts, text: text::Text::default() }
    }

    /// The fonts it draws with, to load more.
    pub fn font_system(&mut self) -> &mut FontSystem {
        &mut self.fonts
    }

    /// `doc` laid out `width` CSS pixels wide, measured with these fonts and
    /// with `images`' sizes.
    pub fn layout(&mut self, doc: &Doc, width: f32, images: &dyn Images) -> Layout {
        layout(doc, width, self, &|node| images.size(node))
    }

    /// Draw `layout` into `pixmap` as `view` says: the view's background,
    /// then the page's, then each paint in order.
    pub fn paint(&mut self, layout: &Layout, images: &dyn Images, view: View, pixmap: &mut PixmapMut) {
        let mut canvas = canvas::Canvas::new(pixmap, view);
        canvas.background(view.background);
        canvas.background(layout.background);
        for paint in &layout.paints {
            canvas.paint(paint, images, &mut self.fonts, &mut self.text);
        }
    }

    /// `doc` laid out for a view `width` CSS pixels wide, as mail apps show
    /// email: at the view's width, or, for a page that can't be that narrow
    /// (a 600 px table in a 400 px view), at the narrowest it can be, to be
    /// shown smaller by the zoom returned. The zoom comes in steps of 1/32
    /// and is never below a half; past that the page is cut off at the right.
    pub fn fit(&mut self, doc: &Doc, width: f32, images: &dyn Images) -> (Layout, f32) {
        let sizes = |node| images.size(node);
        let mut kept = Intrinsics::default();
        let at = fitting_width(doc, width, self, &sizes, &mut kept);
        let laid = layout_in_view(doc, at, width, self, &sizes, &mut kept);
        let wide = extent(&laid);
        let zoom = if wide > width + 0.5 { ((width / wide * 32.0).floor() / 32.0).max(0.5) } else { 1.0 };
        (laid, zoom)
    }

    /// `doc` fitted to a view `width` CSS pixels wide ([`Painter::fit`]) and
    /// drawn from its top, as tall as it is up to `max_height` CSS pixels, at
    /// `view`'s scale. None when the pixmap would be too big to make.
    pub fn render(
        &mut self,
        doc: &Doc,
        width: f32,
        max_height: f32,
        images: &dyn Images,
        view: View,
    ) -> Option<Pixmap> {
        let (laid, zoom) = self.fit(doc, width, images);
        let height = (laid.height * zoom).min(max_height).max(1.0);
        let px = |v: f32| (v * view.scale).ceil().max(1.0) as u32;
        let mut pixmap = Pixmap::new(px(width), px(height))?;
        let view = View { scale: view.scale * zoom, scroll: view.scroll / zoom, ..view };
        self.paint(&laid, images, view, &mut pixmap.as_mut());
        Some(pixmap)
    }
}

/// How far right a layout reaches: its boxes, and what's drawn, but not past
/// the clip it's drawn in.
fn extent(laid: &Layout) -> f32 {
    let mut clips: Vec<f32> = Vec::new();
    let boxes = laid.boxes.values().fold(0.0_f32, |r, b| r.max(b.x + b.w));
    laid.paints.iter().fold(boxes, |r, p| {
        let right = match p {
            Paint::Clip { rect } => {
                clips.push(clips.last().map_or(rect.x + rect.w, |&o| o.min(rect.x + rect.w)));
                return r;
            }
            Paint::EndClip => {
                clips.pop();
                return r;
            }
            Paint::Fill { rect, .. }
            | Paint::Line { rect, .. }
            | Paint::Border { rect, .. }
            | Paint::Image { rect, .. }
            | Paint::Background { clip: rect, .. } => rect.x + rect.w,
            Paint::Text { x, w, .. } => x + w,
        };
        r.max(clips.last().map_or(right, |&c| c.min(right)))
    })
}

impl Measure for Painter {
    fn width(&mut self, text: &str, font: &Font) -> f32 {
        self.text.width(&mut self.fonts, text, font)
    }
}

/// A font system with only the built-in fonts, which stand for the generic
/// families too: what [`Painter::new`] uses.
#[cfg(feature = "fonts")]
pub fn bundled_fonts() -> FontSystem {
    use std::sync::Arc;

    let mut db = cosmic_text::fontdb::Database::new();
    for face in simplehtml_fonts::FACES {
        db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(face)));
    }
    for (generic, family) in simplehtml_fonts::GENERIC {
        match generic {
            "serif" => db.set_serif_family(family),
            "monospace" => db.set_monospace_family(family),
            _ => db.set_sans_serif_family(family),
        }
    }
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

/// `pixmap` as a PNG file's bytes (8-bit RGBA, not premultiplied).
#[cfg(feature = "png")]
pub fn encode_png(pixmap: PixmapRef) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, pixmap.width(), pixmap.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let rgba: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    // Writing to memory fails only for sizes the pixmap can't have.
    let mut writer = encoder.write_header().expect("a PNG header");
    writer.write_image_data(&rgba).expect("PNG data");
    writer.finish().expect("a PNG's end");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_pictures_draw_at_their_nodes() {
        let doc = simplehtml::normalize("<img src='cid:a'><img src='cid:a'><img src='cid:b'>");
        let red =
            std::sync::Arc::new(Picture { width: 2, height: 1, rgba: vec![255, 0, 0, 128, 255, 0, 0, 128] });
        let nodes: Vec<NodeId> = simplehtml::pictures::sources(&doc).map(|(n, _)| n).collect();
        let loaded = [(nodes[0], red.clone()), (nodes[1], red)].into_iter().collect();
        let pictures = Pictures::new(&loaded);
        let px = pictures.picture(nodes[0]).unwrap();
        assert_eq!((px.width(), px.height()), (2, 1));
        assert_eq!(px.pixel(0, 0).unwrap().demultiply().red(), 255, "premultiplied, and back");
        assert_eq!(px.pixel(0, 0).unwrap().alpha(), 128);
        assert!(pictures.picture(nodes[2]).is_none());
        assert_eq!(pictures.size(nodes[1]), Some((2.0, 1.0)));
        // Not the size it says: not drawn.
        assert!(pixmap(&Picture { width: 3, height: 3, rgba: vec![0; 4] }).is_none());
    }
}
