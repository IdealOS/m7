//! Groups drawn as one thing: faded, clipped to a path, masked, or blended with
//! what's under them (#101).
//!
//! A group with one of these props is drawn into a texture of its own, then put
//! where it goes as a picture is:
//!
//! - `opacity`: 0 to 1, on the group as a whole, so what overlaps in it doesn't
//!   show through itself.
//! - `clip_path`: SVG path data in the group's coordinates; the group shows only
//!   inside it. `clip_rule`: `nonzero` (unless set) or `evenodd`.
//! - `mask`: `alpha` or `luminance`. The group's first child isn't drawn: the rest
//!   show as much as it's opaque, or as it's light.
//! - `blend`: `multiply`, `screen`, `overlay`, `darken` or `lighten`, with what's
//!   under the group in the nearest group with an effect, canvas or window. That
//!   is drawn into a texture too, as the screen's own buffers can't be read.
//!
//! The scene makes such a group an [`crate::scene::ImageItem`] holding a [`Group`]:
//! its layers, where they are from the item's corner. The renderer draws its
//! texture before the frame that shows it ([`Renderer::prepare_groups`]) and keeps
//! it while the group is the same. Opacity and blending are done as it's put on
//! the frame, so a fade draws nothing again; clip and mask are done in the texture.
//! Groups nest.

use std::sync::Arc;

use protocol::Props;
use serde_json::Value;

use crate::scene::{ImageItem, Layer, PathItem, Rect, Rgba, layer_bounds};

/// How a group's colours mix with those under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
}

impl Blend {
    /// The names a group's `blend` can have.
    pub const NAMES: [&str; 6] = ["normal", "multiply", "screen", "overlay", "darken", "lighten"];

    pub fn named(name: &str) -> Option<Blend> {
        Some(match name {
            "normal" => Blend::Normal,
            "multiply" => Blend::Multiply,
            "screen" => Blend::Screen,
            "overlay" => Blend::Overlay,
            "darken" => Blend::Darken,
            "lighten" => Blend::Lighten,
            _ => return None,
        })
    }
}

/// What of a mask lets the group show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskBy {
    Alpha,
    Luminance,
}

/// A group's effects, from its props.
#[derive(Debug, Clone)]
pub struct Spec {
    pub opacity: f32,
    pub blend: Blend,
    /// Its clip path, and whether by the even-odd rule.
    pub clip: Option<(Arc<crate::paths::Geometry>, bool)>,
    pub mask: Option<MaskBy>,
}

impl Spec {
    /// No effect of its own: a texture for a group in it to blend with.
    pub const ISOLATED: Spec = Spec { opacity: 1.0, blend: Blend::Normal, clip: None, mask: None };

    /// The effects of a group with props `p`; `None` if it has none.
    pub fn of(p: &Props) -> Option<Spec> {
        let text = |k: &str| p.get(k).and_then(Value::as_str);
        let spec = Spec {
            opacity: p.get("opacity").and_then(Value::as_f64).map_or(1.0, |v| (v as f32).clamp(0.0, 1.0)),
            blend: blend_of(p),
            clip: text("clip_path")
                .and_then(|d| crate::paths::inline(d).ok())
                .map(|g| (g, text("clip_rule") == Some("evenodd"))),
            mask: match text("mask") {
                Some("alpha") => Some(MaskBy::Alpha),
                Some("luminance") => Some(MaskBy::Luminance),
                _ => None,
            },
        };
        let any =
            spec.opacity < 1.0 || spec.blend != Blend::Normal || spec.clip.is_some() || spec.mask.is_some();
        any.then_some(spec)
    }
}

/// How a group with props `p` blends.
pub fn blend_of(p: &Props) -> Blend {
    p.get("blend").and_then(Value::as_str).and_then(Blend::named).unwrap_or_default()
}

/// What's wrong with the effects in `p`, props set on a group.
pub fn check(p: &Props) -> Result<(), String> {
    let one_of = |k: &str, names: &[&str]| match p.get(k) {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) if names.contains(&s.as_str()) => Ok(()),
        Some(v) => Err(format!("group: {k}: {v} isn't one of {}", names.join(", "))),
    };
    one_of("blend", &Blend::NAMES)?;
    one_of("mask", &["none", "alpha", "luminance"])?;
    one_of("clip_rule", &["nonzero", "evenodd"])?;
    match p.get("clip_path") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(d)) => {
            crate::paths::inline(d).map(|_| ()).map_err(|e| format!("group: clip_path: {e}"))
        }
        Some(_) => Err("group: clip_path: not text".to_owned()),
    }
}

/// A group with effects, as the draw list has it.
#[derive(Debug, Clone)]
pub struct Group {
    /// What's in it, from the item's corner, bottom to top. A group in it that
    /// blends is alone in its layer.
    pub layers: Vec<Layer>,
    /// Its clip path, filled, from the item's corner.
    pub clip: Option<PathItem>,
    /// Its mask's layers, from the item's corner.
    pub mask: Option<(MaskBy, Vec<Layer>)>,
    pub opacity: f32,
    pub blend: Blend,
    /// Enlarged, for a magnifier (see [`crate::lens`]).
    pub lens: Option<Lens>,
}

/// A group shown enlarged with hard edges: its texture is `size` physical pixels,
/// each drawn `zoom` a side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lens {
    pub zoom: u32,
    pub size: (u32, u32),
}

