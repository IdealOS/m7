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

use crate::gpu_work;
use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use protocol::Props;
use serde_json::Value;

use crate::render::{Renderer, Target, layer_bounds};
use crate::scene::{DrawList, ImageItem, Layer, PathItem, Rect, Rgba};
use crate::transform::Affine;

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
    fn same_pixels(&self, o: &Group) -> bool {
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

/// How a group's texture maps to its item.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// Where the texture goes, in the item's coordinates (physical px): what it
    /// covers, a whole number of texels.
    rect: [f32; 4],
    size: (u32, u32),
    /// From the item's corner to the texture's, logical px.
    map: Affine,
}

impl Place {
    /// For a group at `rect`, drawn through `xf` at display `scale`. Its texels are
    /// the frame's own pixels when it isn't turned or slanted, so it's as sharp as
    /// without a texture; else as fine as it's drawn at most.
    fn of(rect: Rect, xf: Option<Affine>, scale: f32, limit: u32) -> Option<Place> {
        let t = xf.unwrap_or(Affine::IDENTITY);
        let upright = t.b == 0.0 && t.c == 0.0 && t.a == t.d && t.a > 0.0;
        let (mut k, mut e, mut f) = if upright { (t.a, t.e, t.f) } else { (t.stretch().1, 0.0, 0.0) };
        let long = rect.w.max(rect.h) * k * scale + 2.0;
        if long > limit as f32 {
            (k, e, f) = (k * limit as f32 / long, 0.0, 0.0);
        }
        if !(k > 0.0 && k.is_finite()) {
            return None;
        }
        // Where it goes on the frame (or, turned, on a grid of its own), and the
        // whole pixels that covers. A hair past a pixel's edge is on it.
        const HAIR: f32 = 1e-3;
        let (x, y) = ((k * rect.x + e) * scale, (k * rect.y + f) * scale);
        let (l, t) = ((x + HAIR).floor(), (y + HAIR).floor());
        let r = (x + rect.w * k * scale - HAIR).ceil();
        let b = (y + rect.h * k * scale - HAIR).ceil();
        let size = ((r - l).max(1.0), (b - t).max(1.0));
        let off = |v: f32| if v.abs() <= HAIR { 0.0 } else { v / scale };
        Some(Place {
            rect: [(l - e * scale) / k, (t - f * scale) / k, size.0 / k, size.1 / k],
            size: (size.0 as u32, size.1 as u32),
            map: Affine { a: k, d: k, e: off(x - l), f: off(y - t), ..Affine::IDENTITY },
        })
    }

    /// For a lens whose texture goes, enlarged, at `rect`.
    fn enlarged(rect: Rect, lens: Lens, scale: f32, limit: u32) -> Option<Place> {
        let (w, h) = lens.size;
        let rect = [rect.x * scale, rect.y * scale, rect.w * scale, rect.h * scale];
        (w > 0 && h > 0 && w <= limit && h <= limit).then_some(Place {
            rect,
            size: lens.size,
            map: Affine::IDENTITY,
        })
    }

    /// The same texture, whatever it's put on.
    fn same_texels(&self, o: &Place) -> bool {
        self.size == o.size
            && self.map.a == o.map.a
            && (self.map.e - o.map.e).abs() < 2e-3
            && (self.map.f - o.map.f).abs() < 2e-3
    }

    /// `l`, from the item's corner, as drawn into the texture.
    fn mapped(&self, l: &Layer) -> Layer {
        if l.transform.is_none() && self.map.is_translation() {
            return if self.map.is_identity() {
                l.clone()
            } else {
                crate::buffered::moved(l, self.map.e, self.map.f)
            };
        }
        Layer { transform: Some(l.transform.unwrap_or(Affine::IDENTITY).then(&self.map)), ..l.clone() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    rect: [f32; 4],
    params: [f32; 4],
    clip: [f32; 4],
    uv: [f32; 4],
}

/// A texture to draw into, and read.
#[derive(Clone)]
struct Canvas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    size: (u32, u32),
}

/// Textures are made in steps of this many pixels a side: making one can stall the
/// Pi for tens of ms, so a group growing a little keeps its own.
const STEP: u32 = 64;

/// A group's texture, kept while it's drawn.
struct Kept {
    canvas: Canvas,
    place: Place,
    scale: f32,
    group: Arc<Group>,
    used: bool,
}

/// What draws a group's texture, as the renderer needs it.
pub(crate) struct Shown {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
}

/// The groups' textures and what's needed to draw them.
#[derive(Default)]
pub(crate) struct Groups {
    kept: HashMap<String, Kept>,
    pipelines: Option<Pipelines>,
    /// A mask, or a copy of what's under a blended group, while a group is drawn.
    scratch: Option<Canvas>,
    drawn: usize,
}

struct Pipelines {
    group: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    mask_alpha: wgpu::RenderPipeline,
    mask_luminance: wgpu::RenderPipeline,
}

impl Groups {
    pub(crate) fn begin_frame(&mut self) {
        self.drawn = 0;
        self.kept.values_mut().for_each(|k| k.used = false);
    }

