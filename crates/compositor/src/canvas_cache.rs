//! Keeping a canvas's pixels from frame to frame (#97).
//!
//! A canvas's children draw through its view: panning and zooming change only
//! the view's transform, never the children's items (see [`crate::canvas`]).
//! So rather than draw every child again each frame, the renderer keeps a
//! picture of them: a texture of the children's own coordinates ("item space")
//! at one zoom, `zoom` below, and shows it through the view each frame as an
//! image. A pan frame then costs putting one image on the screen, plus drawing
//! the strips the pan brought into view; a pinch, the same image scaled.
//!
//! What's in the picture stays right by comparing items, not by being told
//! what changed. Each frame the canvas's items (its [`Layer`] parts, marked with
//! [`CanvasPart`] by the scene) are compared with those the picture was drawn
//! from, within the part of item space that's both shown now and in the
//! picture. The scene's culling puts every child that reaches into what's
//! shown in the draw list, so both lists hold every item there, in the same
//! order: they differ only where something really changed (a child set, added
//! or removed, an animation's step, a picture arriving, the theme), and those
//! places are drawn again. Nothing else has to say a child changed.
//!
//! The picture covers what's shown and a margin round it ([`MARGIN`]). Only what
//! has been shown is drawn into it ("valid", below): the draw list holds no
//! children beyond that. A pan draws the strips it brings into view; when the
//! view reaches the picture's edge, what it still needs is copied into a second
//! texture placed round the view, and the two swap.
//!
//! While a pinch is under way ([`CanvasPart::zooming`]), the picture stays at
//! the zoom it was drawn at and is shown scaled, blurred zooming in, until the
//! zoom has gone [`DRIFT`] times either way or the pinch stops (the desktop
//! says so about 150 ms after the last one): then it's drawn again, sharp, at
//! the new zoom.
//!
//! A canvas is drawn as before, with no picture, when its view turns or skews
//! what it shows, when one of its children turns (its part draws through
//! another transform), when it shows a shader node or a surface (whose pixels
//! change with no change to its item), when its window is animating, or when
//! the picture would be bigger than a texture can be.

use std::collections::HashMap;
use std::ops::Range;

use protocol::NodeId;

use crate::render::{Alias, FrameStats, Renderer, Target};
use crate::scene::{DrawList, ImageItem, Layer, Rect, Rgba};
use crate::transform::Affine;

/// The picture reaches this far past what's shown on every side, in physical
/// pixels, so a pan draws strips for a while before the picture has to move.
const MARGIN: f32 = 256.0;
/// Pictures are made in steps of this many pixels a side, so a canvas that
/// grows a little keeps its textures (making one can stall a Pi 4 for 30 to
/// 200 ms).
const STEP: u32 = 256;
/// While zooming, the picture is shown scaled until the zoom is this many times
/// bigger or smaller than it was drawn at.
const DRIFT: f32 = 2.0;
/// Room left round a drawn change, physical pixels: the shaders' anti-aliasing
/// pad and rounding to whole pixels.
const PAD: f32 = 2.0;
/// A picture not shown for this many frames is let go.
const FORGET: u32 = 120;
/// A picture holding nothing yet.
const EMPTY: Rect = Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };

/// The pictures of the canvases drawn last frame, by canvas node.
pub(crate) struct CanvasCaches {
    caches: HashMap<NodeId, Cache>,
    /// Where a change is drawn before it's copied into a picture: a pass loads
    /// and stores its whole target, so a strip drawn into the picture in place
    /// would cost the whole picture (0.6 ms a MB on a Pi 4).
    scratch: Option<Scratch>,
}