impl Group {
    /// Its texture would hold the same pixels as `o`'s.
    pub(crate) fn same_pixels(&self, o: &Group) -> bool {
        self.clip == o.clip
            && same_layers(&self.layers, &o.layers)
            && match (&self.mask, &o.mask) {
                (None, None) => true,
                (Some((by, a)), Some((of, b))) => by == of && same_layers(a, b),
                _ => false,
            }
    }

    /// Whether `f` holds for any picture in it, or in a group in it.
    pub fn any_image(&self, f: &dyn Fn(&ImageItem) -> bool) -> bool {
        self.all_layers()
            .flat_map(|l| &l.images)
            .any(|i| f(i) || i.group.as_ref().is_some_and(|g| g.any_image(f)))
    }

    /// Change each picture in it, and in groups in it, with `f`.
    pub fn each_image(&mut self, f: &mut dyn FnMut(&mut ImageItem)) {
        let masks = self.mask.iter_mut().flat_map(|(_, l)| l.iter_mut());
        for i in self.layers.iter_mut().chain(masks).flat_map(|l| l.images.iter_mut()) {
            f(i);
            if let Some(g) = &mut i.group {
                Arc::make_mut(g).each_image(f);
            }
        }
    }

    /// Its layers and its mask's.
    pub fn all_layers(&self) -> impl Iterator<Item = &Layer> {
        self.layers.iter().chain(self.mask.iter().flat_map(|(_, l)| l))
    }
}

impl PartialEq for Group {
    fn eq(&self, o: &Group) -> bool {
        std::ptr::eq(self, o)
            || (self.opacity == o.opacity
                && self.blend == o.blend
                && self.lens == o.lens
                && self.same_pixels(o))
    }
}

/// `a` and `b` draw the same; pictures compared by what they show, not their pixels.
fn same_layers(a: &[Layer], b: &[Layer]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.transform == b.transform
                && a.quads == b.quads
                && a.texts == b.texts
                && a.paths == b.paths
                && a.images.len() == b.images.len()
                && a.images.iter().zip(&b.images).all(|(x, y)| crate::damage::same_image(x, y))
        })
}

/// The item that draws `layers` as one group, node `id` at `rect` with effects
/// `spec`, within `clip`; `None` if nothing of it shows. All of it in the
/// coordinates the group is drawn in; `mask` is what its mask child drew.
pub fn item(
    id: protocol::NodeId,
    spec: Spec,
    rect: Rect,
    clip: Rect,
    mut layers: Vec<Layer>,
    mask: Option<Vec<Layer>>,
) -> Option<ImageItem> {
    let mut mask = spec.mask.zip(mask);
    let bounds = |l: &[Layer]| l.iter().filter_map(layer_bounds).reduce(|a, b| a.union(&b));
    let mut area = bounds(&layers)?.intersect(&clip);
    if let Some((_, m)) = &mask {
        area = area.intersect(&bounds(m)?);
    }
    let mut path = spec.clip.map(|(geometry, even_odd)| {
        let b = geometry.bounds;
        PathItem {
            node: id,
            geometry,
            origin: (rect.x, rect.y),
            scale: 1.0,
            color: Rgba([255; 4]),
            gradient: None,
            paint: crate::scene::Paint::Fill { even_odd },
            rect: Rect { x: rect.x + b.x, y: rect.y + b.y, w: b.w, h: b.h },
            clip: Rect::INFINITE,
        }
    });
    if let Some(p) = &path {
        area = area.intersect(&p.rect.expand(2.0));
    }
    if area.is_empty() || spec.opacity <= 0.0 {
        return None;
    }
    let local = |l: &mut Layer| {
        open(l);
        l.canvas = None;
        *l = l.shifted(-area.x, -area.y);
    };
    layers.iter_mut().for_each(local);
    if let Some((_, m)) = &mut mask {
        m.iter_mut().for_each(local);
    }
    if let Some(p) = &mut path {
        *p = p.shifted(-area.x, -area.y);
    }
    let group = Group { layers, clip: path, mask, opacity: spec.opacity, blend: spec.blend, lens: None };
    Some(ImageItem {
        node: id,
        blob: format!("group:{id}"),
        pixels: None,
        shared: None,
        rect: area,
        clip,
        radius: 0.0,
        uv: Rect::UNIT,
        turn: 0,
        shader: None,
        group: Some(Arc::new(group)),
    })
}

/// Clips in `l` that cut nothing made none at all, so a group that only moved in
/// what clips it (a canvas panned) is the same group.
fn open(l: &mut Layer) {
    let wide = |drawn: Rect, clip: &mut Rect| {
        if drawn.expand(2.0).intersect(clip) == drawn.expand(2.0) {
            *clip = Rect::INFINITE;
        }
    };
    l.quads.iter_mut().for_each(|q| wide(q.rect, &mut q.clip));
    l.images.iter_mut().for_each(|i| wide(i.rect, &mut i.clip));
    l.paths.iter_mut().for_each(|p| wide(p.rect, &mut p.clip));
    // A text without a width is as wide as its clip.
    for t in l.texts.iter_mut().filter(|t| t.rect.w > 0.0) {
        wide(t.rect.expand(t.reach()), &mut t.clip);
    }
}
