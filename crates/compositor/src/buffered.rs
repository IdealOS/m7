//! The buffered compositor: each layer of the draw list (a window, the top bar, a
//! menu: see [`crate::scene::Layer`]) is drawn into a buffer of its own, kept from
//! frame to frame, and the frame is put together from the buffers.
//!
//! A layer is kept in its buffer's own coordinates, moved by minus where the buffer's
//! top left goes on screen. So a window that only moved is the same layer there, and
//! its buffer is shown somewhere else without drawing anything again: dragging a
//! window costs putting the frame together, not drawing every window under it. A
//! layer that changed redraws only what changed in its buffer (as region damage does
//! on screen, [`crate::damage`]), and what's on screen is put together again only
//! where the frame's damage says.
//!
//! The buffers are textures of the target's format, drawn into by the same
//! [`Renderer`] that draws straight onto the screen, starting from transparent. Its
//! pipelines blend with `ALPHA_BLENDING`, whose alpha is `One, OneMinusSrcAlpha`, so
//! over transparent the buffer ends up holding premultiplied colour, and putting it
//! onto the frame with `PREMULTIPLIED_ALPHA_BLENDING` gives what drawing the layer
//! there would (the "over" operator is associative). Only rounding differs: the
//! buffer stores each see-through pixel in 8 bits before it's blended again, so a
//! translucent layer (the top bar) and soft edges come out up to two levels off,
//! too little to see. Opaque pixels come out exact. Buffers of 16-bit floats would
//! fix it, at twice the memory and a second set of pipelines.
//!
//! The first layer's background (the desktop's flat colour or gradient) isn't
//! buffered: it's drawn straight onto the frame as without buffers, where a clear
//! costs nothing on a tiled GPU.
//!
//! A layer with an [`Effect`] (a window animating) is put onto the frame faded and
//! moved as its effect says: the whole window at once, so its overlapping parts
//! never show through each other. A warped one (the genie effect) is drawn as a
//! grid of quads, bent in the vertex shader (see [`crate::winanim::genie`]). Without buffers ([`Renderer`] drawing straight
//! onto the frame), the frame is put together here as well while any layer has an
//! effect, with only those layers buffered (temporary textures, freed when the
//! effects end) and every other layer drawn straight on.
//!
//! The cost is memory: a buffer per layer, the size of what the layer covers on
//! screen, rounded up to [`STEP`] pixels a side (about 8 MB for a 1080p-sized window),
//! and putting the frame together reads every buffer under the damage.

use crate::gpu_work;
use std::collections::{HashMap, HashSet};

use bytemuck::{Pod, Zeroable};
use protocol::NodeId;

use crate::night::Matrix;
use crate::render::{Alias, FrameStats, Renderer, Target, layer_bounds, scissor};
use crate::scene::{DrawList, Effect, Gradient, ImageItem, Layer, PathItem, QuadItem, Rect, Rgba, TextItem};

/// Buffers are made in steps of this many physical pixels a side, so a layer that
/// grows a little (a window being resized) keeps its buffer.
const STEP: u32 = 128;
/// Positions closer than this (logical pixels) are the same place: a window moved by
/// whole pixels comes out a rounding error away from its buffer's copy.
const NEAR: f32 = 1e-3;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    /// Where on the frame, physical pixels.
    rect: [f32; 4],
    /// Which part of the buffer, 0 to 1.
    uv: [f32; 4],
    /// Opacity; for a warp, how far along it is; the rest unused.
    params: [f32; 4],
    /// For a warp, the window's frame and the entry it pours into, physical
    /// pixels; unused otherwise.
    frame: [f32; 4],
    into: [f32; 4],
}

/// A layer from frame to frame: its key, and how many layers before it had the same
/// key (the inspector's overlay can repeat one).
type LayerId = ((NodeId, u32), usize);

struct Buffer {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    /// The same, sampling linearly, for drawing it scaled.
    smooth_group: wgpu::BindGroup,
    /// The texture's size, physical pixels.
    capacity: (u32, u32),
    /// The display scale it was drawn at.
    scale: f32,
    /// Where its top left goes on screen, and how much of it the layer covers there,
    /// physical pixels.
    origin: (u32, u32),
    size: (u32, u32),
    /// The layer as drawn into it, in its coordinates: moved by minus `origin`.
    layer: Layer,
}

impl Buffer {
    /// Four bytes a pixel of the texture.
    fn bytes(&self) -> u64 {
        u64::from(self.capacity.0) * u64::from(self.capacity.1) * 4
    }
}

/// The layers' buffers, and how the frame is put together from them.
pub(crate) struct LayerBuffers {
    pipes: Pipes,
    /// The same four, through the screen's colour matrix: made for the first frame
    /// that has one.
    tinted: Option<Tinted>,
    /// Nearest, for buffers shown pixel for pixel: the cheapest sampling, which the
    /// Pi's GPU feels in every frame.
    sampler: wgpu::Sampler,
    /// Linear, for buffers drawn scaled (a window animating).
    smooth: wgpu::Sampler,
    instances: wgpu::Buffer,
    capacity: usize,
    buffers: HashMap<LayerId, Buffer>,
    /// Where a small change to a buffer is drawn before it's copied in: one for
    /// every buffer, grown as needed (each layer's update is submitted before the
    /// next one's is recorded, so they queue up behind each other).
    scratch: Option<Scratch>,
}

/// The composite's pipelines, however they colour what they copy.
struct Pipes {
    /// Copies a buffer over what's beneath, blending.
    blended: wgpu::RenderPipeline,
    /// Copies a buffer's opaque middle over what's beneath without reading it.
    opaque: wgpu::RenderPipeline,
    /// Copies a buffer drawn scaled, blending.
    scaled: wgpu::RenderPipeline,
    /// Draws a buffer bent by the genie effect, as a grid, blending.
    genie: wgpu::RenderPipeline,
}

/// What draws layers through a colour matrix (see [`crate::night`]).
struct Tinted {
    pipes: Pipes,
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// The matrix in `uniform`.
    matrix: Option<Matrix>,
}

/// A texture a change is drawn into, then copied into a layer's buffer.
struct Scratch {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

/// A change to a buffer is drawn through the scratch texture when its bounding box
/// is at most this share of the buffer shown; a bigger one is drawn in place.
const SCRATCH_SHARE: u64 = 2;
/// The scratch texture grows in steps of this many pixels a side, so it isn't made
/// again for every slightly bigger change (making a texture can stall for 30 to 60
/// ms on a Pi 4).
const SCRATCH_STEP: u32 = 256;

/// A layer as the frame shows it, in stacking order.
enum Shown {
    /// From its buffer, with its effect.
    Buffer(LayerId, Option<Effect>),
    /// Drawn straight onto the frame (see [`crate::render::Buffering::direct`]): one
    /// or more layers in a row.
    Direct(Vec<Layer>),
}

/// What a layer's buffer needs this frame.
enum Plan {
    /// Nothing drawn: it holds the layer already. With the layer, when it changed
    /// only where the buffer isn't shown.
    Keep(Option<Layer>),
    /// These rectangles (logical, in the buffer) drawn again; with the changed layer.
    Part(Option<Layer>, Vec<Rect>),
    /// All of it, in a buffer that may need making.
    Full,
}

impl Pipes {
    /// `tint` is the matrix's bind group layout, for the tinted ones.
    fn new(device: &wgpu::Device, r: &Renderer, tint: Option<&wgpu::BindGroupLayout>) -> Pipes {
        let shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("composite"),
                source: wgpu::ShaderSource::Wgsl(include_str!("composite.wgsl").into()),
            },
        );
        let groups = [Some(r.globals_layout()), Some(r.sampler_layout()), tint];
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("composite"),
            bind_group_layouts: &groups[..if tint.is_some() { 3 } else { 2 }],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4
        ];
        let pipeline = |label, blend, (vs, fs): (&str, &str), topology| {
            gpu_work::pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some(vs),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<Instance>() as u64,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes: &attributes,
                        })],
                    },
                    primitive: wgpu::PrimitiveState { topology, ..Default::default() },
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
        let (main, smooth) =
            if tint.is_some() { ("fs_main_tinted", "fs_scaled_tinted") } else { ("fs_main", "fs_scaled") };
        let plain = ("vs_main", main);
        let blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let strip = wgpu::PrimitiveTopology::TriangleStrip;
        let blended = pipeline("composite", blend, plain, strip);
        let scaled = pipeline("composite scaled", blend, ("vs_scaled", smooth), strip);
        let list = wgpu::PrimitiveTopology::TriangleList;
        let genie = pipeline("composite genie", blend, ("vs_genie", smooth), list);
        // Where the buffer is opaque, blending gives the buffer's pixel exactly
        // (alpha 1 keeps none of what's beneath), so replacing gives the same.
        let opaque = pipeline("composite opaque", None, plain, strip);
        Pipes { blended, opaque, scaled, genie }
    }
}