struct Scratch {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

/// A texture holding a picture, and the bind group the image pipeline samples
/// it through.
struct Picture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

struct Cache {
    /// The picture shown, and the one it moves into when the view reaches its
    /// edge (made the first time it does).
    front: Picture,
    back: Option<Picture>,
    /// Both textures' size, physical pixels.
    capacity: (u32, u32),
    /// The display scale and the canvas's zoom it was drawn at.
    scale: f32,
    zoom: f32,
    /// The point of item space at the texture's top left corner.
    origin: (f32, f32),
    /// The part of item space the picture holds, drawn from `layers`.
    valid: Rect,
    /// The canvas's parts as last drawn into it, in item space, with clips that
    /// were the canvas's own made [`Rect::INFINITE`] (see [`normalized`]).
    layers: Vec<Layer>,
    /// The opaque colour it's filled with under the children: what's drawn
    /// under the whole canvas (see [`under`]). Then it hides what's under it,
    /// which isn't drawn. `None`: transparent, drawn over what's under it.
    fill: Option<Rgba>,
    /// Frames drawn since it was last shown: one not shown for [`FORGET`] is let
    /// go. Kept meanwhile (its window animating, say), so it isn't made again:
    /// what it holds is compared with what's drawn when it shows again, like
    /// every frame.
    unseen: u32,
}

impl Cache {
    /// Item-space length of one texel.
    fn texel(&self) -> f32 {
        1.0 / (self.scale * self.zoom)
    }

    /// The part of item space the texture covers.
    fn extent(&self) -> Rect {
        let t = self.texel();
        Rect {
            x: self.origin.0,
            y: self.origin.1,
            w: self.capacity.0 as f32 * t,
            h: self.capacity.1 as f32 * t,
        }
    }

    /// `r` (item space) in texels, rounded out, padded by `pad`, and kept to the
    /// texture: [x, y, w, h].
    fn texels(&self, r: Rect, pad: f32) -> Option<[u32; 4]> {
        let k = self.scale * self.zoom;
        let x0 = ((r.x - self.origin.0) * k - pad).floor().max(0.0);
        let y0 = ((r.y - self.origin.1) * k - pad).floor().max(0.0);
        let x1 = ((r.x + r.w - self.origin.0) * k + pad).ceil().min(self.capacity.0 as f32);
        let y1 = ((r.y + r.h - self.origin.1) * k + pad).ceil().min(self.capacity.1 as f32);
        (x1 > x0 && y1 > y0).then_some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
    }

    /// From item space to the texture's logical pixels: what the canvas's parts
    /// are drawn through to draw into it.
    fn to_texture(&self) -> Affine {
        Affine::translate(-self.origin.0, -self.origin.1).then(&Affine::scale(self.zoom, self.zoom))
    }
}

impl CanvasCaches {
    pub(crate) fn new() -> CanvasCaches {
        CanvasCaches { caches: HashMap::new(), scratch: None }
    }

    /// No pictures are kept.
    pub(crate) fn is_empty(&self) -> bool {
        self.caches.is_empty()
    }

    /// The memory the pictures take, in bytes.
    pub(crate) fn bytes(&self) -> u64 {
        let px = |c: &Cache| u64::from(c.capacity.0) * u64::from(c.capacity.1) * 4;
        self.caches.values().map(|c| px(c) * if c.back.is_some() { 2 } else { 1 }).sum::<u64>()
            + self.scratch.as_ref().map_or(0, |s| u64::from(s.size.0) * u64::from(s.size.1) * 4)
    }