    pub(crate) fn end_frame(&mut self) {
        self.kept.retain(|_, k| k.used);
        if self.kept.is_empty() {
            self.scratch = None;
        }
    }

    /// Keep `blob`'s texture through this frame.
    pub(crate) fn keep(&mut self, blob: &str) {
        if let Some(k) = self.kept.get_mut(blob) {
            k.used = true;
        }
    }

    /// Bytes its textures take.
    pub(crate) fn bytes(&self) -> u64 {
        let size = |c: &Canvas| u64::from(c.size.0) * u64::from(c.size.1) * 4;
        self.kept.values().map(|k| size(&k.canvas)).chain(self.scratch.iter().map(size)).sum()
    }

    /// Textures drawn this frame rather than kept.
    pub(crate) fn drawn(&self) -> usize {
        self.drawn
    }

    pub(crate) fn shown(&self, blob: &str) -> Option<Shown> {
        let k = self.kept.get(blob)?;
        let (w, h) = (k.canvas.size.0 as f32, k.canvas.size.1 as f32);
        let uv = [0.0, 0.0, k.place.size.0 as f32 / w, k.place.size.1 as f32 / h];
        Some(Shown { rect: k.place.rect, uv })
    }

    pub(crate) fn pipeline(&self) -> Option<&wgpu::RenderPipeline> {
        self.pipelines.as_ref().map(|p| &p.group)
    }

    pub(crate) fn bind_group(&self, blob: &str) -> Option<&wgpu::BindGroup> {
        self.kept.get(blob).map(|k| &k.canvas.bind_group)
    }
}

impl Pipelines {
    fn new(device: &wgpu::Device, r: &Renderer) -> Pipelines {
        let shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("group"),
                source: wgpu::ShaderSource::Wgsl(
                    concat!(include_str!("image.wgsl"), include_str!("group.wgsl")).into(),
                ),
            },
        );
        let (globals, texture) = (r.globals_layout(), r.sampler_layout());
        let attributes =
            wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];
        let pipeline = |fs: &str, layouts: &[Option<&wgpu::BindGroupLayout>], blend| {
            let mask = fs.starts_with("fs_mask");
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("group"),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            let instances = [Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &attributes,
            })];
            gpu_work::pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some(fs),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some(if mask { "vs_mask" } else { "vs_main" }),
                        compilation_options: Default::default(),
                        buffers: if mask { &[] } else { &instances },
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: if mask {
                            wgpu::PrimitiveTopology::TriangleList
                        } else {
                            wgpu::PrimitiveTopology::TriangleStrip
                        },
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(fs),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: r.format(),
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let times = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::SrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let times = Some(wgpu::BlendState { color: times, alpha: times });
        let one = [Some(globals), Some(texture)];
        Pipelines {
            group: pipeline("fs_group", &one, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING)),
            blend: pipeline("fs_blend", &[Some(globals), Some(texture), Some(texture)], None),
            mask_alpha: pipeline("fs_mask_alpha", &one, times),
            mask_luminance: pipeline("fs_mask_luminance", &one, times),
        }
    }
}

impl Renderer {
    /// Draw the textures of the groups in `layers` that show in any of `areas`
    /// (logical px on the target; `None` for all of it), unless they're kept from
    /// before. Submits to `queue`: called before anything else of a draw is written.
    pub(crate) fn prepare_groups(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layers: &[Layer],
        scale: f32,
        areas: Option<&[Rect]>,
    ) {
        for l in layers {
            for i in l.images.iter().filter(|i| i.group.is_some()) {
                let at = i.rect.intersect(&i.clip);
                let at = l.transform.map_or(at, |t| t.bounds(at)).expand(1.0);
                if areas.is_none_or(|a| a.iter().any(|r| !r.intersect(&at).is_empty())) {
                    self.draw_group(device, queue, i, l.transform, scale);
                }
            }
        }
    }