impl LayerBuffers {
    pub(crate) fn new(device: &wgpu::Device, r: &Renderer) -> LayerBuffers {
        let pipes = Pipes::new(device, r, None);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("composite"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let smooth = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("composite scaled"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let capacity = 16;
        LayerBuffers {
            pipes,
            tinted: None,
            sampler,
            smooth,
            instances: instance_buffer(device, capacity),
            capacity,
            buffers: HashMap::new(),
            scratch: None,
        }
    }

    /// Get ready to copy layers through `matrix`.
    fn prepare_tint(&mut self, r: &Renderer, device: &wgpu::Device, queue: &wgpu::Queue, matrix: Matrix) {
        let t = self.tinted.get_or_insert_with(|| {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("tint"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
            let uniform = gpu_work::buffer(
                device,
                &wgpu::BufferDescriptor {
                    label: Some("tint"),
                    size: std::mem::size_of::<[[f32; 4]; 3]>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("tint"),
                layout: &layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
            });
            Tinted { pipes: Pipes::new(device, r, Some(&layout)), uniform, group, matrix: None }
        });
        if t.matrix != Some(matrix) {
            t.matrix = Some(matrix);
            // A vec4 a row, as WGSL lays them out.
            let rows = matrix.map(|[r, g, b]| [r, g, b, 0.0]);
            gpu_work::write_buffer(queue, &t.uniform, 0, bytemuck::cast_slice(&rows));
        }
    }

    /// The memory the buffers take, in bytes (four per pixel).
    pub(crate) fn bytes(&self) -> u64 {
        self.buffers.values().map(Buffer::bytes).sum()
    }

    /// The bytes of the texture parts of buffers are redrawn through.
    pub(crate) fn scratch_bytes(&self) -> u64 {
        self.scratch.as_ref().map_or(0, |s| crate::render::rgba_bytes(s.size))
    }

    /// [`Self::bytes`] by the root child each layer was drawn from (a window's
    /// frame), its parts (a dialog's) added together.
    pub(crate) fn bytes_by_root(&self) -> HashMap<NodeId, u64> {
        let mut by: HashMap<NodeId, u64> = HashMap::new();
        for (((root, _), _), b) in &self.buffers {
            *by.entry(*root).or_default() += b.bytes();
        }
        by
    }

    /// Bring every layer's buffer up to date, then put the frame together from them
    /// on `target`, within `damage` (as [`Renderer::render`] takes them), or in each
    /// alias of part of it, drawn whole.
    ///
    /// With `effects_only`, only layers with an effect are buffered, and the rest are
    /// drawn straight onto the frame: drawing without buffers while windows animate.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render(
        &mut self,
        effects_only: bool,
        r: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: Target<'_>,
        size: (u32, u32),
        scale: f32,
        list: &DrawList,
        clear: Rgba,
        damage: Option<&[Rect]>,
    ) -> FrameStats {
        let screen = Rect { x: 0.0, y: 0.0, w: size.0 as f32 / scale, h: size.1 as f32 / scale };
        let mut stats = FrameStats { layers: list.layers.len(), ..FrameStats::default() };
        let background = crate::render::backdrop(list, size, scale).is_some();
        // The tint goes on as the frame is put together, never into a layer's buffer
        // (so it can change without drawing them again), and every layer goes through
        // one, as only copying a buffer tints.
        let tint = r.take_tint();
        let effects_only = effects_only && tint.is_none();
        let direct = if tint.is_some() { Vec::new() } else { r.buffering().direct.clone() };
        let mut repeats: HashMap<(NodeId, u32), usize> = HashMap::new();
        let mut shown: Vec<Shown> = Vec::with_capacity(list.layers.len());
        let mut live: HashSet<LayerId> = HashSet::new();
        for (i, layer) in list.layers.iter().enumerate() {
            let n = repeats.entry(layer.key).or_insert(0);
            let id = (layer.key, *n);
            *n += 1;
            // The background is drawn straight onto the frame, the rest of its layer
            // as any other.
            let rest;
            let layer = if i == 0 && background {
                rest = Layer { quads: layer.quads[1..].to_vec(), ..layer.clone() };
                &rest
            } else {
                layer
            };
            // Only what shows on screen is buffered; a layer showing nothing has none.
            let Some(bounds) = layer_bounds(layer).map(|b| b.intersect(&screen)).filter(|b| !b.is_empty())
            else {
                continue;
            };
            live.insert(id);
            if layer.effect.is_none() && (effects_only || direct.contains(&layer.key.0)) {
                // Drawn straight onto the frame. Its buffer, kept for when it's
                // buffered again, no longer holds it: then it's drawn whole.
                if let Some(b) = self.buffers.get_mut(&id) {
                    (b.size, b.layer) = ((0, 0), Layer::default());
                }
                match shown.last_mut() {
                    Some(Shown::Direct(run)) => run.push(layer.clone()),
                    _ => shown.push(Shown::Direct(vec![layer.clone()])),
                }
                continue;
            }
            let (origin, px) = pixel_box(bounds, scale);
            match self.update(r, device, queue, id, layer, origin, px, scale) {
                Some(drawn) => {
                    stats.quads += drawn.quads;
                    stats.texts += drawn.texts;
                    stats.shaded += drawn.shaded;
                    stats.scratched += drawn.scratched;
                    stats.add_pipes(&drawn);
                }
                None => {
                    r.keep(layer);
                    stats.cached += 1;
                }
            }
            shown.push(Shown::Buffer(id, layer.effect));
        }
        self.buffers.retain(|id, _| live.contains(id));
        r.set_tint(tint);
        if let Some(m) = tint {
            self.prepare_tint(r, device, queue, m);
        }
        let drawn = match target {
            Target::Whole(view) => self
                .composite(r, device, queue, encoder, view, None, size, scale, list, clear, damage, &shown),
            Target::Aliases(aliases) => {
                r.prepare_alias_globals(device, queue, size, aliases);
                let mut drawn = FrameStats::default();
                for a in aliases {
                    let rect = [crate::alias::logical(a.rect, scale)];
                    let d = self.composite(
                        r,
                        device,
                        queue,
                        encoder,
                        a.view,
                        Some(a),
                        size,
                        scale,
                        list,
                        clear,
                        Some(&rect),
                        &shown,
                    );
                    (drawn.quads, drawn.texts, drawn.shaded) =
                        (drawn.quads + d.quads, drawn.texts + d.texts, drawn.shaded + d.shaded);
                    drawn.flakes += d.flakes;
                    drawn.add_pipes(&d);
                }
                drawn
            }
        };
        stats.quads += drawn.quads;
        stats.texts += drawn.texts;
        stats.shaded += drawn.shaded;
        stats.flakes += drawn.flakes;
        stats.add_pipes(&drawn);
        stats
    }

    /// Make layer `id`'s buffer hold `layer` (screen coordinates), shown at `origin`
    /// and `size` (physical pixels). Returns what drawing it cost, or `None` if it
    /// held the layer already.
    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        r: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: LayerId,
        layer: &Layer,
        origin: (u32, u32),
        size: (u32, u32),
        scale: f32,
    ) -> Option<FrameStats> {
        let at = (origin.0 as f32 / scale, origin.1 as f32 / scale);
        let limit = device.limits().max_texture_dimension_2d;
        let need = capacity_for(size, limit);
        let reusable = self.buffers.get(&id).filter(|b| b.scale == scale && fits(b.capacity, size, need));
        let plan = match reusable {
            None => Plan::Full,
            Some(b) => {
                // Showing more of the layer than before shows parts never drawn.
                let mut rects = exposed(b.size, size, scale);
                let changed = (!same_moved(&b.layer, layer, at)).then(|| {
                    let local = moved(layer, -at.0, -at.1);
                    crate::damage::layer_diff(&b.layer, &local, &mut rects);
                    local
                });
                match crate::damage::simplify(rects, (size.0 as f32 / scale, size.1 as f32 / scale)) {
                    Some(rects) if rects.is_empty() => Plan::Keep(changed),
                    Some(rects) => Plan::Part(changed, rects),
                    None => Plan::Full,
                }
            }
        };
        let reuse = reusable.is_some();
        let (layer, damage) = match plan {
            Plan::Keep(changed) => {
                let b = self.buffers.get_mut(&id).expect("reusable");
                (b.origin, b.size) = (origin, size);
                if let Some(local) = changed {
                    b.layer = local;
                }
                return None;
            }
            Plan::Part(changed, rects) => (changed, Some(rects)),
            Plan::Full => (Some(moved(layer, -at.0, -at.1)), None),
        };
        if !reuse {
            // A layer outgrowing its buffer is likely growing on (a window being
            // resized), so its new one has room to: one new texture per resize rather
            // than one every STEP pixels. Making one can stall for 200 ms on a Pi 4.
            let grew = self.buffers.get(&id).is_some_and(|b| size.0 > b.capacity.0 || size.1 > b.capacity.1);
            let capacity = if grew { capacity_for(grown(size), limit) } else { need };
            let b = self.make(r, device, capacity, scale);
            self.buffers.insert(id, b);
        }
        let b = self.buffers.get_mut(&id).expect("made");
        (b.origin, b.size) = (origin, size);
        if let Some(local) = layer {
            b.layer = local;
        }
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("layer") });
        // The renderer takes a draw list; lend it the layer for the draw.
        let list = DrawList { layers: vec![std::mem::take(&mut b.layer)], ..DrawList::default() };
        // A pass loads and stores every pixel of its target, so a small change drawn
        // in place costs the whole buffer (0.6 ms a MB on a Pi 4). Drawn into a
        // scratch texture its size instead, through an alias (the renderer draws the
        // layer where it would be on the buffer, cleared first), then copied in, it
        // costs what it covers.
        let through = damage
            .as_deref()
            .filter(|_| !r.buffering().load_partial)
            .and_then(|rects| bounds_px(rects, scale, size))
            .filter(|&[_, _, w, h]| {
                u64::from(w) * u64::from(h) * SCRATCH_SHARE <= u64::from(size.0) * u64::from(size.1)
            });
        let stats = if let Some(rect @ [x, y, w, h]) = through {
            let scratch = scratch_for(&mut self.scratch, device, r.format(), (w, h));
            let alias = [Alias { rect, view: &scratch.view }];
            r.prepare_alias_globals(device, queue, b.capacity, &alias);
            let stats = r.draw_to(
                device,
                queue,
                &mut encoder,
                Target::Aliases(&alias),
                b.capacity,
                scale,
                &list,
                Rgba::TRANSPARENT,
                None,
                false,
            );
            let stats = FrameStats { scratched: 1, ..stats };
            encoder.copy_texture_to_texture(
                scratch.texture.as_image_copy(),
                wgpu::TexelCopyTextureInfo {
                    texture: &b.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            stats
        } else {
            r.draw(
                device,
                queue,
                &mut encoder,
                &b.view,
                b.capacity,
                scale,
                &list,
                Rgba::TRANSPARENT,
                damage.as_deref(),
                false,
            )
        };
        b.layer = list.layers.into_iter().next().unwrap_or_default();
        // Submitted now: the renderer fills its buffers through the queue, which takes
        // effect at the next submit, so the next layer's draw would overwrite them.
        let index = gpu_work::submit(queue, Some(encoder));
        if r.buffering().time_layers {
            let started = std::time::Instant::now();
            let _ = device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None });
            r.add_layer_gpu(started.elapsed());
        }
        Some(stats)
    }

    fn make(&self, r: &Renderer, device: &wgpu::Device, capacity: (u32, u32), scale: f32) -> Buffer {
        let texture = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("layer"),
                size: wgpu::Extent3d { width: capacity.0, height: capacity.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: r.format(),
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = |sampler| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("layer"),
                layout: r.sampler_layout(),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
                ],
            })
        };
        let (bind_group, smooth_group) = (group(&self.sampler), group(&self.smooth));
        Buffer {
            texture,
            view,
            bind_group,
            smooth_group,
            capacity,
            scale,
            origin: (0, 0),
            size: (0, 0),
            layer: Layer::default(),
        }
    }

    /// Put the frame together on `target`: the background, then each shown layer in
    /// stacking order (copied from its buffer, or drawn straight on), all within
    /// `damage`. Returns what drawing layers straight on cost.
    ///
    /// With `alias`, `target` is that alias of part of the frame, which is cleared
    /// and drawn whole (`damage` is its rectangle).
    ///
    /// Buffers are copied in passes recorded into `encoder`, but a layer drawn
    /// straight on uses the renderer, which fills its buffers through the queue (in
    /// effect at the next submit): so what comes before each such layer, and the
    /// layer, are submitted here, and only what follows the last goes into `encoder`.
    #[allow(clippy::too_many_arguments)]
    fn composite(
        &mut self,
        r: &mut Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        alias: Option<&Alias<'_>>,
        size: (u32, u32),
        scale: f32,
        list: &DrawList,
        clear: Rgba,
        damage: Option<&[Rect]>,
        shown: &[Shown],
    ) -> FrameStats {
        let scissors: Option<Vec<[u32; 4]>> = match alias {
            Some(a) => Some(vec![a.rect]),
            None => damage
                .filter(|_| !list.layers.is_empty())
                .map(|rects| rects.iter().filter_map(|x| scissor(*x, scale, size)).collect()),
        };
        // An alias is cleared, so needs no backdrop for a flat background.
        let (clear, backdrop_count, _) = r.prepare_backdrop(
            device,
            queue,
            list,
            size,
            scale,
            clear,
            scissors.is_some() && alias.is_none(),
        );
        r.prepare_particles(queue, list, size, scale);
        // The snow under the buffers is drawn in each scissor: only the flakes in it.
        let placed =
            r.place_particles(device, queue, scissors.as_deref().unwrap_or(&[[0, 0, size.0, size.1]]));
        let origin = alias.map(|a| (a.rect[0], a.rect[1]));
        // Each buffer as pieces to copy: all of it blended or, copying opaque parts
        // apart, its opaque middle unblended and the strips around it blended.
        let opaque = r.buffering().opaque;
        let mut instances: Vec<Instance> = Vec::new();
        let pieces: Vec<Vec<Piece>> = shown
            .iter()
            .map(|s| {
                let Shown::Buffer(id, effect) = s else { return Vec::new() };
                let b = &self.buffers[id];
                let middle =
                    if opaque && effect.is_none() { opaque_box(&b.layer, scale, b.size) } else { None };
                split(b.size, middle)
                    .into_iter()
                    .map(|(part, opaque)| {
                        let i = instance(b, part, effect.as_ref(), scale);
                        // A warp is drawn bent away from its instance's rectangle.
                        let rect = match effect {
                            Some(e) if e.warp.is_some() => {
                                let [x, y, w, h] = i.rect.map(|v| v / scale);
                                let r = e.map(Rect { x, y, w, h });
                                [r.x * scale, r.y * scale, r.w * scale, r.h * scale]
                            }
                            _ => i.rect,
                        };
                        instances.push(i);
                        Piece { at: instances.len() as u32 - 1, opaque, rect }
                    })
                    .collect()
            })
            .collect();
        if instances.len() > self.capacity {
            self.capacity = instances.len().next_power_of_two();
            self.instances = instance_buffer(device, self.capacity);
        }
        if !instances.is_empty() {
            gpu_work::write_buffer(queue, &self.instances, 0, bytemuck::cast_slice(&instances));
        }
        let partial = scissors.is_some();
        let scissors = scissors.unwrap_or_else(|| vec![[0, 0, size.0, size.1]]);
        let tint = r.tint();
        let [cr, cg, cb, ca] = match &tint {
            Some(m) => crate::night::apply(m, clear.to_linear()),
            None => clear.to_linear(),
        };
        // The first pass clears a whole frame or an alias; every pass after loads
        // what's there.
        let mut load = if partial && alias.is_none() {
            wgpu::LoadOp::Load
        } else {
            wgpu::LoadOp::Clear(wgpu::Color { r: cr as f64, g: cg as f64, b: cb as f64, a: ca as f64 })
        };
        let mut drawn = FrameStats::default();
        let mut own: Option<wgpu::CommandEncoder> = None;
        let mut backdrop = Some(backdrop_count);
        let last_direct = shown.iter().rposition(|s| matches!(s, Shown::Direct(_)));
        let mut from = 0;
        for (k, s) in shown.iter().enumerate() {
            let Shown::Direct(layers) = s else { continue };
            // The buffers beneath this layer, then the layer, on an encoder of our own.
            let enc = own.get_or_insert_with(|| device.create_command_encoder(&Default::default()));
            let under = (&shown[from..k], &pieces[from..k]);
            // Every pass loads and stores the whole frame, which on a tiled GPU (the
            // Pi's) costs more than most drawing. So with no buffers beneath, the
            // layer's own pass clears and draws the background, and a pass that would
            // draw nothing is left out.
            let first = backdrop.is_some() && under.0.is_empty();
            if first {
                backdrop = None;
            } else if !under.0.is_empty() || backdrop.is_some() || !matches!(load, wgpu::LoadOp::Load) {
                drawn.flakes += if backdrop.is_some() { placed } else { 0 };
                self.pass(r, enc, target, origin, size, load, &scissors, backdrop.take(), under.0, under.1);
            }
            // Drawing the background (first), it draws the snow over it too. The
            // background's quad isn't in any layer shown (the desktop's layer is shown
            // without it), so it goes first, alone in a layer of its own, for the draw
            // to find as the backdrop: otherwise a gradient backdrop was only cleared
            // to its first colour, in a whole frame, or painted flat over the damage.
            let mut drawn_layers = Vec::with_capacity(layers.len() + 1);
            if first && let Some(q) = crate::render::backdrop(list, size, scale) {
                drawn_layers.push(Layer {
                    key: list.layers[0].key,
                    quads: vec![q.clone()],
                    ..Layer::default()
                });
            }
            drawn_layers.extend(layers.iter().cloned());
            let one = DrawList { layers: drawn_layers, particles: list.particles, ..DrawList::default() };
            let to = match alias {
                Some(a) => Target::Aliases(std::slice::from_ref(a)),
                None => Target::Whole(target),
            };
            let stats = r.draw_to(device, queue, enc, to, size, scale, &one, clear, damage, !first);
            load = wgpu::LoadOp::Load;
            (drawn.quads, drawn.texts) = (drawn.quads + stats.quads, drawn.texts + stats.texts);
            drawn.shaded += stats.shaded;
            drawn.flakes += stats.flakes;
            drawn.add_pipes(&stats);
            gpu_work::submit(queue, own.take());
            from = k + 1;
        }
        // The rest, above the last layer drawn straight on (or all of them).
        let from = last_direct.map_or(0, |k| k + 1);
        if from == shown.len() && backdrop.is_none() && matches!(load, wgpu::LoadOp::Load) {
            return drawn;
        }
        drawn.flakes += if backdrop.is_some() { placed } else { 0 };
        self.pass(
            r,
            encoder,
            target,
            origin,
            size,
            load,
            &scissors,
            backdrop.take(),
            &shown[from..],
            &pieces[from..],
        );
        drawn
    }

    /// One render pass copying the buffers of `shown` (with their `pieces`) onto
    /// `target` within `scissors`, over the background when `backdrop` has it.
    /// `target` is the frame (`size`), or an alias of it whose corner is at `origin`.
    #[allow(clippy::too_many_arguments)]
    fn pass(
        &self,
        r: &Renderer,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        origin: Option<(u32, u32)>,
        size: (u32, u32),
        load: wgpu::LoadOp<wgpu::Color>,
        scissors: &[[u32; 4]],
        backdrop: Option<u32>,
        shown: &[Shown],
        pieces: &[Vec<Piece>],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        // As Renderer::draw: an alias sees the frame through a viewport moved to its
        // corner, and its scissors are its own pixels.
        let (ox, oy) = origin.unwrap_or((0, 0));
        if origin.is_some() {
            pass.set_viewport(-(ox as f32), -(oy as f32), size.0 as f32, size.1 as f32, 0.0, 1.0);
        }
        let globals = r.globals_at(origin, size);
        let tinted = self.tinted.as_ref().filter(|_| r.tint().is_some());
        let pipes = tinted.map_or(&self.pipes, |t| &t.pipes);
        for &[sx, sy, sw, sh] in scissors {
            pass.set_scissor_rect(sx - ox, sy - oy, sw, sh);
            if let Some(count) = backdrop {
                r.draw_backdrop_at(&mut pass, count, origin, size);
                r.draw_particles_at(&mut pass, origin, size, [sx, sy, sw, sh]);
            }
            let mut bound: Option<Pipe> = None;
            for (s, pieces) in shown.iter().zip(pieces) {
                let Shown::Buffer(id, effect) = s else { continue };
                let b = &self.buffers[id];
                let scaled = effect.is_some_and(|e| e.resamples());
                let warped = effect.is_some_and(|e| e.warp.is_some());
                let group = if scaled { &b.smooth_group } else { &b.bind_group };
                let mut grouped = false;
                for p in pieces {
                    // A piece away from this rectangle costs a draw call and no pixels.
                    let [x, y, pw, ph] = p.rect;
                    if x + pw <= sx as f32
                        || y + ph <= sy as f32
                        || x >= (sx + sw) as f32
                        || y >= (sy + sh) as f32
                    {
                        continue;
                    }
                    // A buffer drawn scaled has no opaque part (see `pieces`).
                    let kind = match (warped, scaled, p.opaque) {
                        (true, _, _) => Pipe::Genie,
                        (false, true, _) => Pipe::Scaled,
                        (false, false, true) => Pipe::Opaque,
                        (false, false, false) => Pipe::Blended,
                    };
                    if bound != Some(kind) {
                        pass.set_pipeline(match kind {
                            Pipe::Genie => &pipes.genie,
                            Pipe::Scaled => &pipes.scaled,
                            Pipe::Opaque => &pipes.opaque,
                            Pipe::Blended => &pipes.blended,
                        });
                        pass.set_bind_group(0, globals, &[]);
                        if let Some(t) = tinted {
                            pass.set_bind_group(2, &t.group, &[]);
                        }
                        pass.set_vertex_buffer(0, self.instances.slice(..));
                        bound = Some(kind);
                        grouped = false;
                    }
                    if !grouped {
                        pass.set_bind_group(1, group, &[]);
                        grouped = true;
                    }
                    let vertices = if kind == Pipe::Genie { GENIE_VERTICES } else { 4 };
                    pass.draw(0..vertices, p.at..p.at + 1);
                }
            }
        }
    }
}