    /// `list` with each canvas whose pixels can be kept shown from its picture,
    /// brought up to date first: its parts replaced by one image of the
    /// picture. `None` when no canvas in it can be: draw `list` as it is.
    /// What drawing into pictures cost is added to `stats`.
    pub(crate) fn substitute(
        &mut self,
        r: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        list: &DrawList,
        scale: f32,
        stats: &mut FrameStats,
    ) -> Option<DrawList> {
        for c in self.caches.values_mut() {
            c.unseen += 1;
        }
        let runs = runs(list);
        let mut out = None::<DrawList>;
        let mut next = 0;
        for (node, range) in runs {
            let group = &list.layers[range.clone()];
            let under =
                group[0].canvas.and_then(|part| under(&list.layers[..range.start], part.shown, scale));
            let fill = under.map(|(colour, _)| colour);
            let Some(mut image) = self.update(r, device, queue, node, group, scale, fill, stats) else {
                continue;
            };
            let out = out.get_or_insert_with(|| DrawList {
                layers: Vec::with_capacity(list.layers.len()),
                particles: list.particles,
                backdrop_damage: list.backdrop_damage.clone(),
            });
            out.layers.extend_from_slice(&list.layers[next..range.start]);
            // Filled, the picture is shown only where what's under it is that
            // fill; round that (a window's border and corners) the canvas's items
            // are drawn as before, clipped to the strips.
            let mut ring = Vec::new();
            if let (Some((_, inner)), Some(view)) = (under, group[0].transform) {
                for strip in subtract(image.clip, inner) {
                    ring.extend(clipped(group, strip, &view));
                }
                image.clip = inner;
            }
            out.layers.push(Layer { key: group[0].key, images: vec![image], ..Layer::default() });
            out.layers.extend(ring);
            next = range.end;
        }
        self.caches.retain(|_, c| c.unseen < FORGET);
        if self.caches.is_empty() {
            self.scratch = None;
        }
        let mut out = out?;
        out.layers.extend_from_slice(&list.layers[next..]);
        Some(out)
    }

    /// Bring canvas `node`'s picture up to date with `group`, its parts this
    /// frame, and give the image that shows it. `None` if it can't be kept.
    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        r: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        node: NodeId,
        group: &[Layer],
        scale: f32,
        fill: Option<Rgba>,
        stats: &mut FrameStats,
    ) -> Option<ImageItem> {
        let part = group[0].canvas?;
        let view = group[0].transform?;
        let zoom = view.a;
        let shown = part.clip;
        let finite = |v: f32| v.is_finite() && v.abs() < 1e6;
        if shown.is_empty() || ![shown.x, shown.y, shown.w, shown.h, zoom].into_iter().all(finite) {
            self.caches.remove(&node);
            return None;
        }
        let limit = device.limits().max_texture_dimension_2d;
        // What's shown at `zoom`, in texels.
        let fits = |c: &Cache| {
            let k = c.scale * c.zoom;
            shown.w * k + 2.0 <= c.capacity.0 as f32 && shown.h * k + 2.0 <= c.capacity.1 as f32
        };
        let keep = self.caches.get(&node).is_some_and(|c| {
            let ratio = zoom / c.zoom;
            c.scale == scale
                && c.fill == fill
                && (same(zoom, c.zoom) || (part.zooming && (1.0 / DRIFT..=DRIFT).contains(&ratio)))
                && fits(c)
        });
        if !keep {
            let need = |len: f32| {
                let px = (len * zoom * scale + 2.0 * MARGIN).ceil() as u32;
                px.div_ceil(STEP) * STEP
            };
            let capacity = (need(shown.w).min(limit), need(shown.h).min(limit));
            if (shown.w * zoom * scale + 2.0) as u32 > capacity.0
                || (shown.h * zoom * scale + 2.0) as u32 > capacity.1
            {
                // Bigger than a texture can be.
                self.caches.remove(&node);
                return None;
            }
            // The old textures if they're big enough: making one can stall.
            let old = self
                .caches
                .remove(&node)
                .filter(|c| c.capacity.0 >= capacity.0 && c.capacity.1 >= capacity.1);
            let (front, back, capacity) = match old {
                Some(c) => (c.front, c.back, c.capacity),
                None => (picture(r, device, capacity), None, capacity),
            };
            // Placed so what's shown starts on a whole physical pixel, a margin
            // in: then its texels and the screen's pixels line up.
            let corner = |at: f32, xlate: f32| {
                let px = ((at * zoom + xlate) * scale - MARGIN).floor();
                (px / scale - xlate) / zoom
            };
            let origin = (corner(shown.x, view.e), corner(shown.y, view.f));
            self.caches.insert(
                node,
                Cache {
                    front,
                    back,
                    capacity,
                    scale,
                    zoom,
                    origin,
                    valid: EMPTY,
                    layers: Vec::new(),
                    fill,
                    unseen: 0,
                },
            );
        }
        let now: Vec<Layer> = group.iter().map(|l| normalized(l, shown)).collect();
        let c = self.caches.get_mut(&node).expect("kept or made");
        c.unseen = 0;
        if !contains(&c.extent(), &shown) {
            recenter(c, r, device, queue, shown);
        }
        // What to draw: what's shown that the picture doesn't hold, and where
        // what it holds changed.
        let mut rects = Vec::new();
        let kept = shown.intersect(&c.valid);
        if kept.is_empty() {
            rects.push(shown);
        } else {
            rects.extend(subtract(shown, kept));
            let mut changed = Vec::new();
            crate::damage::order_diff(&c.layers, &now, kept, &mut changed);
            changed = changed.into_iter().map(|r| r.intersect(&kept)).filter(|r| !r.is_empty()).collect();
            rects.extend(merged(changed));
        }
        let drawn = self.draw(r, device, queue, node, &now, &rects, scale);
        add(stats, &drawn);
        let c = self.caches.get_mut(&node).expect("kept or made");
        (c.valid, c.layers) = (shown, now);
        // The texture's corner on screen: on a whole pixel when shown unscaled,
        // so each texel is one pixel (a pan by part of a pixel shows it up to
        // half a pixel off rather than blurred).
        let extent = c.extent();
        let (x, y) = view.apply(extent.x, extent.y);
        let k = zoom / c.zoom;
        let (x, y) = if same(zoom, c.zoom) {
            ((x * scale).round() / scale, (y * scale).round() / scale)
        } else {
            (x, y)
        };
        let rect = Rect { x, y, w: c.capacity.0 as f32 / scale * k, h: c.capacity.1 as f32 / scale * k };
        let blob = format!("canvas {node}");
        let exact = same(zoom, c.zoom);
        r.put_picture(&blob, c.front.bind_group.clone(), c.capacity, c.fill.is_some(), exact);
        Some(ImageItem {
            node,
            blob,
            pixels: None,
            shared: None,
            rect,
            clip: part.shown,
            radius: 0.0,
            uv: Rect::UNIT,
            shader: None,
        })
    }