    fn draw_group(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        item: &ImageItem,
        xf: Option<Affine>,
        scale: f32,
    ) {
        let Some(group) = &item.group else { return };
        let limit = device.limits().max_texture_dimension_2d;
        let place = match group.lens {
            Some(l) => Place::enlarged(item.rect, l, scale, limit),
            None => Place::of(item.rect, xf, scale, limit),
        };
        let Some(place) = place else { return };
        if self.groups.pipelines.is_none() {
            self.groups.pipelines = Some(Pipelines::new(device, self));
        }
        let mut canvas = None;
        if let Some(k) = self.groups.kept.get_mut(&item.blob) {
            if k.scale == scale
                && k.place.same_texels(&place)
                && (Arc::ptr_eq(&k.group, group) || k.group.same_pixels(group))
            {
                (k.used, k.place, k.group) = (true, place, group.clone());
                // What it's drawn from, for when it's drawn again.
                group.all_layers().for_each(|l| self.keep(l));
                return;
            }
            canvas = Some(k.canvas.clone()).filter(|c| roomy(c.size, place.size));
        }
        let canvas = canvas.unwrap_or_else(|| self.canvas(device, place.size, limit));

        // Its layers, up to each group that blends, then that.
        let layers: Vec<Layer> = group.layers.iter().map(|l| place.mapped(l)).collect();
        let blends =
            |l: &Layer| l.images.iter().any(|i| i.group.as_ref().is_some_and(|g| g.blend != Blend::Normal));
        let mut fresh = true;
        let mut from = 0;
        while from < layers.len() || fresh {
            let run = layers[from..].iter().take_while(|l| !blends(l)).count();
            if run > 0 || fresh {
                self.draw_onto(device, queue, &canvas, layers[from..from + run].to_vec(), scale, fresh);
                fresh = false;
            }
            from += run;
            if let Some(l) = layers.get(from) {
                self.prepare_groups(device, queue, std::slice::from_ref(l), scale, None);
                l.images.iter().for_each(|i| self.blend(device, queue, &canvas, i, l.transform, scale));
                from += 1;
            }
        }
        // Then only as much of it as its clip path and its mask let show.
        let path = group.clip.as_ref().map(|p| Layer { paths: vec![p.clone()], ..Layer::default() });
        let path = path.map(|l| (MaskBy::Alpha, vec![place.mapped(&l)]));
        let mask = group.mask.as_ref().map(|(by, m)| (*by, m.iter().map(|l| place.mapped(l)).collect()));
        for (by, layers) in path.into_iter().chain(mask) {
            let over = self.scratch(device, canvas.size, limit);
            self.draw_onto(device, queue, &over, layers, scale, true);
            self.mask(device, queue, &canvas, &over, by);
        }
        self.groups.drawn += 1;
        let kept = Kept { canvas, place, scale, group: group.clone(), used: true };
        self.groups.kept.insert(item.blob.clone(), kept);
    }

    /// Draw `layers` onto `canvas`, cleared first if `fresh`.
    fn draw_onto(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        canvas: &Canvas,
        layers: Vec<Layer>,
        scale: f32,
        fresh: bool,
    ) {
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("group") });
        let list = DrawList { layers, ..DrawList::default() };
        self.fresh = fresh;
        let to = Target::Whole(&canvas.view);
        self.draw_to(
            device,
            queue,
            &mut encoder,
            to,
            canvas.size,
            scale,
            &list,
            Rgba::TRANSPARENT,
            None,
            true,
        );
        // The next draw writes over what this one drew from.
        gpu_work::submit(queue, Some(encoder));
    }

    /// Multiply `canvas` by what `mask` lets show.
    fn mask(&self, device: &wgpu::Device, queue: &wgpu::Queue, canvas: &Canvas, mask: &Canvas, by: MaskBy) {
        let Some(p) = &self.groups.pipelines else { return };
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("group mask") });
        {
            let mut pass = onto(&mut encoder, canvas);
            pass.set_pipeline(match by {
                MaskBy::Alpha => &p.mask_alpha,
                MaskBy::Luminance => &p.mask_luminance,
            });
            pass.set_bind_group(0, self.globals_at(None, canvas.size), &[]);
            pass.set_bind_group(1, &mask.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu_work::submit(queue, Some(encoder));
    }

    /// Blend group `item`, whose texture is ready, with what `canvas` holds.
    fn blend(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        canvas: &Canvas,
        item: &ImageItem,
        xf: Option<Affine>,
        scale: f32,
    ) {
        let (Some(group), Some(shown)) = (&item.group, self.groups.shown(&item.blob)) else { return };
        let drawn = xf.map_or(item.rect, |t| t.bounds(item.rect)).expand(2.0);
        let Some([x, y, w, h]) = crate::render::scissor(drawn, scale, canvas.size) else { return };
        let limit = device.limits().max_texture_dimension_2d;
        let under = self.scratch(device, canvas.size, limit);
        let xf = xf.map(|t| t.physical(scale));
        if let Some(xf) = &xf {
            self.prepare_xf_globals(device, queue, None, canvas.size, xf);
        }
        self.set_globals(queue, canvas.size);
        let c = item.clip;
        let instance = Instance {
            rect: shown.rect,
            params: [f32::from(group.blend as u8), 0.0, 0.0, group.opacity],
            clip: [c.x * scale, c.y * scale, c.w * scale, c.h * scale],
            uv: shown.uv,
        };
        let buffer = gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("group blend"),
                size: std::mem::size_of::<Instance>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        );
        gpu_work::write_buffer(queue, &buffer, 0, bytemuck::bytes_of(&instance));
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("group blend") });
        let origin = wgpu::Origin3d { x, y, z: 0 };
        let part = |texture| wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin,
            aspect: wgpu::TextureAspect::All,
        };
        encoder.copy_texture_to_texture(
            part(&canvas.texture),
            part(&under.texture),
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let (Some(p), Some(texture)) = (&self.groups.pipelines, self.groups.bind_group(&item.blob)) else {
            return;
        };
        {
            let mut pass = onto(&mut encoder, canvas);
            pass.set_scissor_rect(x, y, w, h);
            pass.set_pipeline(&p.blend);
            pass.set_bind_group(0, self.globals_through(None, canvas.size, xf.as_ref()), &[]);
            pass.set_bind_group(1, texture, &[]);
            pass.set_bind_group(2, &under.bind_group, &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..4, 0..1);
        }
        gpu_work::submit(queue, Some(encoder));
    }

    /// The scratch texture, at least `size`.
    fn scratch(&mut self, device: &wgpu::Device, size: (u32, u32), limit: u32) -> Canvas {
        if let Some(c) = &self.groups.scratch
            && c.size.0 >= size.0
            && c.size.1 >= size.1
        {
            return c.clone();
        }
        let had = self.groups.scratch.as_ref().map_or((0, 0), |c| c.size);
        let made = self.canvas(device, (size.0.max(had.0), size.1.max(had.1)), limit);
        self.groups.scratch = Some(made.clone());
        made
    }

    fn canvas(&self, device: &wgpu::Device, size: (u32, u32), limit: u32) -> Canvas {
        let step = |v: u32| v.next_multiple_of(STEP).min(limit);
        let size = (step(size.0), step(size.1));
        let texture = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("group"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format(),
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.image_bind_group("group", &view, device);
        Canvas { texture, view, bind_group, size }
    }
}