/// Which of the composite's pipelines draws a piece.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pipe {
    Opaque,
    Blended,
    Scaled,
    Genie,
}

/// The vertices of the genie's grid: two triangles a quad (see `vs_genie`).
const GENIE_VERTICES: u32 = crate::winanim::GENIE_GRID * crate::winanim::GENIE_GRID * 6;

/// Part of a buffer to copy: its instance, whether it's opaque, and where on the
/// frame (physical pixels): for a warp, the box it's bent within.
struct Piece {
    at: u32,
    opaque: bool,
    rect: [f32; 4],
}

/// The instance copying `part` (physical pixels in `b`, x0, y0, x1, y1) of buffer
/// `b` to where it goes on the frame: faded and moved by `effect`, if any (at the
/// display's `scale`).
fn instance(b: &Buffer, [x0, y0, x1, y1]: [u32; 4], effect: Option<&Effect>, scale: f32) -> Instance {
    let (cw, ch) = (b.capacity.0 as f32, b.capacity.1 as f32);
    let (w, h) = ((x1 - x0) as f32, (y1 - y0) as f32);
    let mut rect = [(b.origin.0 + x0) as f32, (b.origin.1 + y0) as f32, w, h];
    let mut params = [1.0, 0.0, 0.0, 0.0];
    let (mut frame, mut into) = ([0.0; 4], [0.0; 4]);
    let px = |r: Rect| [r.x * scale, r.y * scale, r.w * scale, r.h * scale];
    match effect {
        // The vertex shader bends the grid over the part where it is.
        Some(e @ Effect { warp: Some(g), .. }) => {
            (params, frame, into) = ([e.opacity, g.t, 0.0, 0.0], px(e.from), px(g.into));
        }
        Some(e) => {
            rect = px(e.map(Rect { x: rect[0] / scale, y: rect[1] / scale, w: w / scale, h: h / scale }));
            params[0] = e.opacity;
        }
        None => {}
    }
    let uv = [x0 as f32 / cw, y0 as f32 / ch, w / cw, h / ch];
    Instance { rect, uv, params, frame, into }
}