    /// Draw `layers` (item space) into canvas `node`'s picture within `rects`
    /// (item space). An empty picture is drawn whole.
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        r: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        node: NodeId,
        layers: &[Layer],
        rects: &[Rect],
        scale: f32,
    ) -> FrameStats {
        let mut stats = FrameStats::default();
        if rects.is_empty() {
            return stats;
        }
        let c = self.caches.get_mut(&node).expect("kept or made");
        let through = c.to_texture();
        let whole = c.valid.is_empty();
        // Only the items that reach a rect are drawn into it.
        let pad = PAD * c.texel();
        let only = |area: Option<Rect>| DrawList {
            layers: layers
                .iter()
                .map(|l| {
                    let l = area.map_or_else(|| l.clone(), |a| crate::damage::within(l, a.expand(pad)));
                    Layer { transform: Some(through), ..l }
                })
                .collect(),
            ..DrawList::default()
        };
        if whole {
            let list = only(None);
            let mut encoder = device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas picture") });
            stats = r.draw(
                device,
                queue,
                &mut encoder,
                &c.front.view,
                c.capacity,
                scale,
                &list,
                c.fill.unwrap_or(Rgba::TRANSPARENT),
                None,
                false,
            );
            queue.submit(Some(encoder.finish()));
            return stats;
        }
        let boxes: Vec<(Rect, [u32; 4])> =
            rects.iter().filter_map(|r| Some((*r, c.texels(*r, PAD)?))).collect();
        for (area, b @ [x, y, w, h]) in boxes {
            let list = only(Some(area));
            let c = &self.caches[&node];
            let scratch = scratch_for(&mut self.scratch, r, device, (w, h));
            let alias = [Alias { rect: b, view: &scratch.view }];
            let mut encoder = device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas strip") });
            r.prepare_alias_globals(device, queue, c.capacity, &alias);
            let drawn = r.draw_to(
                device,
                queue,
                &mut encoder,
                Target::Aliases(&alias),
                c.capacity,
                scale,
                &list,
                c.fill.unwrap_or(Rgba::TRANSPARENT),
                None,
                false,
            );
            add(&mut stats, &drawn);
            encoder.copy_texture_to_texture(
                scratch.texture.as_image_copy(),
                wgpu::TexelCopyTextureInfo {
                    texture: &c.front.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            // Submitted now: the renderer fills its buffers through the queue, so
            // the next strip's draw would overwrite this one's.
            queue.submit(Some(encoder.finish()));
        }
        stats
    }
}

/// The view reached the edge of `c`'s texture: place the other texture round
/// `shown` (on the same grid of texels, so nothing moves by part of one), copy
/// what the picture holds there into it, and swap.
fn recenter(c: &mut Cache, r: &Renderer, device: &wgpu::Device, queue: &wgpu::Queue, shown: Rect) {
    let t = c.texel();
    let extent = c.extent();
    let want = (shown.x + shown.w / 2.0 - extent.w / 2.0, shown.y + shown.h / 2.0 - extent.h / 2.0);
    let (nx, ny) = (((want.0 - c.origin.0) / t).round(), ((want.1 - c.origin.1) / t).round());
    let origin = (c.origin.0 + nx * t, c.origin.1 + ny * t);
    let back = c.back.take().unwrap_or_else(|| picture(r, device, c.capacity));
    let moved = Rect { x: origin.0, y: origin.1, ..extent };
    // Texels wholly in what the picture holds, in the old texture.
    let keep = c.valid.intersect(&moved);
    let k = 1.0 / t;
    let x0 = ((keep.x - c.origin.0) * k).ceil();
    let y0 = ((keep.y - c.origin.1) * k).ceil();
    let x1 = ((keep.x + keep.w - c.origin.0) * k).floor();
    let y1 = ((keep.y + keep.h - c.origin.1) * k).floor();
    let mut valid = EMPTY;
    if !keep.is_empty() && x1 > x0 && y1 > y0 {
        let mut encoder = device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas picture moves") });
        // Cleared first: the parts not copied are drawn before they're shown.
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("canvas picture clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &back.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color(c.fill)),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let (sx, sy) = (x0 as u32, y0 as u32);
        let (dx, dy) = ((x0 - nx) as u32, (y0 - ny) as u32);
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &c.front.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: sx, y: sy, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &back.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: dx, y: dy, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit(Some(encoder.finish()));
        valid = Rect { x: c.origin.0 + x0 * t, y: c.origin.1 + y0 * t, w: (x1 - x0) * t, h: (y1 - y0) * t };
    }
    let front = std::mem::replace(&mut c.front, back);
    c.back = Some(front);
    c.origin = origin;
    c.valid = valid;
}

/// The runs of layers that draw a canvas's children, by canvas, for each canvas
/// whose pixels can be kept: its parts in one run, all through one view that
/// only moves and scales, with nothing in them whose pixels change by
/// themselves.
fn runs(list: &DrawList) -> Vec<(NodeId, Range<usize>)> {
    let mut runs: Vec<(NodeId, Range<usize>)> = Vec::new();
    let mut i = 0;
    while i < list.layers.len() {
        let Some(part) = list.layers[i].canvas else {
            i += 1;
            continue;
        };
        let start = i;
        while i < list.layers.len() && list.layers[i].canvas.map(|c| c.node) == Some(part.node) {
            i += 1;
        }
        runs.push((part.node, start..i));
    }
    let mut seen: HashMap<NodeId, usize> = HashMap::new();
    runs.iter().for_each(|(n, _)| *seen.entry(*n).or_default() += 1);
    runs.retain(|(n, range)| seen[n] == 1 && keepable(&list.layers[range.clone()]));
    runs
}

/// A canvas's parts can be shown from a picture.
fn keepable(group: &[Layer]) -> bool {
    let Some(first) = group.first() else { return false };
    let (Some(view), Some(part)) = (first.transform, first.canvas) else { return false };
    let upright = view.b == 0.0 && view.c == 0.0 && view.a > 0.0 && same(view.a, view.d);
    upright
        && group.iter().all(|l: &Layer| {
            l.transform == Some(view)
                && l.canvas == Some(part)
                && l.effect.is_none()
                && l.images.iter().all(|i| i.shader.is_none() && i.shared.is_none())
        })
}

/// `layer`'s items as a picture keeps them: without its transform, and with
/// clips that were the canvas's own (`shown`, which changes as the view moves)
/// clipping nothing, so an item that only came further into view compares the
/// same. The picture's own edges clip them instead.
fn normalized(layer: &Layer, shown: Rect) -> Layer {
    let mut out = Layer { key: layer.key, transform: None, canvas: None, effect: None, ..layer.clone() };
    let open = |clip: &mut Rect| {
        if *clip == shown {
            *clip = Rect::INFINITE;
        }
    };
    out.quads.iter_mut().for_each(|q| open(&mut q.clip));
    out.texts.iter_mut().for_each(|t| open(&mut t.clip));
    out.images.iter_mut().for_each(|i| open(&mut i.clip));
    out.paths.iter_mut().for_each(|p| open(&mut p.clip));
    out
}

/// At most this many rectangles are drawn again for changes: each costs a pass
/// and a copy.
const MAX_CHANGED: usize = 8;

/// `rects` with those that overlap made one, and then the pair whose union adds
/// least made one until [`MAX_CHANGED`] are left.
fn merged(mut rects: Vec<Rect>) -> Vec<Rect> {
    loop {
        let overlap = (0..rects.len())
            .flat_map(|i| (i + 1..rects.len()).map(move |j| (i, j)))
            .find(|&(i, j)| !rects[i].intersect(&rects[j]).is_empty());
        let pick = overlap.or_else(|| {
            (rects.len() > MAX_CHANGED).then(|| {
                let cost = |(i, j): (usize, usize)| {
                    rects[i].union(&rects[j]).area() - rects[i].area() - rects[j].area()
                };
                (0..rects.len())
                    .flat_map(|i| (i + 1..rects.len()).map(move |j| (i, j)))
                    .min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
                    .expect("more than one")
            })
        });
        let Some((i, j)) = pick else { return rects };
        let gone = rects.swap_remove(j);
        rects[i] = rects[i].union(&gone);
    }
}

/// What's drawn under a canvas showing `shown` (logical px on screen) by
/// `layers`, those drawn before it: the colour of the frontmost item there, if
/// it's a plain opaque quad, and the part of `shown` it fills (inside its
/// border and rounded corners). `None` when anything else is frontmost (an item
/// of another kind, a turned layer, an effect) or it fills none of it.
fn under(layers: &[Layer], shown: Rect, scale: f32) -> Option<(Rgba, Rect)> {
    let reaches = |r: Rect| !r.intersect(&shown).is_empty();
    for l in layers.iter().rev() {
        let bounds = |r: Rect| l.transform.map_or(r, |t| t.bounds(r));
        let any = l.texts.iter().any(|t| reaches(bounds(crate::damage::text_bounds(t))))
            || l.paths.iter().any(|p| reaches(bounds(crate::damage::path_bounds(p))))
            || l.images.iter().any(|i| reaches(bounds(crate::damage::image_bounds(i))));
        // Quads where they paint: on whole pixels (as windows' are), a quad
        // just outside `shown` doesn't touch it.
        let paints = |q: &crate::scene::QuadItem| {
            let o = bounds(q.rect.intersect(&q.clip)).intersect(&shown);
            !o.is_empty() && o.w * o.h > 0.0
        };
        let Some(q) = l.quads.iter().rev().find(|q| paints(q)) else {
            if any || (l.effect.is_some() && layers_reach(l, shown)) {
                return None;
            }
            continue;
        };
        if any || l.effect.is_some() || l.transform.is_some() {
            return None;
        }
        let inner = filled(q, scale)?.intersect(&shown);
        let some = !inner.is_empty() && inner.w * scale >= 1.0 && inner.h * scale >= 1.0;
        return some.then_some((q.color, inner));
    }
    None
}

/// Some item of `l` reaches into `area`.
fn layers_reach(l: &Layer, area: Rect) -> bool {
    crate::damage::within(l, area).items() > 0
}

/// Where quad `q` paints its fill colour, opaque, on whole pixels: inside its
/// border and clear of its rounded corners. `None` if its fill isn't one
/// opaque colour.
fn filled(q: &crate::scene::QuadItem, scale: f32) -> Option<Rect> {
    let plain = q.gradient.is_none() && q.blur == 0.0 && q.inset.is_none() && q.color.0[3] == 255;
    if !plain {
        return None;
    }
    // A pixel more on each side for anti-aliasing, then whole pixels.
    let px = 1.0 / scale;
    let edge = q.radius.max(q.border_width).max(0.0) + px;
    let r = q.rect.intersect(&q.clip);
    let (x0, y0) = (((r.x + edge) * scale).ceil() / scale, ((r.y + edge) * scale).ceil() / scale);
    let (x1, y1) =
        (((r.x + r.w - edge) * scale).floor() / scale, ((r.y + r.h - edge) * scale).floor() / scale);
    (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// `group`, a canvas's parts, drawn only within `strip` (logical px on screen):
/// its items there, clipped to it.
fn clipped(group: &[Layer], strip: Rect, view: &Affine) -> Vec<Layer> {
    let Some(back) = view.inverse() else { return Vec::new() };
    let area = back.bounds(strip);
    group
        .iter()
        .map(|l| {
            let mut l = crate::damage::within(l, area.expand(1.0));
            l.quads.iter_mut().for_each(|q| q.clip = q.clip.intersect(&area));
            l.texts.iter_mut().for_each(|t| t.clip = t.clip.intersect(&area));
            l.images.iter_mut().for_each(|i| i.clip = i.clip.intersect(&area));
            l.paths.iter_mut().for_each(|p| p.clip = p.clip.intersect(&area));
            l.canvas = None;
            l
        })
        .filter(|l| l.items() > 0)
        .collect()
}

fn clear_color(fill: Option<Rgba>) -> wgpu::Color {
    let [r, g, b, a] = fill.unwrap_or(Rgba::TRANSPARENT).to_linear().map(f64::from);
    wgpu::Color { r, g, b, a }
}

/// `outer` holds `inner`.
fn contains(outer: &Rect, inner: &Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.w <= outer.x + outer.w
        && inner.y + inner.h <= outer.y + outer.h
}

/// What of `r` is outside `hole` (which it holds): up to four rectangles.
fn subtract(r: Rect, hole: Rect) -> Vec<Rect> {
    let mut out = Vec::new();
    let (r1, b1) = (r.x + r.w, r.y + r.h);
    let (h1, hb) = (hole.x + hole.w, hole.y + hole.h);
    if hole.y > r.y {
        out.push(Rect { x: r.x, y: r.y, w: r.w, h: hole.y - r.y });
    }
    if hb < b1 {
        out.push(Rect { x: r.x, y: hb, w: r.w, h: b1 - hb });
    }
    if hole.x > r.x {
        out.push(Rect { x: r.x, y: hole.y, w: hole.x - r.x, h: hole.h });
    }
    if h1 < r1 {
        out.push(Rect { x: h1, y: hole.y, w: r1 - h1, h: hole.h });
    }
    out.retain(|r| !r.is_empty());
    out
}

/// Two zooms the same, give or take rounding.
fn same(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs())
}

fn add(stats: &mut FrameStats, drawn: &FrameStats) {
    stats.quads += drawn.quads;
    stats.texts += drawn.texts;
    stats.shaded += drawn.shaded;
    stats.add_pipes(drawn);
}

/// A texture for a picture, `capacity` physical pixels, of the target's format.
fn picture(r: &Renderer, device: &wgpu::Device, capacity: (u32, u32)) -> Picture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("canvas picture"),
        size: wgpu::Extent3d { width: capacity.0, height: capacity.1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: r.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = r.image_bind_group("canvas picture", &view, device);
    Picture { texture, view, bind_group }
}

/// The scratch texture, at least `size`, grown in steps.
fn scratch_for<'a>(
    slot: &'a mut Option<Scratch>,
    r: &Renderer,
    device: &wgpu::Device,
    size: (u32, u32),
) -> &'a Scratch {
    let fits = slot.as_ref().is_some_and(|s| s.size.0 >= size.0 && s.size.1 >= size.1);
    if !fits {
        let have = slot.as_ref().map_or((0, 0), |s| s.size);
        let grow = |n: u32, had: u32| n.max(had).div_ceil(STEP) * STEP;
        let size = (grow(size.0, have.0), grow(size.1, have.1));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas scratch"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: r.format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        *slot = Some(Scratch { texture, view, size });
    }
    slot.as_ref().expect("made")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(rect: Rect, colour: Rgba) -> crate::scene::QuadItem {
        crate::scene::QuadItem {
            rect,
            color: colour,
            border_color: Rgba([85, 85, 85, 255]),
            border_width: 1.0,
            radius: 3.0,
            clip: Rect::INFINITE,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
        }
    }

    /// What's under a canvas is the frontmost thing there: its fill, inside its
    /// border and corners, if it's a plain opaque quad, else nothing.
    #[test]
    fn under_a_canvas_is_the_fill_of_the_quad_in_front_there() {
        let white = Rgba([255, 255, 255, 255]);
        let body = Rect { x: 60.0, y: 60.0, w: 400.0, h: 328.0 };
        let shown = Rect { x: 60.0, y: 88.0, w: 400.0, h: 300.0 };
        let layers = [Layer { quads: vec![quad(body, white)], ..Layer::default() }];
        let (colour, inner) = under(&layers, shown, 1.0).expect("the body");
        assert_eq!(colour, white);
        // Clear of the 1 px border and 3 px corners, and a pixel more.
        assert_eq!(inner, Rect { x: 64.0, y: 88.0, w: 392.0, h: 296.0 });
        // Translucent, or with a turned layer in front, nothing.
        let glass = [Layer { quads: vec![quad(body, Rgba([255, 255, 255, 200]))], ..Layer::default() }];
        assert_eq!(under(&glass, shown, 1.0), None);
        let turned = Layer {
            quads: vec![quad(Rect { x: 100.0, y: 100.0, w: 50.0, h: 50.0 }, white)],
            transform: Some(Affine::rotate(0.3)),
            ..Layer::default()
        };
        assert_eq!(under(&[layers[0].clone(), turned], shown, 1.0), None);
    }

    #[test]
    fn subtracting_a_hole_leaves_the_strips_round_it() {
        let r = Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let hole = Rect { x: 10.0, y: 0.0, w: 90.0, h: 40.0 };
        let strips = subtract(r, hole);
        let area: f32 = strips.iter().map(Rect::area).sum();
        assert_eq!(area, r.area() - hole.area());
        assert!(strips.iter().all(|s| s.intersect(&hole).is_empty()));
        assert!(subtract(r, r).is_empty());
    }
}