/// A pass drawing over what `canvas` holds.
fn onto<'e>(encoder: &'e mut wgpu::CommandEncoder, canvas: &Canvas) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("group"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &canvas.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// A texture of `have` holds `need`, without being far too big for it (a pass
/// loads and stores all of it).
fn roomy(have: (u32, u32), need: (u32, u32)) -> bool {
    let area = |(w, h): (u32, u32)| u64::from(w + STEP) * u64::from(h + STEP);
    have.0 >= need.0 && have.1 >= need.1 && area(have) <= 2 * area(need)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::Offscreen;
    use crate::scene::{ROOT, Scene};
    use kurbo::Shape as _;
    use protocol::{NodeKind, SceneOp};
    use serde_json::json;

    const W: u32 = 160;
    const H: u32 = 120;

    /// Add `tree` (`{type, ...props, children}`) under `parent`, ids in order from 1.
    fn add(s: &mut Scene, parent: protocol::NodeId, tree: &Value, next: &mut protocol::NodeId) {
        let mut props = tree.as_object().unwrap().clone();
        let kind: NodeKind = serde_json::from_value(props.remove("type").unwrap()).unwrap();
        let children = props.remove("children");
        let id = *next;
        *next += 1;
        s.apply(SceneOp::Create { id, kind, props });
        s.apply(SceneOp::Insert { parent, child: id, index: usize::MAX });
        for c in children.iter().filter_map(Value::as_array).flatten() {
            add(s, id, c, next);
        }
    }

    /// A white window the size of the picture with `children` in it.
    fn scene(children: Value) -> Scene {
        let mut s = Scene::new();
        let page = json!({"type": "rect", "x": 0, "y": 0, "w": W, "h": H, "color": "#ffffff"});
        let mut all = vec![page];
        all.extend(children.as_array().unwrap().iter().cloned());
        let root = json!({"type": "group", "x": 0, "y": 0, "w": W, "h": H, "children": all});
        add(&mut s, ROOT, &root, &mut 1);
        s.set_layout(crate::layout::Computed::default());
        s
    }

    fn target(buffered: bool, scale: f32) -> Option<Offscreen> {
        let size = |v: u32| (v as f32 * scale) as u32;
        match Offscreen::new(size(W), size(H), wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(mut t) => {
                t.set_buffered(buffered);
                Some(t)
            }
            Err(e) => {
                eprintln!("no GPU adapter: skipped ({e})");
                None
            }
        }
    }

    fn shot(t: &mut Offscreen, s: &Scene, scale: f32, damage: Option<&[Rect]>) -> Vec<u8> {
        let mut out = Vec::new();
        t.render(&s.draw_list(), scale, Rgba::BLACK, damage, |r| out.extend_from_slice(r)).unwrap();
        out
    }

    fn linear(v: f32) -> f32 {
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }
    fn srgb(v: f32) -> f32 {
        if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
    }

    /// Straight sRGB colour and alpha, 0 to 1: how the references are worked out.
    type Px = [f32; 4];
    const WHITE: Px = [1.0; 4];
    const RED: Px = [1.0, 0.0, 0.0, 1.0];
    const BLUE: Px = [0.0, 0.0, 1.0, 1.0];

    fn faded(c: Px, a: f32) -> Px {
        [c[0], c[1], c[2], c[3] * a]
    }

    /// `s` over opaque `b`, mixed in linear light as the compositor does.
    fn over(s: Px, b: Px) -> Px {
        let ch = |i: usize| srgb(linear(s[i]) * s[3] + linear(b[i]) * (1.0 - s[3]));
        [ch(0), ch(1), ch(2), 1.0]
    }

    /// Render `s` buffered and not, at two display scales, against `want`: the colour
    /// at a point, logical px, sampled 4 by 4 a pixel and mixed in linear light.
    fn check(what: &str, s: &Scene, want: impl Fn(f32, f32) -> Px) {
        for (scale, buffered) in [(1.0, false), (1.0, true), (2.0, false)] {
            let Some(mut t) = target(buffered, scale) else { return };
            let got = shot(&mut t, s, scale, None);
            let (w, h) = ((W as f32 * scale) as usize, (H as f32 * scale) as usize);
            let (mut sum, mut wrong) = (0.0, Vec::new());
            for y in 0..h {
                for x in 0..w {
                    let mut mean = [0.0; 3];
                    for k in 0..16 {
                        let at = |v: usize, k: usize| (v as f32 + (k as f32 + 0.5) / 4.0) / scale;
                        let c = want(at(x, k % 4), at(y, k / 4));
                        (0..3).for_each(|i| mean[i] += linear(c[i]) / 16.0);
                    }
                    let px = &got[(y * w + x) * 4..][..4];
                    let off =
                        (0..3).map(|i| (f32::from(px[i]) - srgb(mean[i]) * 255.0).abs()).fold(0.0, f32::max);
                    sum += off;
                    // An edge's coverage is worked out differently: a pixel there
                    // may be off, not one whose samples all agree.
                    let c = want((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
                    let flat = (0..3).all(|i| (srgb(mean[i]) - c[i]).abs() < 1e-3);
                    if off > 3.0 && flat && edge_free(&want, x, y, scale) {
                        wrong.push((x, y, px.to_vec(), c));
                    }
                }
            }
            let mean = sum / (w * h) as f32;
            let how = format!("{what} at {scale}, buffered {buffered}");
            assert!(wrong.is_empty(), "{how}: {} wrong, first {:?}", wrong.len(), wrong[0]);
            assert!(mean < 1.0, "{how}: mean difference {mean}");
        }
    }

    /// Whether the pixels round (`x`, `y`) are all wanted the same.
    fn edge_free(want: &impl Fn(f32, f32) -> Px, x: usize, y: usize, scale: f32) -> bool {
        let at = |dx: f32, dy: f32| want((x as f32 + 0.5 + dx) / scale, (y as f32 + 0.5 + dy) / scale);
        let c = at(0.0, 0.0);
        (0..8).all(|k| {
            let (y, x) = (k as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
            at(x * 2.0, y * 2.0) == c
        })
    }

    fn inside(r: [f32; 4], x: f32, y: f32) -> bool {
        x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3]
    }

    const A: [f32; 4] = [20.0, 20.0, 60.0, 50.0];
    const B: [f32; 4] = [50.0, 40.0, 70.0, 50.0];

    fn rect(r: [f32; 4], color: &str) -> Value {
        json!({"type": "rect", "x": r[0], "y": r[1], "w": r[2], "h": r[3], "color": color})
    }

    /// A group the size of the window with `props`, of `children`.
    fn group(mut props: Value, children: Value) -> Value {
        let p = props.as_object_mut().unwrap();
        for (k, v) in [("type", json!("group")), ("w", json!(W)), ("h", json!(H)), ("children", children)] {
            p.insert(k.into(), v);
        }
        props
    }

    /// Red `A` with blue `B` over it.
    fn overlapping(x: f32, y: f32) -> Option<Px> {
        if inside(B, x, y) { Some(BLUE) } else { inside(A, x, y).then_some(RED) }
    }

    fn pair() -> Value {
        json!([rect(A, "#ff0000"), rect(B, "#0000ff")])
    }

    #[test]
    fn a_faded_groups_overlapping_children_look_like_one_thing() {
        let s = scene(json!([group(json!({"opacity": 0.5}), pair())]));
        check("opacity", &s, |x, y| overlapping(x, y).map_or(WHITE, |c| over(faded(c, 0.5), WHITE)));
        // A path in it, and one group in another.
        let inner = group(json!({"opacity": 0.5}), pair());
        let s = scene(json!([group(json!({"opacity": 0.5}), json!([rect(A, "#00ff00"), inner]))]));
        check("nested", &s, |x, y| {
            let green = [0.0, 1.0, 0.0, 1.0];
            // Blue at half over nothing stays half; over green, it's opaque.
            let c = match (overlapping(x, y), inside(A, x, y)) {
                (Some(c), true) => over(faded(c, 0.5), green),
                (Some(c), false) => faded(c, 0.5),
                (None, _) => return WHITE,
            };
            over(faded(c, 0.5), WHITE)
        });
        // Wholly faded, it isn't there; at 1 it's no texture's work.
        let s = scene(json!([group(json!({"opacity": 0}), pair())]));
        check("gone", &s, |_, _| WHITE);
        let s = scene(json!([group(json!({"opacity": 1, "blend": "normal", "mask": "none"}), pair())]));
        assert!(s.draw_list().layers.iter().all(|l| l.images.is_empty()));
        check("whole", &s, |x, y| overlapping(x, y).unwrap_or(WHITE));
    }

    const STAR: &str = "M80 10 L109 100 L32 44 L128 44 L51 100 Z";

    #[test]
    fn a_clip_path_shows_whats_inside_it_by_either_rule() {
        let path = kurbo::BezPath::from_svg(STAR).unwrap();
        for even_odd in [false, true] {
            let rule = if even_odd { "evenodd" } else { "nonzero" };
            let props = json!({"clip_path": STAR, "clip_rule": rule, "opacity": 0.8});
            let s = scene(json!([group(props, pair())]));
            check(rule, &s, |x, y| {
                let w = path.winding(kurbo::Point::new(x.into(), y.into()));
                let shows = if even_odd { w % 2 != 0 } else { w != 0 };
                match overlapping(x, y) {
                    Some(c) if shows => over(faded(c, 0.8), WHITE),
                    _ => WHITE,
                }
            });
        }
        // Turned with its group, about its middle.
        let props = json!({"clip_path": STAR, "rotate": 30});
        let s = scene(json!([group(props, pair())]));
        let (sin, cos) = (-30f32).to_radians().sin_cos();
        check("turned", &s, |x, y| {
            let (dx, dy) = (x - W as f32 / 2.0, y - H as f32 / 2.0);
            let (x, y) = (dx * cos - dy * sin + W as f32 / 2.0, dx * sin + dy * cos + H as f32 / 2.0);
            let shows = path.winding(kurbo::Point::new(x.into(), y.into())) != 0;
            overlapping(x, y).filter(|_| shows).unwrap_or(WHITE)
        });
    }

    #[test]
    fn a_mask_shows_as_much_as_its_opaque_or_light() {
        const HALF: [f32; 4] = [10.0, 10.0, 60.0, 100.0];
        const REST: [f32; 4] = [70.0, 10.0, 30.0, 100.0];
        let with = |by: &str, one: &str, two: &str| {
            let mask = json!({"type": "group", "children": [rect(HALF, one), rect(REST, two)]});
            let mut inside = vec![mask];
            inside.extend(pair().as_array().unwrap().iter().cloned());
            scene(json!([group(json!({"mask": by}), Value::Array(inside))]))
        };
        let shown = |x: f32, y: f32, one: f32, two: f32| {
            let m = if inside(HALF, x, y) {
                one
            } else if inside(REST, x, y) {
                two
            } else {
                0.0
            };
            overlapping(x, y).map_or(WHITE, |c| over(faded(c, m), WHITE))
        };
        let part = 128.0 / 255.0;
        check("alpha", &with("alpha", "#00000080", "#ffffff"), |x, y| shown(x, y, part, 1.0));
        // Grey is half light; green counts most.
        let light = with("luminance", "#808080", "#00ff00");
        check("luminance", &light, |x, y| shown(x, y, part, 0.7152));
        let clear = with("luminance", "#ffffff80", "#000000");
        check("luminance and alpha", &clear, |x, y| shown(x, y, part, 0.0));
        // Masked by nothing, nothing shows; with its mask hidden, all of it.
        let mut inside = vec![json!({"type": "group"})];
        inside.extend(pair().as_array().unwrap().iter().cloned());
        let s = scene(json!([group(json!({"mask": "alpha"}), Value::Array(inside.clone()))]));
        check("empty mask", &s, |_, _| WHITE);
        inside[0]["hidden"] = true.into();
        let s = scene(json!([group(json!({"mask": "alpha"}), Value::Array(inside))]));
        check("hidden mask", &s, |x, y| overlapping(x, y).unwrap_or(WHITE));
    }

    /// CSS's blend functions, worked out here again.
    fn mixed(mode: &str, b: Px, s: Px) -> Px {
        let f = |b: f32, s: f32| match mode {
            "multiply" => b * s,
            "screen" => 1.0 - (1.0 - b) * (1.0 - s),
            "overlay" if b <= 0.5 => 2.0 * b * s,
            "overlay" => 1.0 - 2.0 * (1.0 - b) * (1.0 - s),
            "darken" => b.min(s),
            "lighten" => b.max(s),
            _ => unreachable!(),
        };
        [f(b[0], s[0]), f(b[1], s[1]), f(b[2], s[2]), 1.0]
    }

    #[test]
    fn blend_modes_mix_with_whats_under_as_css_has_them() {
        let (under, top) = ("#cc6633", "#4099e0");
        let hex = |s: &str| {
            let v = |i: usize| f32::from(u8::from_str_radix(&s[i..i + 2], 16).unwrap()) / 255.0;
            [v(1), v(3), v(5), 1.0]
        };
        let want = |mode: &str, a: f32, x: f32, y: f32| {
            let b = if inside(A, x, y) { hex(under) } else { WHITE };
            if !inside(B, x, y) {
                return b;
            }
            over(faded(mixed(mode, b, hex(top)), a), b)
        };
        for mode in &Blend::NAMES[1..] {
            for opacity in [1.0, 0.5] {
                let blended = group(json!({"blend": mode, "opacity": opacity}), json!([rect(B, top)]));
                // With what's in the window, and in a canvas in it.
                let s = scene(json!([rect(A, under), blended]));
                check(mode, &s, |x, y| want(mode, opacity, x, y));
                let white = rect([0.0, 0.0, W as f32, H as f32], "#ffffff");
                let canvas = json!({"type": "canvas", "x": 0, "y": 0, "w": W, "h": H,
                    "children": [white, rect(A, under), blended]});
                check(mode, &scene(json!([canvas])), |x, y| want(mode, opacity, x, y));
            }
        }
        // Over nothing in its group, it's as it is: it doesn't see past the group.
        let alone = group(json!({"blend": "multiply"}), json!([rect(B, top)]));
        let s = scene(json!([rect(A, under), group(json!({"opacity": 0.5}), json!([alone]))]));
        check("alone", &s, |x, y| {
            let b = if inside(A, x, y) { hex(under) } else { WHITE };
            if inside(B, x, y) { over(faded(hex(top), 0.5), b) } else { b }
        });
    }

    /// Shapes, text and a picture's worth of kinds, some turned, some overlapping.
    fn busy() -> Value {
        json!([
            {"type": "rect", "x": 12, "y": 8, "w": 70, "h": 40, "color": "#1e3a8a", "radius": 9},
            {"type": "text", "x": 18, "y": 14, "w": 90, "h": 20, "text": "Group text", "color": "#f97316"},
            {"type": "path", "x": 60, "y": 30, "w": 60, "h": 60, "d": "M0 0 C40 0 60 20 50 60 L10 50 Z",
             "fill": "#22c55e", "stroke": "#111827", "stroke_width": 3},
            {"type": "group", "x": 20, "y": 55, "w": 50, "h": 30, "rotate": 20,
             "children": [{"type": "rect", "x": 0, "y": 0, "w": 50, "h": 30, "color": "#dc262680", "radius": 4}]},
            {"type": "rect", "x": 90, "y": 20, "w": 30, "h": 30, "color": "#eab308"},
        ])
    }

    /// The most any channel of any pixel differs by, and how many differ by over 3.
    fn differ(a: &[u8], b: &[u8]) -> (u8, usize) {
        let off = |(x, y): (&u8, &u8)| x.abs_diff(*y);
        let most = a.iter().zip(b).map(off).max().unwrap_or(0);
        (most, a.iter().zip(b).filter(|p| off(*p) > 3).count())
    }

    #[test]
    fn a_groups_texture_is_as_sharp_as_drawing_it_straight_on() {
        // A clip path round everything changes nothing, but goes by a texture.
        let everything = "M-500 -500 H500 V500 H-500 Z";
        for (what, wrap) in [
            ("at a whole place", json!({"type": "group", "x": 3, "y": 4})),
            ("part way across a pixel", json!({"type": "group", "x": 3.4, "y": 4.7})),
            (
                "on a canvas zoomed",
                json!({"type": "canvas", "x": 5, "y": 1, "w": 140, "h": 119,
                "view": {"x": 10.3, "y": 6.2, "zoom": 1.2}}),
            ),
        ] {
            let with = |props: Value| {
                let mut outer = wrap.clone();
                outer["children"] = json!([group(props, busy())]);
                scene(json!([outer]))
            };
            let (plain, grouped) = (with(json!({})), with(json!({"clip_path": everything})));
            assert!(grouped.draw_list().layers.iter().any(|l| l.images.iter().any(|i| i.group.is_some())));
            for scale in [1.0, 1.5] {
                let Some(mut t) = target(false, scale) else { return };
                let (a, b) = (shot(&mut t, &plain, scale, None), shot(&mut t, &grouped, scale, None));
                let (most, over) = differ(&a, &b);
                assert!(most <= 6 && over < 40, "{what} at {scale}: {most} at most, {over} over 3");
            }
        }
    }

    #[test]
    fn a_groups_texture_is_kept_until_whats_in_it_changes() {
        for buffered in [false, true] {
            let Some(mut t) = target(buffered, 1.0) else { return };
            let mut s =
                scene(json!([group(json!({"opacity": 0.5}), pair()), rect([0.0, 100.0, 9.0, 9.0], "#000")]));
            let mut drawn = |s: &Scene| {
                shot(&mut t, s, 1.0, None);
                t.groups()
            };
            let set = |s: &mut Scene, id, props: Value| {
                s.apply(SceneOp::Set { id, props: props.as_object().unwrap().clone() })
            };
            let (bytes, first) = drawn(&s);
            assert_eq!(first, 1, "{buffered}");
            // As big as what's in it, not the window.
            assert!(bytes > 0 && bytes <= 128 * 128 * 4, "{bytes}");
            assert_eq!(drawn(&s).1, 0, "the same again");
            set(&mut s, 6, json!({"color": "#ff00ff"}));
            assert_eq!(drawn(&s).1, 0, "a change outside it");
            set(&mut s, 3, json!({"opacity": 0.2}));
            assert_eq!(drawn(&s).1, 0, "a fade");
            set(&mut s, 1, json!({"x": 7, "y": 3}));
            assert_eq!(drawn(&s).1, 0, "moved with its window");
            set(&mut s, 4, json!({"color": "#00ff00"}));
            assert_eq!(drawn(&s).1, 1, "a change in it");
            set(&mut s, 3, json!({"opacity": 1}));
            assert_eq!(drawn(&s), (0, 0), "no effect, no texture");
        }
    }

    #[test]
    fn whats_drawn_over_a_group_with_effects_stays_over_it() {
        let text =
            json!({"type": "text", "x": 20, "y": 20, "w": 100, "h": 20, "text": "under", "color": "#000"});
        let s = scene(json!([
            text,
            group(json!({"opacity": 0.999}), json!([rect(A, "#ff0000")])),
            rect(B, "#0000ff")
        ]));
        check("order", &s, |x, y| overlapping(x, y).unwrap_or(WHITE));
    }

    #[test]
    fn a_partial_frame_draws_a_changed_group_as_a_whole_one_does() {
        for buffered in [false, true] {
            let Some(mut t) = target(buffered, 1.0) else { return };
            let blended = group(json!({"blend": "multiply"}), json!([rect(B, "#4099e0")]));
            let faded = group(json!({"opacity": 0.5}), json!([rect(A, "#ff0000"), blended]));
            let mut s = scene(json!([faded]));
            let size = (W as f32, H as f32);
            let mut damage = crate::damage::DamageTracker::new(1);
            damage.next_frame(&s.draw_list(), size);
            shot(&mut t, &s, 1.0, None);
            s.apply(SceneOp::Set { id: 4, props: json!({"color": "#00ff00"}).as_object().unwrap().clone() });
            let region = damage.next_frame(&s.draw_list(), size).expect("part of the frame");
            assert!(!region.is_empty());
            let part = shot(&mut t, &s, 1.0, Some(&region));
            let whole = shot(&mut target(buffered, 1.0).unwrap(), &s, 1.0, None);
            assert!(differ(&part, &whole).0 <= 2, "{buffered}: {:?}", differ(&part, &whole));
        }
    }

    #[test]
    fn a_fade_can_be_animated_and_a_bad_effect_is_refused() {
        let ok = |v: Value| check_props(v).is_ok();
        fn check_props(v: Value) -> Result<(), String> {
            super::check(v.as_object().unwrap())
        }
        assert!(ok(json!({"blend": "screen", "mask": "alpha", "clip_path": STAR, "clip_rule": "evenodd"})));
        assert!(ok(json!({"blend": null, "clip_path": null})));
        for (props, why) in [
            (json!({"blend": "dodge"}), "group: blend: \"dodge\" isn't one of normal, multiply"),
            (json!({"mask": true}), "group: mask"),
            (json!({"clip_rule": "odd"}), "group: clip_rule"),
            (json!({"clip_path": "M0 0 Q"}), "group: clip_path: "),
        ] {
            let e = check_props(props).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        assert!(crate::anim::PROPS.contains(&"opacity"));
    }
}