/// A buffer showing `size` as the parts to copy (x0, y0, x1, y1, and whether it's
/// opaque): all of it, or with an opaque `middle`, that and the strips around it
/// (above, below, left, right).
fn split((w, h): (u32, u32), middle: Option<[u32; 4]>) -> Vec<([u32; 4], bool)> {
    let Some([x0, y0, x1, y1]) = middle else {
        return if w > 0 && h > 0 { vec![([0, 0, w, h], false)] } else { Vec::new() };
    };
    [
        ([x0, y0, x1, y1], true),
        ([0, 0, w, y0], false),
        ([0, y1, w, h], false),
        ([0, y0, x0, y1], false),
        ([x1, y0, w, y1], false),
    ]
    .into_iter()
    .filter(|([a, b, c, d], _)| c > a && d > b)
    .collect()
}

/// The part of a buffer holding `layer` (its own coordinates) at `size` where every
/// pixel is opaque: inside its biggest opaque quad, clear of that quad's rounded
/// corners, border and soft edge, in whole physical pixels (x0, y0, x1, y1). Once a
/// pixel is opaque whatever is drawn over it keeps it so, so the quad's place in the
/// layer doesn't matter. `None` without one big enough to be worth copying apart.
/// A shadow is never opaque, whatever its colour.
fn opaque_box(layer: &Layer, scale: f32, size: (u32, u32)) -> Option<[u32; 4]> {
    // Its border is left out whatever its colours, flat or a gradient's.
    let solid = |q: &&QuadItem| {
        !q.is_shadow() && q.color.0[3] == 255 && q.gradient.as_ref().is_none_or(Gradient::is_opaque)
    };
    let inner = layer
        .quads
        .iter()
        .filter(solid)
        .map(|q| q.rect.expand(-(q.radius.max(0.0) + q.border_width.max(0.0) + 1.0)).intersect(&q.clip))
        .filter(|r| !r.is_empty())
        .max_by(|a, b| a.area().total_cmp(&b.area()))?;
    let x0 = (inner.x * scale).ceil().max(0.0);
    let y0 = (inner.y * scale).ceil().max(0.0);
    let x1 = ((inner.x + inner.w) * scale).floor().min(size.0 as f32);
    let y1 = ((inner.y + inner.h) * scale).floor().min(size.1 as f32);
    (x1 - x0 >= 32.0 && y1 - y0 >= 32.0).then_some([x0 as u32, y0 as u32, x1 as u32, y1 as u32])
}

fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    gpu_work::buffer(
        device,
        &wgpu::BufferDescriptor {
            label: Some("composite instances"),
            size: (capacity * std::mem::size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        },
    )
}

/// `bounds` (logical) in whole physical pixels, rounded outwards: the top left, and
/// the size. `bounds` is on screen, so neither is negative.
fn pixel_box(bounds: Rect, scale: f32) -> ((u32, u32), (u32, u32)) {
    let x0 = (bounds.x * scale).floor().max(0.0);
    let y0 = (bounds.y * scale).floor().max(0.0);
    let x1 = ((bounds.x + bounds.w) * scale).ceil().max(x0);
    let y1 = ((bounds.y + bounds.h) * scale).ceil().max(y0);
    ((x0 as u32, y0 as u32), ((x1 - x0) as u32, (y1 - y0) as u32))
}

/// The buffer for a layer covering `size`: rounded up to [`STEP`], within `limit`.
fn capacity_for((w, h): (u32, u32), limit: u32) -> (u32, u32) {
    let up = |n: u32| n.max(1).div_ceil(STEP).saturating_mul(STEP).min(limit);
    (up(w), up(h))
}

/// Room for a layer covering `size` to keep growing: half as much again each way.
/// [`fits`] keeps a buffer up to twice what's needed, so this one stays.
fn grown((w, h): (u32, u32)) -> (u32, u32) {
    (w.saturating_add(w / 2), h.saturating_add(h / 2))
}

/// A buffer of `capacity` holds a layer covering `size` (whose own buffer would be
/// `need`) without wasting much: at most twice as wide or tall as needed.
fn fits(capacity: (u32, u32), size: (u32, u32), need: (u32, u32)) -> bool {
    capacity.0 >= size.0 && capacity.1 >= size.1 && capacity.0 <= 2 * need.0 && capacity.1 <= 2 * need.1
}

/// What a buffer shows of its layer at `new` size that it didn't at `old`, never
/// drawn (logical pixels, in the buffer): strips along the right and the bottom.
fn exposed(old: (u32, u32), new: (u32, u32), scale: f32) -> Vec<Rect> {
    let (w, h) = (new.0 as f32 / scale, new.1 as f32 / scale);
    let mut out = Vec::new();
    if new.0 > old.0 {
        let x = old.0 as f32 / scale;
        out.push(Rect { x, y: 0.0, w: w - x, h });
    }
    if new.1 > old.1 {
        let y = old.1 as f32 / scale;
        out.push(Rect { x: 0.0, y, w, h: h - y });
    }
    out
}

/// `r` moved by (`dx`, `dy`). A clip without bounds along an axis stays without, so a
/// layer compares equal wherever it's moved.
fn shift(r: Rect, dx: f32, dy: f32) -> Rect {
    let unbounded = |extent: f32| extent >= Rect::INFINITE.w / 2.0;
    Rect {
        x: if unbounded(r.w) { r.x } else { r.x + dx },
        y: if unbounded(r.h) { r.y } else { r.y + dy },
        ..r
    }
}

/// `layer` with every item moved by (`dx`, `dy`), as its buffer holds it: without
/// its effect, which is how the buffer is shown.
pub(crate) fn moved(layer: &Layer, dx: f32, dy: f32) -> Layer {
    let mut out = Layer { effect: None, ..layer.clone() };
    if let Some(c) = &mut out.canvas {
        c.shown = shift(c.shown, dx, dy);
    }
    // A transformed layer's items stay put inside its transform, which moves.
    if let Some(t) = &mut out.transform {
        *t = t.then(&crate::transform::Affine::translate(dx, dy));
        return out;
    }
    for q in &mut out.quads {
        (q.rect, q.clip) = (shift(q.rect, dx, dy), shift(q.clip, dx, dy));
    }
    for t in &mut out.texts {
        (t.rect, t.clip) = (shift(t.rect, dx, dy), shift(t.clip, dx, dy));
    }
    for i in &mut out.images {
        (i.rect, i.clip) = (shift(i.rect, dx, dy), shift(i.clip, dx, dy));
    }
    for p in &mut out.paths {
        let clip = p.clip;
        *p = p.shifted(dx, dy);
        p.clip = shift(clip, dx, dy);
    }
    out
}

/// `a` moved by (`dx`, `dy`) is `b`, give or take [`NEAR`].
fn near(a: Rect, b: Rect, dx: f32, dy: f32) -> bool {
    let a = shift(a, dx, dy);
    (a.x - b.x).abs() < NEAR
        && (a.y - b.y).abs() < NEAR
        && (a.w - b.w).abs() < NEAR
        && (a.h - b.h).abs() < NEAR
}

/// `local` (a buffer's layer) moved to `at` draws `screen` (this frame's layer), so
/// the buffer can be shown again as it is. Every field is compared, by destructuring,
/// so a new one can't be missed; images by what they show, not their pixels.
fn same_moved(local: &Layer, screen: &Layer, (dx, dy): (f32, f32)) -> bool {
    // The effect is how the buffer is shown, not what it holds.
    // Which canvas it draws for changes nothing drawn.
    let Layer {
        key: _,
        quads,
        texts,
        images,
        paths,
        effect: _,
        transform,
        canvas: _,
        zooming,
        scroll: _,
        links: _,
    } = local;
    if *zooming != screen.zooming {
        return false;
    }
    // A transformed layer moves by its transform; its items stay put.
    let (dx, dy) = match (transform, &screen.transform) {
        (None, None) => (dx, dy),
        (Some(t), Some(s)) => {
            let m = t.then(&crate::transform::Affine::translate(dx, dy));
            let close = |a: f32, b: f32| (a - b).abs() < NEAR;
            if !(close(m.a, s.a)
                && close(m.b, s.b)
                && close(m.c, s.c)
                && close(m.d, s.d)
                && close(m.e, s.e)
                && close(m.f, s.f))
            {
                return false;
            }
            (0.0, 0.0)
        }
        _ => return false,
    };
    quads.len() == screen.quads.len()
        && texts.len() == screen.texts.len()
        && images.len() == screen.images.len()
        && paths.len() == screen.paths.len()
        && quads.iter().zip(&screen.quads).all(|(a, b)| {
            let QuadItem {
                rect,
                color,
                border_color,
                border_width,
                radius,
                clip,
                gradient,
                blur,
                border_gradient,
                square,
                inset,
                corners,
                dash,
            } = a;
            near(*rect, b.rect, dx, dy)
                && near(*clip, b.clip, dx, dy)
                && *color == b.color
                && *border_color == b.border_color
                && *border_width == b.border_width
                && *radius == b.radius
                && *gradient == b.gradient
                && *blur == b.blur
                && *border_gradient == b.border_gradient
                && *square == b.square
                && *inset == b.inset
                && *corners == b.corners
                && *dash == b.dash
        })
        && texts.iter().zip(&screen.texts).all(|(a, b)| {
            let TextItem {
                node,
                slot,
                text,
                font,
                color,
                align,
                icon,
                truncate,
                highlight,
                runs,
                stroke,
                effects,
                fill,
                rect,
                clip,
            } = a;
            near(*rect, b.rect, dx, dy)
                && near(*clip, b.clip, dx, dy)
                && *node == b.node
                && *slot == b.slot
                && *color == b.color
                && *align == b.align
                && *icon == b.icon
                && *truncate == b.truncate
                && *font == b.font
                && *highlight == b.highlight
                && *runs == b.runs
                && *stroke == b.stroke
                && *effects == b.effects
                // A gradient fill moves with its text.
                && match (fill, &b.fill) {
                    (Some(f), Some(g)) => f.gradient == g.gradient && near(f.rect, g.rect, dx, dy),
                    (f, g) => f.is_none() && g.is_none(),
                }
                && *text == b.text
        })
        && images.iter().zip(&screen.images).all(|(a, b)| {
            let ImageItem { node, blob, pixels: _, shared, rect, clip, radius, uv, turn, shader, group } = a;
            near(*rect, b.rect, dx, dy)
                && near(*clip, b.clip, dx, dy)
                && *node == b.node
                && *blob == b.blob
                && *radius == b.radius
                && *uv == b.uv
                && *turn == b.turn
                && crate::damage::pixel_size(a) == crate::damage::pixel_size(b)
                && *shared == b.shared
                && *shader == b.shader
                && *group == b.group
        })
        && paths.iter().zip(&screen.paths).all(|(a, b)| {
            let PathItem { node, geometry, origin, scale, color, gradient, paint, rect, clip } = a;
            near(*rect, b.rect, dx, dy)
                && near(*clip, b.clip, dx, dy)
                && (origin.0 + dx - b.origin.0).abs() < NEAR
                && (origin.1 + dy - b.origin.1).abs() < NEAR
                && *node == b.node
                && geometry.key == b.geometry.key
                && *scale == b.scale
                && *color == b.color
                && *gradient == b.gradient
                && *paint == b.paint
        })
}

/// The bounding box of `rects` (logical pixels) in physical pixels, within `size`.
fn bounds_px(rects: &[Rect], scale: f32, size: (u32, u32)) -> Option<[u32; 4]> {
    rects.iter().filter_map(|r| scissor(*r, scale, size)).reduce(|[ax, ay, aw, ah], [bx, by, bw, bh]| {
        let (x0, y0) = (ax.min(bx), ay.min(by));
        let (x1, y1) = ((ax + aw).max(bx + bw), (ay + ah).max(by + bh));
        [x0, y0, x1 - x0, y1 - y0]
    })
}

/// The scratch texture, at least `need` big: `slot`'s, or a new one in its place.
fn scratch_for<'a>(
    slot: &'a mut Option<Scratch>,
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    need: (u32, u32),
) -> &'a Scratch {
    let fits = slot.as_ref().is_some_and(|s| s.size.0 >= need.0 && s.size.1 >= need.1);
    if !fits {
        let old = slot.as_ref().map_or((0, 0), |s| s.size);
        let limit = device.limits().max_texture_dimension_2d;
        let side =
            |n: u32, had: u32| n.max(had).div_ceil(SCRATCH_STEP).saturating_mul(SCRATCH_STEP).min(limit);
        let size = (side(need.0, old.0), side(need.1, old.1));
        let texture = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("layer scratch"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        *slot = Some(Scratch { texture, view, size });
    }
    slot.as_ref().expect("made")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::DamageTracker;
    use crate::headless::{Offscreen, render_as};
    use crate::render::Buffering;
    use crate::scene::Scene;
    use protocol::SceneOp;
    use serde_json::json;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    fn quad(r: Rect) -> QuadItem {
        let grey = Rgba([200, 200, 200, 255]);
        QuadItem {
            rect: r,
            color: grey,
            border_color: grey,
            border_width: 0.0,
            radius: 6.0,
            clip: Rect::INFINITE,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        }
    }
    fn window(x: f32, y: f32) -> Layer {
        let body = quad(rect(x, y, 100.0, 80.0));
        let title = QuadItem { clip: rect(x, y, 100.0, 80.0), ..quad(rect(x, y, 100.0, 20.0)) };
        Layer { key: (7, 0), quads: vec![body, title], ..Layer::default() }
    }

    #[test]
    fn a_box_is_rounded_out_to_whole_pixels() {
        assert_eq!(pixel_box(rect(10.0, 20.0, 30.0, 40.0), 1.0), ((10, 20), (30, 40)));
        // 10.25..40.75 at scale 2 is 20.5..81.5: pixels 20 to 82.
        assert_eq!(pixel_box(rect(10.25, 0.0, 30.5, 1.0), 2.0), ((20, 0), (62, 2)));
    }

    #[test]
    fn a_buffer_outgrown_is_remade_with_room_to_keep_growing() {
        // A window resized from 900x637 grows past its 1024x640 buffer at 915x646:
        // the new one holds every size up to half as big again, so the rest of the
        // drag (it grew to 1200x836 on the Pi) needs no other.
        let size = (915, 646);
        let capacity = capacity_for(grown(size), 4096);
        assert_eq!(capacity, (1408, 1024));
        assert!(fits(capacity, (1200, 836), capacity_for((1200, 836), 4096)));
        // And it isn't so big that the next frame remakes it smaller.
        assert!(fits(capacity, size, capacity_for(size, 4096)));
    }

    #[test]
    fn buffers_come_in_steps_and_are_remade_when_far_too_big() {
        assert_eq!(capacity_for((300, 129), 4096), (384, 256));
        assert_eq!(capacity_for((0, 0), 4096), (128, 128), "never empty");
        assert_eq!(capacity_for((4000, 10), 3440), (3440, 128), "within the device's limit");
        let need = capacity_for((300, 200), 4096);
        assert!(fits((384, 256), (300, 200), need));
        assert!(!fits((256, 256), (300, 200), need), "too small");
        assert!(fits((768, 512), (300, 200), need), "twice as big is kept");
        assert!(!fits((1024, 256), (300, 200), need), "more than that is remade");
    }

    #[test]
    fn showing_more_of_a_layer_exposes_strips_on_the_right_and_bottom() {
        assert!(exposed((100, 50), (100, 50), 1.0).is_empty());
        assert!(exposed((100, 50), (80, 40), 1.0).is_empty(), "showing less exposes nothing");
        assert_eq!(exposed((100, 50), (120, 50), 1.0), vec![rect(100.0, 0.0, 20.0, 50.0)]);
        assert_eq!(exposed((100, 50), (100, 60), 2.0), vec![rect(0.0, 25.0, 50.0, 5.0)], "logical pixels");
    }

    #[test]
    fn a_layer_moved_is_the_same_layer_in_its_buffer() {
        let local = moved(&window(30.0, 40.0), -30.0, -40.0);
        assert_eq!(local.quads[0].rect, rect(0.0, 0.0, 100.0, 80.0));
        assert_eq!(local.quads[0].clip, Rect::INFINITE, "an unbounded clip stays unbounded");
        assert_eq!(local.quads[1].clip, rect(0.0, 0.0, 100.0, 80.0));
        assert!(same_moved(&local, &window(30.0, 40.0), (30.0, 40.0)), "where it was drawn");
        assert!(same_moved(&local, &window(500.0, 7.0), (500.0, 7.0)), "moved");
        assert!(!same_moved(&local, &window(500.0, 7.0), (30.0, 40.0)), "not where it's shown");
        let mut recoloured = window(30.0, 40.0);
        recoloured.quads[1].color = Rgba([10, 20, 30, 255]);
        assert!(!same_moved(&local, &recoloured, (30.0, 40.0)), "changed");
        let mut grown = window(30.0, 40.0);
        grown.quads.push(quad(rect(40.0, 50.0, 10.0, 10.0)));
        assert!(!same_moved(&local, &grown, (30.0, 40.0)), "something added");
        // A rounding error away is the same place; a quarter pixel isn't.
        assert!(same_moved(&local, &window(30.000_02, 40.0), (30.0, 40.0)));
        assert!(!same_moved(&local, &window(30.25, 40.0), (30.0, 40.0)));
    }

    /// How many pixels differ, and by at most how much in any channel.
    fn compare(a: &[u8], b: &[u8]) -> (usize, u8) {
        let mut differ = 0;
        let mut most = 0;
        for (p, q) in a.chunks(4).zip(b.chunks(4)) {
            let d = p.iter().zip(q).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
            if d > 0 {
                differ += 1;
                most = most.max(d);
            }
        }
        (differ, most)
    }

    /// Pixels drawn buffered match drawing straight onto the screen, but for
    /// rounding where the buffer stored a see-through pixel before blending it: all
    /// over the demo's translucent top bar, and at soft edges. Anything drawn in the
    /// wrong place, or not at all, is far more than that off.
    fn assert_close(buffered: &[u8], direct: &[u8], what: &str) {
        assert_eq!(buffered.len(), direct.len(), "{what}: sizes");
        let (differ, most) = compare(buffered, direct);
        assert!(most <= 2, "{what}: {differ} pixels differ, by up to {most}");
    }

    /// A buffered target, or `None` without a GPU.
    fn target(w: u32, h: u32) -> Option<Offscreen> {
        match Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(mut t) => {
                t.set_buffered(true);
                Some(t)
            }
            Err(e) if e.starts_with("no GPU adapter") => {
                eprintln!("skipping: {e}");
                None
            }
            Err(e) => panic!("{e}"),
        }
    }

    fn demo(w: f32, h: f32) -> Scene {
        let mut scene = Scene::new();
        scene.apply_all(crate::demo::build(w, h, 4));
        scene.apply(crate::demo::hud("buffered"));
        scene
    }

    fn move_to(scene: &mut Scene, id: NodeId, x: f32, y: f32) {
        scene.apply(SceneOp::Set { id, props: json!({"x": x, "y": y}).as_object().unwrap().clone() });
    }

    /// The frontmost demo window (just under the top bar).
    fn front(scene: &Scene) -> NodeId {
        let top = scene.top_level();
        top[top.len() - 2]
    }

    #[test]
    fn a_whole_frame_drawn_buffered_matches_one_drawn_straight() {
        for scale in [1.0, 2.0] {
            let (w, h) = (600, 400);
            let list = demo(w as f32, h as f32).draw_list();
            let direct = match render_as(&list, w, h, scale, false) {
                Ok(img) => img,
                Err(e) => return eprintln!("skipping: {e}"),
            };
            let buffered = render_as(&list, w, h, scale, true).unwrap();
            assert_close(&buffered.pixels, &direct.pixels, &format!("at scale {scale}"));
        }
    }

    type Step<'a> = &'a dyn Fn(&mut Scene);

    /// A first frame, then one after each step, through a damage tracker as the KMS
    /// backend draws them: buffered, limited to the damage, and each checked against
    /// the same frame drawn straight. Returns each frame's stats, none without a GPU.
    fn frames(scene: &mut Scene, w: u32, h: u32, steps: &[Step]) -> Vec<FrameStats> {
        let steps: Vec<(Step, Buffering)> = steps.iter().map(|s| (*s, Buffering::default())).collect();
        frames_with(scene, w, h, Buffering::default(), &steps)
    }

    /// [`frames`], each frame drawn as its [`Buffering`] says (the first as `first`).
    fn frames_with(
        scene: &mut Scene,
        w: u32,
        h: u32,
        first: Buffering,
        steps: &[(Step, Buffering)],
    ) -> Vec<FrameStats> {
        let Some(mut t) = target(w, h) else { return Vec::new() };
        let screen = (w as f32, h as f32);
        let mut tracker = DamageTracker::new(1);
        let mut out = Vec::new();
        let start: (Step, Buffering) = (&|_| {}, first);
        for (n, (step, buffering)) in std::iter::once(&start).chain(steps).enumerate() {
            step(scene);
            t.set_buffering(buffering.clone());
            let list = scene.draw_list();
            tracker.next_frame(&list, screen);
            let region = tracker.region_for(0, screen);
            let mut pixels = Vec::new();
            let stats = t
                .render(&list, 1.0, Rgba::BLACK, region.as_deref(), |r| pixels.extend_from_slice(r))
                .unwrap();
            tracker.drew(0);
            let direct = render_as(&list, w, h, 1.0, false).unwrap();
            assert_close(&pixels, &direct.pixels, &format!("frame {n}"));
            out.push(stats);
        }
        out
    }

    #[test]
    fn moving_a_window_draws_nothing_again() {
        let mut scene = demo(1200.0, 800.0);
        let id = front(&scene);
        let stats = frames(
            &mut scene,
            1200,
            800,
            &[&|s| move_to(s, id, 600.0, 400.0), &|s| move_to(s, id, 37.0, 81.0)],
        );
        let Some(first) = stats.first() else { return };
        assert_eq!(first.cached, 0, "the first frame draws every layer");
        assert!(first.quads > 0);
        for moved in &stats[1..] {
            assert_eq!((moved.quads, moved.texts), (0, 0), "nothing drawn: {moved:?}");
            // All but the desktop's, which is its background alone, drawn straight
            // onto the frame with no buffer.
            assert_eq!(moved.cached, first.layers - 1, "every layer from its buffer: {moved:?}");
        }
    }

    #[test]
    fn a_change_in_one_layer_draws_only_that_layer() {
        let mut scene = demo(1200.0, 800.0);
        let stats = frames(&mut scene, 1200, 800, &[&|s| s.apply(crate::demo::hud("something else"))]);
        let Some(changed) = stats.get(1) else { return };
        // All but the readout's layer from their buffers, and the desktop's, which is
        // its background alone, has none.
        assert_eq!(changed.cached, changed.layers - 2, "{changed:?}");
        assert!(changed.texts >= 1, "the readout's text: {changed:?}");
    }

    #[test]
    fn a_small_change_in_a_window_is_drawn_aside_and_copied_in() {
        let heading = |s: &Scene| front(s) + 21;
        let retitle = |text: &'static str| {
            move |s: &mut Scene| {
                let id = heading(s);
                s.apply(SceneOp::Set { id, props: json!({"text": text}).as_object().unwrap().clone() });
            }
        };
        let (a, b) = (retitle("Something else"), retitle("And again"));
        let in_place = Buffering { load_partial: true, ..Buffering::default() };
        for (buffering, through) in [(Buffering::default(), 1), (in_place, 0)] {
            let mut scene = demo(1200.0, 800.0);
            let steps: Vec<(Step, Buffering)> = vec![(&a, buffering.clone()), (&b, buffering.clone())];
            let stats = frames_with(&mut scene, 1200, 800, buffering, &steps);
            for changed in stats.iter().skip(1) {
                assert_eq!(changed.scratched, through, "{changed:?}");
                assert!(changed.texts >= 1, "the heading: {changed:?}");
            }
        }
    }

    #[test]
    fn a_window_moved_back_on_screen_draws_what_was_off_it() {
        let mut scene = demo(1200.0, 800.0);
        let id = front(&scene);
        // Half off the right edge, then back: its buffer shows more than it ever
        // drew, and draws the strip that was off screen.
        frames(
            &mut scene,
            1200,
            800,
            &[&|s| move_to(s, id, 1100.0, 300.0), &|s| move_to(s, id, 900.0, 300.0)],
        );
        // Off the left edge, its buffer starts at the screen's edge, so the window
        // moves within it and is drawn again.
        frames(
            &mut scene,
            1200,
            800,
            &[&|s| move_to(s, id, -50.0, 300.0), &|s| move_to(s, id, -20.0, 300.0)],
        );
    }

    /// `pixels` through `m`, worked out here.
    fn through(m: &Matrix, pixels: &[u8]) -> Vec<u8> {
        let encode = |v: f32| {
            let v = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            (v * 255.0).round() as u8
        };
        let (pixels, _) = pixels.as_chunks::<4>();
        pixels
            .iter()
            .flat_map(|p| {
                let c = crate::night::apply(m, Rgba([p[0], p[1], p[2], p[3]]).to_linear());
                [encode(c[0]), encode(c[1]), encode(c[2]), p[3]]
            })
            .collect()
    }

    /// A matrix with something off the diagonal, as a monitor's correction has, and
    /// no row over 1.
    const MIXING: Matrix = [[0.8, 0.15, 0.05], [0.1, 0.7, 0.0], [0.0, 0.05, 0.4]];

    #[test]
    fn a_tinted_frame_is_the_plain_one_through_the_matrix_buffered_or_not() {
        let (w, h) = (800, 600);
        let Some(mut t) = target(w, h) else { return };
        let scene = demo(w as f32, h as f32);
        let mut lists = vec![scene.draw_list()];
        // A window faded and scaled, over a plain backdrop with snow falling on it.
        for effect in [None, Some(genie_at(0.4))] {
            let mut list = faded(effect);
            list.particles = Some(crate::background::Particles { time: 3.0, per_megapixel: 200.0 });
            lists.push(list);
        }
        for buffered in [false, true] {
            t.set_buffered(buffered);
            for (i, list) in lists.iter().enumerate() {
                for m in [crate::night::warm(2700.0), MIXING] {
                    t.set_tint(None);
                    let plain = shot(&mut t, list, None);
                    t.set_tint(Some(m));
                    let tinted = shot(&mut t, list, None);
                    let (off, most) = compare(&tinted, &through(&m, &plain));
                    // Rounded to 8 bits before the matrix or after it: a few levels, in
                    // the darkest colours.
                    assert!(most <= 6, "list {i}, buffered {buffered}: {off} differ, by up to {most}");
                    // Redrawn by damage, it's the same again.
                    let part = shot(&mut t, list, Some(&[rect(100.0, 80.0, 300.0, 200.0)]));
                    assert_eq!(compare(&part, &tinted).1, 0, "list {i}, buffered {buffered}: by damage");
                }
            }
            t.set_tint(None);
            let plain = shot(&mut t, &lists[0], None);
            assert_ne!(plain, through(&MIXING, &plain));
            t.set_tint(Some(MIXING));
            shot(&mut t, &lists[0], None);
            t.set_tint(None);
            assert_eq!(shot(&mut t, &lists[0], None), plain, "as before once it's off");
        }
    }

    #[test]
    fn an_opaque_layer_filling_its_buffer_is_tinted_once() {
        // Its buffer's own size, so its quad would pass for a background there.
        let (w, h) = (4 * STEP, 2 * STEP);
        let Some(mut t) = target(w, h) else { return };
        let mut filled = window(0.0, 0.0);
        // A gradient, which as a background is a mesh of tinted corners.
        use crate::scene::{ColorStop, GradientShape};
        let stops = [[255, 128, 0, 255], [64, 192, 255, 255]].map(|c| ColorStop::new(Rgba(c), None));
        filled.quads = vec![QuadItem {
            radius: 0.0,
            gradient: Gradient::from_stops(&stops, GradientShape::Linear { angle: 90.0 }),
            ..quad(rect(0.0, 0.0, w as f32, h as f32))
        }];
        let behind = Layer { quads: filled.quads.clone(), ..Layer::default() };
        let list = DrawList { layers: vec![behind, filled], ..DrawList::default() };
        // On a target of its own, whose buffers weren't drawn while there was a tint.
        let Some(mut untinted) = target(w, h) else { return };
        let plain = shot(&mut untinted, &list, None);
        t.set_tint(Some(MIXING));
        let tinted = shot(&mut t, &list, None);
        let (_, most) = compare(&tinted, &through(&MIXING, &plain));
        assert!(most <= 3, "off by {most}");
    }

    #[test]
    fn copying_opaque_parts_unblended_gives_the_same_picture() {
        let opaque = Buffering { opaque: true, ..Buffering::default() };
        let mut scene = demo(1200.0, 800.0);
        let id = front(&scene);
        frames_with(
            &mut scene,
            1200,
            800,
            opaque.clone(),
            &[(&|s| move_to(s, id, 600.0, 400.0), opaque.clone()), (&|s| move_to(s, id, 37.0, 81.0), opaque)],
        );
    }

    #[test]
    fn a_window_drawn_directly_sits_in_its_place_and_is_buffered_again_after() {
        let mut scene = demo(1200.0, 800.0);
        // Not the front window: one in the middle, under others, so it's drawn
        // straight onto the frame between the buffers beneath it and above it.
        let middle = scene.top_level()[2];
        let direct = Buffering { direct: vec![middle], ..Buffering::default() };
        let stats = frames_with(
            &mut scene,
            1200,
            800,
            Buffering::default(),
            &[
                (&|s| move_to(s, middle, 300.0, 200.0), direct.clone()),
                (&|s| move_to(s, middle, 320.0, 210.0), direct),
                // Buffered again: its buffer is drawn whole, as it now is.
                (&|_| {}, Buffering::default()),
                (&|s| move_to(s, middle, 340.0, 220.0), Buffering::default()),
            ],
        );
        let Some(first) = stats.first() else { return };
        let (directly, again, moved) = (stats[2], stats[3], stats[4]);
        assert_eq!(
            directly.cached,
            first.layers - 2,
            "all but it and the desktop from buffers: {directly:?}"
        );
        assert!(directly.quads > 0, "it was drawn: {directly:?}");
        assert!(again.quads > 0, "drawn into its buffer again: {again:?}");
        assert_eq!((moved.quads, moved.texts), (0, 0), "then shown from it: {moved:?}");
    }

    #[test]
    fn a_buffer_splits_into_its_opaque_middle_and_the_strips_around_it() {
        assert_eq!(split((100, 50), None), vec![([0, 0, 100, 50], false)]);
        assert!(split((0, 50), None).is_empty());
        let parts = split((100, 50), Some([10, 5, 90, 45]));
        assert_eq!(parts[0], ([10, 5, 90, 45], true), "the middle, unblended");
        let area: u32 = parts.iter().map(|([a, b, c, d], _)| (c - a) * (d - b)).sum();
        assert_eq!(area, 100 * 50, "the parts cover the buffer once");
        assert!(parts[1..].iter().all(|(_, opaque)| !opaque));
        // A middle reaching an edge leaves no strip there.
        assert_eq!(split((100, 50), Some([0, 0, 100, 40])).len(), 2);
    }

    #[test]
    fn the_opaque_middle_is_inside_the_biggest_opaque_quad_clear_of_its_corners() {
        // A window's body: rounded by 6, so inset by 6 and a pixel for its soft edge.
        let body = Layer { quads: vec![quad(rect(0.0, 0.0, 400.0, 300.0))], ..Layer::default() };
        assert_eq!(opaque_box(&body, 1.0, (400, 300)), Some([7, 7, 393, 293]));
        assert_eq!(opaque_box(&body, 2.0, (800, 600)), Some([14, 14, 786, 586]), "in physical pixels");
        // See-through, or too small to bother with: none.
        let mut glass = body.clone();
        glass.quads[0].color = Rgba([255, 255, 255, 200]);
        assert_eq!(opaque_box(&glass, 1.0, (400, 300)), None);
        let small = Layer { quads: vec![quad(rect(0.0, 0.0, 40.0, 40.0))], ..Layer::default() };
        assert_eq!(opaque_box(&small, 1.0, (40, 40)), None);
        // Clipped to what the buffer shows.
        assert_eq!(opaque_box(&body, 1.0, (200, 300)), Some([7, 7, 200, 293]));
    }

    #[test]
    fn a_translucent_border_gradient_leaves_the_middle_opaque() {
        use crate::scene::{BorderGradient, BorderMode, Gradient};
        let clear = Rgba([255, 0, 0, 0]);
        let gradient = Gradient::new(&[clear, Rgba([0, 0, 255, 128])], None, 90.0).unwrap();
        let ringed = QuadItem {
            border_width: 4.0,
            border_gradient: Some(BorderGradient { gradient, mode: BorderMode::Layered }),
            ..quad(rect(0.0, 0.0, 400.0, 300.0))
        };
        let layer = Layer { quads: vec![ringed], ..Layer::default() };
        // Inset by the radius, the border and a pixel: the border isn't in it.
        assert_eq!(opaque_box(&layer, 1.0, (400, 300)), Some([11, 11, 389, 289]));
    }

    #[test]
    fn a_shadow_is_never_the_opaque_middle_whatever_its_colour() {
        // A window's shadow, bigger than its body and drawn first, solid black: still
        // the body is what's opaque.
        let shadow = QuadItem {
            color: Rgba([0, 0, 0, 255]),
            blur: 24.0,
            radius: 10.0,
            ..quad(rect(0.0, 0.0, 448.0, 348.0))
        };
        let body = quad(rect(24.0, 24.0, 400.0, 300.0));
        let both = Layer { quads: vec![shadow.clone(), body], ..Layer::default() };
        assert_eq!(opaque_box(&both, 1.0, (448, 348)), Some([31, 31, 417, 317]));
        let alone = Layer { quads: vec![shadow], ..Layer::default() };
        assert_eq!(opaque_box(&alone, 1.0, (448, 348)), None);
    }

    #[test]
    fn each_windows_buffer_counts_under_its_frame() {
        let scene = demo(1200.0, 800.0);
        let Some(mut t) = target(1200, 800) else { return };
        t.render(&scene.draw_list(), 1.0, Rgba::BLACK, None, |_| {}).unwrap();
        let by = t.buffer_bytes_by_root();
        assert_eq!(by.values().sum::<u64>(), t.buffer_bytes(), "every buffer, once");
        assert!(by.keys().all(|k| scene.top_level().contains(k)), "by root child: {by:?}");
        // Four bytes a pixel, in whole steps a side.
        let front = by[&front(&scene)];
        assert!(front > 0);
        assert_eq!(front % u64::from(STEP * STEP * 4), 0);
        t.set_buffered(false);
        assert!(t.buffer_bytes_by_root().is_empty());
    }

    #[test]
    fn the_renderers_memory_is_counted_by_kind_and_once() {
        let mut scene = demo(1200.0, 800.0);
        let Some(mut t) = target(1200, 800) else { return };
        t.render(&scene.draw_list(), 1.0, Rgba::BLACK, None, |_| {}).unwrap();
        let m = t.gpu_memory();
        assert!(m.windows >= t.buffer_bytes() && t.buffer_bytes() > 0);
        assert!(m.text >= 256 * 256 * 5, "both glyph atlases, at their smallest: {m:?}");
        // What frames are drawn into, and as much again to read them back.
        assert!(m.display >= 2 * 1200 * 800 * 4 && m.display < 3 * 1200 * 800 * 4, "{m:?}");
        assert_eq!((m.images, m.surfaces, m.aliases), (0, 0, 0));
        scene.apply(SceneOp::Destroy { id: front(&scene) });
        t.render(&scene.draw_list(), 1.0, Rgba::BLACK, None, |_| {}).unwrap();
        assert!(t.gpu_memory().windows < m.windows, "a closed window's goes");
        t.set_buffered(false);
        assert_eq!(t.gpu_memory().windows, 0);
    }

    #[test]
    fn a_closed_window_takes_its_buffer_with_it() {
        let mut scene = demo(1200.0, 800.0);
        let Some(mut t) = target(1200, 800) else { return };
        t.render(&scene.draw_list(), 1.0, Rgba::BLACK, None, |_| {}).unwrap();
        let before = t.buffer_bytes();
        assert!(before > 0);
        scene.apply(SceneOp::Destroy { id: front(&scene) });
        t.render(&scene.draw_list(), 1.0, Rgba::BLACK, None, |_| {}).unwrap();
        assert!(t.buffer_bytes() < before, "{} then {}", before, t.buffer_bytes());
        t.set_buffered(false);
        assert_eq!(t.buffer_bytes(), 0, "turned off, none are kept");
    }

    // --- Effects (windows animating) ------------------------------------------------

    /// A white desktop and a window on it: a blue body with a red box on it, both
    /// opaque, drawn with `effect`.
    fn faded(effect: Option<Effect>) -> DrawList {
        let solid = |r: Rect, c: [u8; 4]| QuadItem { color: Rgba(c), ..quad(r) };
        let desktop = Layer {
            key: (1, 0),
            quads: vec![solid(rect(0.0, 0.0, 400.0, 300.0), [255, 255, 255, 255])],
            ..Layer::default()
        };
        let window = Layer {
            key: (2, 0),
            quads: vec![
                solid(rect(100.0, 100.0, 200.0, 100.0), [0, 0, 255, 255]),
                solid(rect(150.0, 120.0, 100.0, 60.0), [255, 0, 0, 255]),
            ],
            effect,
            ..Layer::default()
        };
        DrawList { layers: vec![desktop, window], ..DrawList::default() }
    }

    /// Half faded, at 80% about its centre.
    const HALF: Effect = Effect {
        opacity: 0.5,
        from: Rect { x: 100.0, y: 100.0, w: 200.0, h: 100.0 },
        to: Rect { x: 120.0, y: 110.0, w: 160.0, h: 80.0 },
        warp: None,
    };

    fn px(pixels: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    }

    fn about(p: [u8; 4], want: [u8; 3], what: &str) {
        let off = p.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
        assert!(off <= 3, "{what}: {p:?}, not {want:?}");
    }

    /// The reference picture of [`HALF`]: each part of the window over the white
    /// desktop at half opacity (blended in linear light, as the sRGB target does),
    /// where the effect draws it, and nothing of the blue beneath the red.
    fn check_half(pixels: &[u8], what: &str) {
        let w = 400;
        // Red at half over white: 1, 0.5, 0.5 linear. Were the window faded part by
        // part, the blue beneath would show through the red.
        about(px(pixels, w, 200, 150), [255, 188, 188], &format!("{what}: the red box, alone"));
        // Blue at half over white.
        about(px(pixels, w, 128, 118), [188, 188, 255], &format!("{what}: the body"));
        // Inside the frame but outside where it's drawn at 80%: the desktop.
        about(px(pixels, w, 105, 105), [255, 255, 255], &format!("{what}: shrunk away"));
        about(px(pixels, w, 290, 195), [255, 255, 255], &format!("{what}: shrunk away"));
        // Where the red box was drawn whole, now body: at 80%, x 150 maps to 160.
        about(px(pixels, w, 155, 150), [188, 188, 255], &format!("{what}: moved with the scale"));
    }

    fn shot(t: &mut Offscreen, list: &DrawList, damage: Option<&[Rect]>) -> Vec<u8> {
        let mut pixels = Vec::new();
        t.render(list, 1.0, Rgba::BLACK, damage, |r| pixels.extend_from_slice(r)).unwrap();
        pixels
    }

    #[test]
    fn a_window_faded_and_scaled_matches_its_reference_in_both_modes() {
        let Some(mut buffered) = target(400, 300) else { return };
        let mut direct = target(400, 300).unwrap();
        direct.set_buffered(false);
        let list = faded(Some(HALF));
        let b = shot(&mut buffered, &list, None);
        let d = shot(&mut direct, &list, None);
        check_half(&b, "buffered");
        check_half(&d, "direct");
        assert_close(&b, &d, "buffered and direct");
        // A temporary texture in direct mode while it animates, freed after.
        assert!(direct.effect_bytes() > 0);
        let plain = shot(&mut direct, &faded(None), None);
        assert_eq!(direct.effect_bytes(), 0, "freed when the effect ends");
        assert_eq!(px(&plain, 400, 200, 150), [255, 0, 0, 255]);
        assert_eq!(buffered.effect_bytes(), 0, "buffered, the window's own buffer serves");
    }

    /// [`faded`]'s window halfway into an entry in a top bar, by the genie.
    fn genie_at(t: f32) -> Effect {
        let into = Rect { x: 300.0, y: 5.0, w: 60.0, h: 12.0 };
        Effect { opacity: 1.0, to: HALF.from, warp: Some(crate::scene::Genie { into, t }), ..HALF }
    }

    #[test]
    fn a_window_bent_by_the_genie_is_drawn_where_its_sums_say_in_both_modes() {
        let Some(mut buffered) = target(400, 300) else { return };
        let mut direct = target(400, 300).unwrap();
        direct.set_buffered(false);
        let e = genie_at(0.5);
        let list = faded(Some(e));
        let b = shot(&mut buffered, &list, None);
        let d = shot(&mut direct, &list, None);
        assert_close(&b, &d, "buffered and direct");
        let g = e.warp.unwrap();
        // Points on the grid's corners land exactly where `genie` puts them.
        for (what, p, want) in [
            ("the red box's middle", (200.0, 150.0), [255, 0, 0]),
            ("the body, low on the left", (112.5, 187.5), [0, 0, 255]),
            ("the body, high on the right", (287.5, 106.25), [0, 0, 255]),
        ] {
            let (x, y) = crate::winanim::genie(e.from, g, p);
            for (pixels, mode) in [(&b, "buffered"), (&d, "direct")] {
                about(px(pixels, 400, x as u32, y as u32), want, &format!("{mode}: {what} at {x},{y}"));
            }
        }
        // Outside its bounds, only the desktop: the top's corners have pulled in.
        let corner = crate::winanim::genie(e.from, g, (100.0, 100.0));
        assert!(corner.0 > 150.0 && corner.1 < 100.0, "narrowed, and on its way up: {corner:?}");
        for (pixels, mode) in [(&b, "buffered"), (&d, "direct")] {
            about(px(pixels, 400, 102, 102), [255, 255, 255], &format!("{mode}: the old top left corner"));
            about(px(pixels, 400, 395, 295), [255, 255, 255], &format!("{mode}: far away"));
        }
    }

    #[test]
    fn frames_of_a_genie_drawn_by_damage_match_whole_ones() {
        for buffered in [true, false] {
            let Some(mut t) = target(400, 300) else { return };
            t.set_buffered(buffered);
            let mut tracker = DamageTracker::new(1);
            let lists = [0.1, 0.35, 0.6, 0.85, 1.0]
                .into_iter()
                .map(|k| faded(Some(genie_at(k))))
                .chain([DrawList { layers: faded(None).layers[..1].to_vec(), ..DrawList::default() }]);
            for (n, list) in lists.enumerate() {
                tracker.next_frame(&list, (400.0, 300.0));
                let region = tracker.region_for(0, (400.0, 300.0));
                let pixels = shot(&mut t, &list, region.as_deref());
                tracker.drew(0);
                let whole = render_as(&list, 400, 300, 1.0, false).unwrap();
                assert_close(&pixels, &whole.pixels, &format!("genie, buffered {buffered}, frame {n}"));
            }
        }
    }

    #[test]
    fn the_shaders_genie_grid_is_the_one_its_bounds_count() {
        let wgsl = include_str!("composite.wgsl");
        let line = format!("const GRID: u32 = {}u;", crate::winanim::GENIE_GRID);
        assert!(wgsl.contains(&line), "composite.wgsl has {line}");
    }

    #[test]
    fn frames_of_an_animation_drawn_by_damage_match_whole_ones() {
        // Each frame drawn through the damage tracker over the last, buffered and
        // straight, matches the same frame drawn whole: the damage covers where the
        // window was and is drawn, and nothing of an earlier frame is left.
        for buffered in [true, false] {
            let Some(mut t) = target(400, 300) else { return };
            t.set_buffered(buffered);
            let mut tracker = DamageTracker::new(1);
            let steps = [0.0, 0.3, 0.6, 1.0];
            let lists = steps
                .iter()
                .map(|&k| {
                    let to = crate::scene::lerp_rect(HALF.to, HALF.from, k);
                    let e = Effect { opacity: 0.5 + 0.5 * k, to, ..HALF };
                    faded((!e.is_identity()).then_some(e))
                })
                .chain([DrawList { layers: faded(None).layers[..1].to_vec(), ..DrawList::default() }]);
            for (n, list) in lists.enumerate() {
                tracker.next_frame(&list, (400.0, 300.0));
                let region = tracker.region_for(0, (400.0, 300.0));
                let pixels = shot(&mut t, &list, region.as_deref());
                tracker.drew(0);
                let whole = render_as(&list, 400, 300, 1.0, false).unwrap();
                assert_close(&pixels, &whole.pixels, &format!("buffered {buffered}, frame {n}"));
            }
        }
    }
}
