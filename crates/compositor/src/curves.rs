//! Large text drawn straight from its glyphs' outlines, after Eric Lengyel's
//! Slug algorithm (public domain since 2026-03-17; see `curves.wgsl` and
//! <https://terathon.com/blog/decade-slug.html>).
//!
//! glyphon rasterizes each glyph at one pixel size into an atlas, which suits
//! UI text: small, hinted and cheap. Large text fills the atlas and is drawn
//! again at every new size. So text at [`THRESHOLD`] physical pixels and above
//! comes here instead: each glyph's outline is turned into quadratic Bézier
//! curves in em units and uploaded once, and the fragment shader works out
//! every pixel's coverage from the curves. The same upload serves every size,
//! scale and (once groups can be transformed) rotation.
//!
//! Shaping and line layout stay with cosmic-text: the renderer walks the laid
//! out glyphs of a text and draws each one here as a quad.
//!
//! The curve data lives in two textures, `W` texels wide:
//!
//! - `curves` (RGBA f32): two texels a curve, `(p1, p2)` then `(p3, -, -)`.
//! - `bands` (RG u32): a block per glyph. First its `n` horizontal bands and `n`
//!   vertical ones, each `(start, count)` of its list of curves, then the lists,
//!   each texel a curve's index in `curves`.
//!
//! Glyphs are added to the end. When the textures fill up, the glyphs used
//! lately are copied into new ones (larger, if they still don't fit), and those
//! not used for [`EVICT_AFTER`] frames are dropped. New textures, rather than
//! rewriting the old ones, because a frame drawn earlier but not yet submitted
//! may still read them.

use crate::gpu_work;
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glyphon::FontSystem;
use glyphon::cosmic_text::fontdb;
use swash::scale::ScaleContext;
use swash::zeno::{Command, PathData};

/// Text this size and above (physical pixels) is drawn from its curves; under
/// it, glyphon's atlas, which is hinted and, on the Pi 4, many times cheaper
/// for still text even at 300 px (docs/pi4-curve-text-bench.md). Above this
/// the atlas's bitmaps grow big and each new size is a slow first frame.
pub const THRESHOLD: f32 = 256.0;

/// How far past its edges, in em, a band takes in curves: half a pixel at 64
/// px, so at that size and above the shader can tell from a pixel's band
/// alone whether any curve is near it. `SLACK` in curves.wgsl.
const BAND_SLACK: f32 = 1.0 / 128.0;

/// Frames a glyph can go undrawn before its curves are let go.
pub const EVICT_AFTER: u32 = 600;

/// The textures' width in texels (as `W` in curves.wgsl).
const W: u32 = 1024;
/// Rows each texture starts with, and the most it grows to.
const FIRST_ROWS: u32 = 16;
const MAX_ROWS: u32 = 2048;

/// Bands each way, at most: more bands means fewer curves per pixel but more
/// texels a glyph.
const MAX_BANDS: usize = 64;

/// Bands each way per square root of an outline's curve count. On a Pi 4, 4
/// draws large text 15-20% quicker than 1, for a few KB more a glyph; past it
/// there's little more to gain (docs/pi4-curve-text-bench.md).
pub const DENSITY: f32 = 4.0;

/// A glyph as drawn: which font (and weight, for variable fonts) and glyph, and
/// whether it is slanted because the font has no italic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub font: fontdb::ID,
    pub glyph: u16,
    pub weight: u16,
    pub fake_italic: bool,
}

/// What the cache holds an outline for: a glyph, or a path by its geometry's
/// hash (see `paths.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CurveKey {
    Glyph(GlyphKey),
    Path(u64),
}

/// A glyph's outline as quadratic curves in em units (y up), with its box and
/// bands, ready to copy into the textures.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    /// `[p1x, p1y, p2x, p2y, p3x, p3y]` each.
    pub curves: Vec<[f32; 6]>,
    /// min x, min y, max x, max y.
    pub bbox: [f32; 4],
    /// Bands each way.
    pub n: usize,
    /// Each band's curves (indices into `curves`): `n` horizontal bands, bottom
    /// up, sorted by their right end, rightmost first; then `n` vertical ones,
    /// left to right, sorted by their top, highest first.
    pub bands: Vec<Vec<u32>>,
}

/// Turn path commands (in any units; `unit` of them to the em) into an outline.
/// Lines become curves with their middle as control point; cubic curves are
/// split into quadratic ones. `None` for a glyph with no outline (a space).
pub fn outline(commands: impl IntoIterator<Item = Command>, unit: f32) -> Option<Outline> {
    let mut curves: Vec<[f32; 6]> = Vec::new();
    let p = |v: swash::zeno::Vector| [v.x / unit, v.y / unit];
    let (mut start, mut at) = ([0.0f32; 2], [0.0f32; 2]);
    let line = |curves: &mut Vec<[f32; 6]>, a: [f32; 2], b: [f32; 2]| {
        if a != b {
            let m = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
            curves.push([a[0], a[1], m[0], m[1], b[0], b[1]]);
        }
    };
    for c in commands {
        match c {
            Command::MoveTo(v) => {
                line(&mut curves, at, start);
                start = p(v);
                at = start;
            }
            Command::LineTo(v) => {
                let b = p(v);
                line(&mut curves, at, b);
                at = b;
            }
            Command::QuadTo(c, v) => {
                let (c, b) = (p(c), p(v));
                curves.push([at[0], at[1], c[0], c[1], b[0], b[1]]);
                at = b;
            }
            Command::CurveTo(c1, c2, v) => {
                let b = p(v);
                cubic(&mut curves, at, p(c1), p(c2), b);
                at = b;
            }
            Command::Close => {
                line(&mut curves, at, start);
                at = start;
            }
        }
    }
    line(&mut curves, at, start);
    let density = f32::from_bits(GLYPH_DENSITY.load(std::sync::atomic::Ordering::Relaxed));
    from_curves_dense(curves, MAX_BANDS, density)
}

/// Bands each way per square root of a glyph's curve count: [`DENSITY`]
/// unless a profile run changes it ([`Curves::set_probe`]). As f32 bits.
static GLYPH_DENSITY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(DENSITY.to_bits());

/// An outline from quadratic `curves` (`[p1x, p1y, p2x, p2y, p3x, p3y]`, y up,
/// closed loops), with its box and up to `max_bands` bands each way. `None` if
/// there are none.
pub fn from_curves(curves: Vec<[f32; 6]>, max_bands: usize) -> Option<Outline> {
    from_curves_dense(curves, max_bands, DENSITY)
}

/// [`from_curves`], with `density` times the usual bands each way (the square
/// root of the curve count), up to `max_bands`.
pub fn from_curves_dense(curves: Vec<[f32; 6]>, max_bands: usize, density: f32) -> Option<Outline> {
    if curves.is_empty() {
        return None;
    }
    let mut bbox = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for c in &curves {
        for k in 0..3 {
            bbox[0] = bbox[0].min(c[k * 2]);
            bbox[1] = bbox[1].min(c[k * 2 + 1]);
            bbox[2] = bbox[2].max(c[k * 2]);
            bbox[3] = bbox[3].max(c[k * 2 + 1]);
        }
    }
    let n = ((curves.len() as f32).sqrt() * density).ceil().max(1.0) as usize;
    let n = n.clamp(1, max_bands.max(1));
    let span = |lo: f32, hi: f32| (hi - lo).max(1e-6);
    let (w, h) = (span(bbox[0], bbox[2]), span(bbox[1], bbox[3]));
    // A curve belongs to every band its control points' range touches, with
    // some slack, so a pixel near a band's edge sees the curves just over it
    // (the shader's `SLACK`, which counts on it).
    let slack = BAND_SLACK;
    let range = |c: &[f32; 6], axis: usize| {
        let v = [c[axis], c[axis + 2], c[axis + 4]];
        (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]))
    };
    let mut bands = Vec::with_capacity(n * 2);
    for (axis, lo, size) in [(1, bbox[1], h), (0, bbox[0], w)] {
        for b in 0..n {
            let (from, to) =
                (lo + size * b as f32 / n as f32 - slack, lo + size * (b + 1) as f32 / n as f32 + slack);
            let mut list: Vec<u32> = (0..curves.len() as u32)
                .filter(|&i| {
                    let (a, z) = range(&curves[i as usize], axis);
                    z >= from && a <= to
                })
                .collect();
            // Along the ray: the other axis.
            let along = 1 - axis;
            list.sort_by(|&a, &b| {
                range(&curves[b as usize], along).1.total_cmp(&range(&curves[a as usize], along).1)
            });
            bands.push(list);
        }
    }
    Some(Outline { curves, bbox, n, bands })
}

/// A cubic curve as four quadratic ones: close enough at any size text is drawn.
fn cubic(curves: &mut Vec<[f32; 6]>, p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]) {
    const PIECES: usize = 4;
    let at = |t: f32| {
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        [a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0], a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1]]
    };
    let slope = |t: f32| {
        let u = 1.0 - t;
        let (a, b, c) = (3.0 * u * u, 6.0 * u * t, 3.0 * t * t);
        [
            a * (p1[0] - p0[0]) + b * (p2[0] - p1[0]) + c * (p3[0] - p2[0]),
            a * (p1[1] - p0[1]) + b * (p2[1] - p1[1]) + c * (p3[1] - p2[1]),
        ]
    };
    for i in 0..PIECES {
        let (t0, t1) = (i as f32 / PIECES as f32, (i + 1) as f32 / PIECES as f32);
        let (a, b) = (at(t0), at(t1));
        // The control point where the end tangents meet; their average, as an
        // approximation, keeps it stable when they are nearly parallel.
        let (s0, s1) = (slope(t0), slope(t1));
        let dt = t1 - t0;
        let c0 = [a[0] + s0[0] * dt * 0.5, a[1] + s0[1] * dt * 0.5];
        let c1 = [b[0] - s1[0] * dt * 0.5, b[1] - s1[1] * dt * 0.5];
        let c = [(c0[0] + c1[0]) * 0.5, (c0[1] + c1[1]) * 0.5];
        curves.push([a[0], a[1], c[0], c[1], b[0], b[1]]);
    }
}

/// Read a glyph's outline from its font, unhinted, at the weight asked for when
/// the font is variable.
pub fn read_outline(fonts: &mut FontSystem, context: &mut ScaleContext, key: GlyphKey) -> Option<Outline> {
    let (commands, unit) = glyph_commands(fonts, context, key)?;
    outline(commands, unit)
}

/// A glyph's outline as a path, in em units with y up: for stroking.
pub fn glyph_path(
    fonts: &mut FontSystem,
    context: &mut ScaleContext,
    key: GlyphKey,
) -> Option<kurbo::BezPath> {
    let (commands, unit) = glyph_commands(fonts, context, key)?;
    let p = |v: swash::zeno::Vector| kurbo::Point::new(f64::from(v.x / unit), f64::from(v.y / unit));
    let mut path = kurbo::BezPath::new();
    for c in commands {
        match c {
            Command::MoveTo(v) => path.move_to(p(v)),
            Command::LineTo(v) => path.line_to(p(v)),
            Command::QuadTo(c, v) => path.quad_to(p(c), p(v)),
            Command::CurveTo(c1, c2, v) => path.curve_to(p(c1), p(c2), p(v)),
            Command::Close => path.close_path(),
        }
    }
    Some(path)
}

/// A glyph's outline commands at its design size, and that size (units per em).
fn glyph_commands(
    fonts: &mut FontSystem,
    context: &mut ScaleContext,
    key: GlyphKey,
) -> Option<(Vec<Command>, f32)> {
    let font = fonts.get_font(key.font, fontdb::Weight(key.weight))?;
    let face = font.as_swash();
    let unit = face.metrics(&[]).units_per_em as f32;
    let wght = swash::Tag::from_be_bytes(*b"wght");
    let mut builder = context.builder(face).size(unit).hint(false);
    if let Some(v) = face.variations().find_by_tag(wght) {
        builder = builder.normalized_coords(
            face.variations()
                .normalized_coords([(wght, f32::from(key.weight).clamp(v.min_value(), v.max_value()))]),
        );
    }
    let mut scaler = builder.build();
    let mut shape = scaler.scale_outline(key.glyph)?;
    if key.fake_italic {
        // As cosmic-text slants a glyph for glyphon.
        shape.transform(&swash::zeno::Transform::skew(
            swash::zeno::Angle::from_degrees(14.0),
            swash::zeno::Angle::from_degrees(0.0),
        ));
    }
    Some((shape.path().commands().collect(), unit))
}

/// A glyph's outline made into another shape to fill, in ems.
#[derive(Debug, Clone)]
pub enum GlyphShape {
    /// Stroked this wide in this style: outlined text.
    Stroke(std::sync::Arc<crate::paths::Stroke>, f32),
    /// Grown this far all round: an outline behind it, or its shadow.
    Spread(f32),
}

impl GlyphShape {
    /// What glyph `glyph` made into this shape is kept by.
    pub fn key(&self, glyph: GlyphKey) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match self {
            GlyphShape::Stroke(style, width) => {
                ("glyph stroke", glyph).hash(&mut h);
                style.key(h.finish(), *width)
            }
            GlyphShape::Spread(by) => {
                ("glyph spread", glyph, by.to_bits()).hash(&mut h);
                h.finish()
            }
        }
    }
}

/// One glyph to draw, as the vertex shader takes it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct CurveInstance {
    /// Pen position on the baseline (physical px), px per em, unused.
    pub origin: [f32; 4],
    /// A 2x2 matrix by columns: identity until groups can be transformed.
    pub xform: [f32; 4],
    pub bbox: [f32; 4],
    /// Linear, straight alpha.
    pub color: [f32; 4],
    /// Physical px: x, y, w, h.
    pub clip: [f32; 4],
    /// Where its bands start, bands each way, flags (1: overlay tint, 2: even-odd
    /// fill), and its paint plus one (0 for none: see paint.wgsl).
    pub glyph: [u32; 4],
}

impl CurveInstance {
    pub const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
}

/// Where a glyph's data is in the textures, and its box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub bands: u32,
    pub n: u32,
    pub bbox: [f32; 4],
}

struct Entry {
    /// `None` for a glyph with no outline: nothing to draw.
    outline: Option<std::sync::Arc<Outline>>,
    placed: Option<Placed>,
    /// The frame it was last drawn in.
    used: u64,
}

struct Textures {
    rows: u32,
    curves: wgpu::Texture,
    bands: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// The curve renderer: the glyph cache, its textures, and the pipeline.
pub struct Curves {
    pipeline: wgpu::RenderPipeline,
    pipeline_layout: wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    textures: Textures,
    context: ScaleContext,
    glyphs: HashMap<CurveKey, Entry>,
    /// Texels used in each texture, and how many of them are uploaded.
    curve_len: u32,
    band_len: u32,
    curve_sent: u32,
    band_sent: u32,
    /// What's in the textures, kept to upload and to copy into new ones.
    curve_data: Vec<[f32; 4]>,
    band_data: Vec<[u32; 2]>,
    frame: u64,
    instances: wgpu::Buffer,
    capacity: usize,
}

impl Curves {
    /// `paints` is the paints' layout (group 2: see paint.wgsl).
    pub fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        paints: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Curves {
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("curves"),
            entries: &[
                texture(0, wgpu::TextureSampleType::Float { filterable: false }),
                texture(1, wgpu::TextureSampleType::Uint),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("curves"),
            bind_group_layouts: &[Some(globals), Some(&layout), Some(paints)],
            immediate_size: 0,
        });
        let pipeline = Self::pipeline(device, &pipeline_layout, format, 0);
        let textures = Self::textures(device, &layout, FIRST_ROWS);
        let capacity = 64;
        Curves {
            pipeline,
            pipeline_layout,
            format,
            textures,
            layout,
            context: ScaleContext::new(),
            glyphs: HashMap::new(),
            curve_len: 0,
            band_len: 0,
            curve_sent: 0,
            band_sent: 0,
            curve_data: Vec::new(),
            band_data: Vec::new(),
            frame: 0,
            instances: Self::instance_buffer(device, capacity),
            capacity,
        }
    }

    /// The pipeline, its shader made with `probe` (see curves.wgsl's PROBE).
    fn pipeline(
        device: &wgpu::Device,
        pipeline_layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        probe: u32,
    ) -> wgpu::RenderPipeline {
        // After the paints gradient text is drawn with (group 2).
        let source = format!("{}{}", crate::render::PAINT_WGSL, include_str!("curves.wgsl"))
            .replace("const PROBE: u32 = 0u;", &format!("const PROBE: u32 = {probe}u;"));
        let shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("curves"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            },
        );
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Uint32x4
        ];
        gpu_work::pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("curves"),
                layout: Some(pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<CurveInstance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            },
        )
    }

    /// For profiling: draw with shader variant `probe` (0 is normal), glyphs cut
    /// into `density` times the usual bands each way (up to [`MAX_BANDS`]). Forgets every
    /// glyph, so they're read again with the new bands.
    pub fn set_probe(&mut self, device: &wgpu::Device, probe: u32, density: f32) {
        self.pipeline = Self::pipeline(device, &self.pipeline_layout, self.format, probe);
        GLYPH_DENSITY.store((DENSITY * density).to_bits(), std::sync::atomic::Ordering::Relaxed);
        self.glyphs.clear();
        (self.curve_len, self.band_len, self.curve_sent, self.band_sent) = (0, 0, 0, 0);
        self.curve_data.clear();
        self.band_data.clear();
    }

    /// The curves a pixel tests, on average over the cached glyphs' bands
    /// (each band's list, horizontal and vertical), and the most in any band.
    pub fn band_stats(&self) -> (f32, usize) {
        let lists: Vec<usize> = self
            .glyphs
            .values()
            .filter_map(|e| e.outline.as_ref())
            .flat_map(|o| o.bands.iter().map(Vec::len))
            .collect();
        let mean = lists.iter().sum::<usize>() as f32 / lists.len().max(1) as f32;
        (mean, lists.into_iter().max().unwrap_or(0))
    }

    fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("curve instances"),
                size: (capacity * std::mem::size_of::<CurveInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )
    }

    fn textures(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, rows: u32) -> Textures {
        let make = |label, format| {
            gpu_work::texture(
                device,
                &wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: W, height: rows, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
            )
        };
        let curves = make("glyph curves", wgpu::TextureFormat::Rgba32Float);
        let bands = make("glyph bands", wgpu::TextureFormat::Rg32Uint);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("curves"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&curves.create_view(&Default::default())),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&bands.create_view(&Default::default())),
                },
            ],
        });
        Textures { rows, curves, bands, bind_group }
    }

    /// Start a frame: glyphs drawn from now on count as used in it.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Let go of glyphs not drawn for a while. Their texels are reclaimed the next
    /// time the textures fill up.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.glyphs.retain(|_, e| frame.saturating_sub(e.used) < EVICT_AFTER as u64);
    }

    /// Glyphs whose curves are cached.
    pub fn len(&self) -> usize {
        self.glyphs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    /// Bytes the textures take on the GPU.
    pub fn texture_bytes(&self) -> u64 {
        u64::from(W) * u64::from(self.textures.rows) * (16 + 8)
    }

    /// Make sure every glyph in `keys` is in the textures, reading outlines it
    /// hasn't seen. Call it for all of a draw's glyphs before [`Curves::placed`],
    /// as making room can move every glyph.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        fonts: &mut FontSystem,
        keys: impl IntoIterator<Item = CurveKey>,
    ) {
        let frame = self.frame;
        let mut fresh: Vec<CurveKey> = Vec::new();
        for key in keys {
            let context = &mut self.context;
            let e = self.glyphs.entry(key).or_insert_with(|| Entry {
                outline: match key {
                    CurveKey::Glyph(g) => read_outline(fonts, context, g).map(std::sync::Arc::new),
                    // A path's outline comes with it: see Curves::add_path.
                    CurveKey::Path(_) => None,
                },
                placed: None,
                used: frame,
            });
            e.used = frame;
            if e.placed.is_none() && e.outline.is_some() {
                fresh.push(key);
            }
        }
        if fresh.is_empty() && self.curve_sent == self.curve_len && self.band_sent == self.band_len {
            return;
        }
        let (need_c, need_b) = fresh.iter().fold((0u32, 0u32), |(c, b), k| {
            let o = self.glyphs[k].outline.as_ref().expect("has one");
            let (dc, db) = texels(o);
            (c + dc, b + db)
        });
        let room = |rows: u32| u64::from(W) * u64::from(rows);
        if u64::from(self.curve_len + need_c) > room(self.textures.rows)
            || u64::from(self.band_len + need_b) > room(self.textures.rows)
        {
            self.repack(device, need_c, need_b);
            // Repacking dropped every placement; place this frame's glyphs again.
            fresh = self
                .glyphs
                .iter()
                .filter(|(_, e)| e.used == frame && e.outline.is_some() && e.placed.is_none())
                .map(|(k, _)| *k)
                .collect();
        }
        for key in fresh {
            let o = self.glyphs[&key].outline.clone().expect("has one");
            if let Some(p) = self.append(&o) {
                self.glyphs.get_mut(&key).expect("there").placed = Some(p);
            }
        }
        self.upload(queue);
    }

    /// Copy the glyphs used lately into new textures, dropping the rest, sized
    /// to fit them and `need_c`/`need_b` more texels.
    fn repack(&mut self, device: &wgpu::Device, need_c: u32, need_b: u32) {
        let frame = self.frame;
        // Recently used glyphs stay; the rest give up their room (and their outline,
        // read again if they come back).
        let keep = |e: &Entry| frame.saturating_sub(e.used) < 60;
        self.glyphs.retain(|_, e| keep(e));
        let (mut c, mut b) = (need_c, need_b);
        for e in self.glyphs.values_mut() {
            e.placed = None;
            if let Some(o) = &e.outline {
                let (dc, db) = texels(o);
                c += dc;
                b += db;
            }
        }
        let mut rows = FIRST_ROWS;
        while u64::from(c.max(b)) * 5 / 4 > u64::from(W) * u64::from(rows) && rows < MAX_ROWS {
            rows *= 2;
        }
        log::debug!("curve text: repacking {} glyphs into {rows} rows", self.glyphs.len());
        self.textures = Self::textures(device, &self.layout, rows);
        (self.curve_len, self.band_len, self.curve_sent, self.band_sent) = (0, 0, 0, 0);
        self.curve_data.clear();
        self.band_data.clear();
        let mut keys: Vec<CurveKey> = self.glyphs.keys().copied().collect();
        // Those drawn this frame first, so they get room if anything must go.
        keys.sort_by_key(|k| std::cmp::Reverse(self.glyphs[k].used));
        for key in keys {
            let Some(o) = self.glyphs[&key].outline.clone() else { continue };
            match self.append(&o) {
                Some(p) => self.glyphs.get_mut(&key).expect("there").placed = Some(p),
                None => {
                    self.glyphs.remove(&key);
                }
            }
        }
    }

    /// Add a glyph's curves and bands at the end of the textures' data.
    fn append(&mut self, o: &Outline) -> Option<Placed> {
        let (dc, db) = texels(o);
        let room = W * self.textures.rows;
        if self.curve_len + dc > room || self.band_len + db > room {
            log::warn!("curve text: no room for a glyph of {} curves", o.curves.len());
            return None;
        }
        let first_curve = self.curve_len / 2;
        for c in &o.curves {
            self.curve_data.push([c[0], c[1], c[2], c[3]]);
            self.curve_data.push([c[4], c[5], 0.0, 0.0]);
        }
        self.curve_len += dc;
        let base = self.band_len;
        let mut list_at = base + 2 * o.n as u32;
        for band in &o.bands {
            self.band_data.push([list_at, band.len() as u32]);
            list_at += band.len() as u32;
        }
        for band in &o.bands {
            self.band_data.extend(band.iter().map(|&i| [first_curve + i, 0]));
        }
        self.band_len += db;
        Some(Placed { bands: base, n: o.n as u32, bbox: o.bbox })
    }

    /// Send what's been added since the last upload, whole rows at a time.
    fn upload(&mut self, queue: &wgpu::Queue) {
        fn send<T: Pod + Default>(
            queue: &wgpu::Queue,
            texture: &wgpu::Texture,
            data: &mut [T],
            sent: u32,
            len: u32,
        ) -> u32 {
            if sent == len {
                return sent;
            }
            let (from, to) = (sent / W, len.div_ceil(W));
            let texel = std::mem::size_of::<T>();
            let mut rows: Vec<T> = vec![T::default(); ((to - from) * W) as usize];
            let start = (from * W) as usize;
            rows[..len as usize - start].copy_from_slice(&data[start..len as usize]);
            gpu_work::write_texture(
                queue,
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: from, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&rows),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(W * texel as u32),
                    rows_per_image: Some(to - from),
                },
                wgpu::Extent3d { width: W, height: to - from, depth_or_array_layers: 1 },
            );
            len
        }
        self.curve_sent =
            send(queue, &self.textures.curves, &mut self.curve_data, self.curve_sent, self.curve_len);
        self.band_sent =
            send(queue, &self.textures.bands, &mut self.band_data, self.band_sent, self.band_len);
    }

    /// Hold path `key`'s outline, if it isn't held already, for
    /// [`Curves::prepare`] to place. Call it before preparing the frame's keys.
    pub fn add_path(&mut self, key: u64, outline: &std::sync::Arc<Outline>) {
        let frame = self.frame;
        self.glyphs.entry(CurveKey::Path(key)).or_insert_with(|| Entry {
            outline: Some(outline.clone()),
            placed: None,
            used: frame,
        });
    }

    /// Glyph `glyph` stroked or grown (see [`GlyphShape`]), kept as path `key`
    /// (a hash of the glyph and the shape) and drawn like one: expanded once,
    /// then kept while it's drawn, however the text moves or zooms.
    pub fn add_shaped_glyph(
        &mut self,
        fonts: &mut FontSystem,
        key: u64,
        glyph: GlyphKey,
        shape: &GlyphShape,
    ) {
        let frame = self.frame;
        if self.glyphs.contains_key(&CurveKey::Path(key)) {
            return;
        }
        // A thousandth of an em: under a pixel up to 1000 px text.
        const TOLERANCE: f64 = 0.001;
        let outline = glyph_path(fonts, &mut self.context, glyph)
            .and_then(|path| {
                let made = match shape {
                    GlyphShape::Stroke(style, width) => {
                        crate::paths::stroke_path(&path, style, f64::from(*width), TOLERANCE)
                    }
                    GlyphShape::Spread(by) => {
                        crate::paths::spread_path(&path, false, f64::from(*by), TOLERANCE)
                    }
                };
                crate::paths::quads(&made, TOLERANCE, |v| [v.x as f32, v.y as f32]).ok()
            })
            .and_then(|curves| from_curves(curves, MAX_BANDS))
            .map(std::sync::Arc::new);
        self.glyphs.insert(CurveKey::Path(key), Entry { outline, placed: None, used: frame });
    }

    /// Where a prepared glyph or path is: `None` if it draws nothing.
    pub fn placed(&self, key: &CurveKey) -> Option<Placed> {
        self.glyphs.get(key)?.placed
    }

    /// Send this draw's instances.
    pub fn write_instances(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, items: &[CurveInstance]) {
        if items.len() > self.capacity {
            self.capacity = items.len().next_power_of_two();
            self.instances = Self::instance_buffer(device, self.capacity);
        }
        if !items.is_empty() {
            gpu_work::write_buffer(queue, &self.instances, 0, bytemuck::cast_slice(items));
        }
    }

    /// Draw `range` of the instances last written.
    /// `paints`: gradient text's (group 2, see paint.wgsl).
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        globals: &wgpu::BindGroup,
        paints: &wgpu::BindGroup,
        range: std::ops::Range<u32>,
    ) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.textures.bind_group, &[]);
        pass.set_bind_group(2, paints, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..4, range);
    }
}

/// Texels an outline takes in each texture.
fn texels(o: &Outline) -> (u32, u32) {
    (o.curves.len() as u32 * 2, (o.bands.len() + o.bands.iter().map(Vec::len).sum::<usize>()) as u32)
}

/// The heaviest text weight ([`boost`]).
pub const MAX_WEIGHT: f32 = 2.0;
/// The text weight with none chosen.
pub const DEFAULT_WEIGHT: f32 = 1.2;

/// How much to fill out the half-covered edges of text in `color` (linear), for a text
/// weight of `weight`, 0 to [`MAX_WEIGHT`]. Blending in linear light, which is right for
/// everything else, leaves dark text's edges lighter than people expect, so it looks
/// thin; light text's it doesn't. So up to 1, the darker the text the more. Past 1, dark
/// grey text, the palest on a light background, gets as much more as black, and the
/// greys of text on a dark background get none. From 0 to 3; the shaders' `filled` says
/// what it does. The same sum as in glyphon's shader.
pub fn boost(color: [f32; 4], weight: f32) -> f32 {
    let light = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
    let level = light.clamp(0.0, 1.0).sqrt();
    let t = ((0.6 - level) / 0.25).clamp(0.0, 1.0);
    let dark = t * t * (3.0 - 2.0 * t);
    weight.min(1.0) * (1.0 - level) + 2.0 * (weight - 1.0).max(0.0) * dark
}

#[cfg(test)]
mod tests {
    use super::*;
    use swash::zeno::Vector;

    fn square(clockwise: bool) -> Vec<Command> {
        let pts = [(0.0, 0.0), (0.0, 10.0), (10.0, 10.0), (10.0, 0.0)];
        let mut pts: Vec<_> = pts.into_iter().collect();
        if !clockwise {
            pts.reverse();
        }
        let mut c = vec![Command::MoveTo(Vector::new(pts[0].0, pts[0].1))];
        c.extend(pts[1..].iter().map(|&(x, y)| Command::LineTo(Vector::new(x, y))));
        c.push(Command::Close);
        c
    }

    #[test]
    fn lines_become_curves_and_the_path_is_closed() {
        let o = outline(square(true), 10.0).expect("has curves");
        assert_eq!(o.curves.len(), 4);
        assert_eq!(o.bbox, [0.0, 0.0, 1.0, 1.0]);
        // The middle of each line is its control point.
        assert_eq!(o.curves[0], [0.0, 0.0, 0.0, 0.5, 0.0, 1.0]);
        assert_eq!(o.curves[3], [1.0, 0.0, 0.5, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn every_band_holds_the_curves_that_cross_it_furthest_along_first() {
        // At one band per square root of the curves: 2 each way for 4 curves.
        let curves = outline(square(true), 10.0).expect("has curves").curves;
        let o = from_curves_dense(curves, MAX_BANDS, 1.0).expect("has curves");
        assert_eq!(o.n, 2);
        assert_eq!(o.bands.len(), 4);
        // The bottom horizontal band: both sides and the bottom, right side first.
        let right = |i: u32| o.curves[i as usize][0].max(o.curves[i as usize][4]);
        let top = |i: u32| o.curves[i as usize][1].max(o.curves[i as usize][5]);
        assert_eq!(o.bands[0].len(), 3);
        assert_eq!(right(o.bands[0][0]), 1.0);
        assert_eq!(right(o.bands[0][2]), 0.0, "the left side last");
        // The left vertical band: the top first, the bottom last.
        assert_eq!(top(o.bands[2][0]), 1.0);
        assert_eq!(top(o.bands[2][2]), 0.0);
    }

    #[test]
    fn a_cubic_curve_is_split_into_quadratics_that_follow_it() {
        let c = [
            Command::MoveTo(Vector::new(0.0, 0.0)),
            Command::CurveTo(Vector::new(0.0, 10.0), Vector::new(10.0, 10.0), Vector::new(10.0, 0.0)),
            Command::Close,
        ];
        let o = outline(c, 10.0).expect("has curves");
        // Four pieces and the closing line.
        assert_eq!(o.curves.len(), 5);
        // The cubic's top is at 0.75; the pieces meet there.
        assert!((o.curves[1][5] - 0.75).abs() < 1e-5, "{:?}", o.curves[1]);
        assert!((o.bbox[3] - 0.75).abs() < 0.01, "{:?}", o.bbox);
    }

    #[test]
    fn a_space_has_no_outline() {
        assert_eq!(outline([], 1.0), None);
    }

    #[test]
    fn glyphs_come_from_the_compositors_fonts_in_em_units_y_up() {
        let mut fonts = crate::fonts::system();
        let mut context = ScaleContext::new();
        let id = fonts
            .db()
            .faces()
            .find(|f| f.families.iter().any(|(n, _)| n == "Inter Variable"))
            .map(|f| f.id)
            .expect("Inter");
        let font = fonts.get_font(id, fontdb::Weight(400)).expect("loads");
        let glyph = font.as_swash().charmap().map('H');
        let key = GlyphKey { font: id, glyph, weight: 400, fake_italic: false };
        let o = read_outline(&mut fonts, &mut context, key).expect("H has an outline");
        // An H stands on the baseline and is about 0.7 em tall.
        assert!(o.bbox[1].abs() < 0.01, "{:?}", o.bbox);
        assert!((0.6..0.8).contains(&o.bbox[3]), "{:?}", o.bbox);
        let bold = read_outline(&mut fonts, &mut context, GlyphKey { weight: 800, ..key }).expect("bold H");
        assert!(
            bold.bbox[2] - bold.bbox[0] > o.bbox[2] - o.bbox[0],
            "bold is wider: {:?} {:?}",
            bold.bbox,
            o.bbox
        );
    }
}

#[cfg(test)]
mod gpu_tests {
    use crate::headless::Image;
    use crate::scene::{Align, DrawList, Layer, Rect, Rgba, TextItem};

    fn text(s: &str, size: f32, rect: Rect) -> TextItem {
        TextItem {
            node: 1,
            slot: 0,
            text: s.into(),
            font: crate::style::Font { size, ..crate::style::Font::default() },
            color: Rgba([255, 255, 255, 255]),
            align: Align::Left,
            icon: None,
            truncate: false,
            highlight: None,
            runs: None,
            stroke: None,
            effects: None,
            fill: None,
            rect,
            clip: rect,
        }
    }

    fn draw(t: TextItem, w: u32, h: u32, scale: f32) -> Option<Image> {
        let list =
            DrawList { layers: vec![Layer { texts: vec![t], ..Layer::default() }], ..DrawList::default() };
        match crate::headless::render(&list, w, h, scale) {
            Ok(img) => Some(img),
            Err(e) => {
                eprintln!("no GPU adapter ({e}): skipped");
                None
            }
        }
    }

    /// Total ink (the red channel, white on black) and the box of the lit pixels.
    fn ink(img: &Image) -> (f64, [u32; 4]) {
        let (mut sum, mut b) = (0.0, [u32::MAX, u32::MAX, 0, 0]);
        for y in 0..img.height {
            for x in 0..img.width {
                let v = img.pixel(x, y)[0];
                if v > 0 {
                    sum += f64::from(v) / 255.0;
                }
                if v > 127 {
                    b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                }
            }
        }
        (sum, b)
    }

    #[test]
    fn text_crossing_the_threshold_keeps_its_weight_and_place() {
        let rect = Rect { x: 10.0, y: 10.0, w: 600.0, h: 360.0 };
        let below = super::THRESHOLD - 0.25;
        let Some(atlas) = draw(text("Hag", below, rect), 640, 380, 1.0) else { return };
        let curves = draw(text("Hag", super::THRESHOLD, rect), 640, 380, 1.0).unwrap();
        if std::env::var_os("CURVES_PNG").is_some() {
            atlas.save_png("/tmp/curves-atlas.png".as_ref()).unwrap();
            curves.save_png("/tmp/curves-curves.png".as_ref()).unwrap();
        }
        let ((a, ab), (c, cb)) = (ink(&atlas), ink(&curves));
        // Ink grows with the area: a quarter pixel larger is about 1% more.
        let expected = a * f64::from(super::THRESHOLD / below).powi(2);
        assert!(
            (c / expected - 1.0).abs() < 0.06,
            "ink {c:.0} with curves, {expected:.0} expected from the atlas's {a:.0}"
        );
        for k in 0..4 {
            assert!(ab[k].abs_diff(cb[k]) <= 2, "box {cb:?} with curves, {ab:?} from the atlas");
        }
    }

    #[test]
    fn huge_text_is_solid_inside_with_a_one_pixel_edge() {
        let rect = Rect { x: 0.0, y: 0.0, w: 400.0, h: 400.0 };
        let Some(img) = draw(text("O", 300.0, rect), 400, 400, 1.0) else { return };
        let (mut solid, mut edge) = (0usize, 0usize);
        for v in img.pixels.chunks(4).map(|p| p[0]) {
            match v {
                255 => solid += 1,
                0 => {}
                _ => edge += 1,
            }
        }
        if std::env::var_os("CURVES_PNG").is_some() {
            img.save_png("/tmp/curves-o.png".as_ref()).unwrap();
        }
        // An O 300 px tall: a ring about 700 px round outside and 450 inside, so
        // about that many pixels on its edges if they're a pixel wide.
        assert!(solid > 10_000, "{solid} solid pixels");
        assert!((800..2000).contains(&edge), "{edge} edge pixels");
    }

    #[test]
    fn display_scale_draws_curves_at_the_physical_size() {
        // Half the threshold is under it, but at 2x it's the threshold in physical
        // px: curves, and as sharp as text that size at 1x.
        let size = super::THRESHOLD;
        let small = Rect { x: 5.0, y: 5.0, w: size * 1.5, h: size * 0.65 };
        let Some(two) = draw(text("Ag", size / 2.0, small), 420, 360, 2.0) else { return };
        let big = Rect { x: 10.0, y: 10.0, w: size * 3.0, h: size * 1.3 };
        let one = draw(text("Ag", size, big), 420, 360, 1.0).unwrap();
        let ((a, ab), (b, bb)) = (ink(&two), ink(&one));
        assert!((a / b - 1.0).abs() < 0.02, "{a:.0} at 2x, {b:.0} at 1x");
        for k in 0..4 {
            assert!(ab[k].abs_diff(bb[k]) <= 1, "{ab:?} at 2x, {bb:?} at 1x");
        }
    }

    #[test]
    fn the_overlay_tints_atlas_text_blue_and_curve_text_orange() {
        let Ok(mut t) = crate::headless::Offscreen::new(400, 420, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        t.set_curve_overlay(true);
        let small = TextItem { node: 1, ..text("I", 20.0, Rect { x: 10.0, y: 10.0, w: 100.0, h: 30.0 }) };
        let large = TextItem { node: 2, ..text("I", 300.0, Rect { x: 10.0, y: 40.0, w: 200.0, h: 380.0 }) };
        let list = DrawList {
            layers: vec![Layer { texts: vec![small, large], ..Layer::default() }],
            ..DrawList::default()
        };
        let mut px = Vec::new();
        t.render(&list, 1.0, Rgba::BLACK, None, |row| px.extend_from_slice(row)).unwrap();
        let img = Image { width: 400, height: 420, pixels: px };
        // The brightest pixel of each: blue up top, orange below.
        let brightest = |rows: std::ops::Range<u32>| {
            rows.flat_map(|y| (0..400).map(move |x| (x, y)))
                .map(|(x, y)| img.pixel(x, y))
                .max_by_key(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]))
                .unwrap()
        };
        let (a, c) = (brightest(10..40), brightest(40..420));
        assert!(a[2] > 200 && a[0] < 100, "atlas text {a:?}");
        assert!(c[0] > 200 && c[2] < 150, "curve text {c:?}");
        assert_eq!(t.curve_cache().0, 1, "one glyph's curves cached");
    }

    #[test]
    fn a_text_weight_fills_out_dark_text_and_leaves_light_text_alone() {
        let Ok(mut t) = crate::headless::Offscreen::new(400, 420, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        // Atlas text up top, curve text below.
        let mut shot = |color: Rgba, on: Rgba, weight: f32, buffered: bool| {
            let small = Rect { x: 10.0, y: 10.0, w: 300.0, h: 30.0 };
            let large = Rect { x: 10.0, y: 40.0, w: 390.0, h: 380.0 };
            let texts = vec![
                TextItem { node: 1, color, ..text("Settings", 13.0, small) },
                TextItem { node: 2, color, ..text("S", 300.0, large) },
            ];
            let list = DrawList { layers: vec![Layer { texts, ..Layer::default() }], ..DrawList::default() };
            t.set_buffered(buffered);
            t.set_text_weight(weight);
            let mut px = Vec::new();
            t.render(&list, 1.0, on, None, |row| px.extend_from_slice(row)).unwrap();
            px
        };
        // How far apart two pictures are, in the rows of each kind of text.
        let apart = |a: &[u8], b: &[u8], rows: std::ops::Range<usize>| -> i64 {
            let r = rows.start * 1600..rows.end * 1600;
            a[r.clone()].iter().zip(&b[r]).map(|(a, b)| i64::from(*a) - i64::from(*b)).sum()
        };
        let white = Rgba([255, 255, 255, 255]);
        for buffered in [false, true] {
            let plain = shot(Rgba::BLACK, white, 0.0, buffered);
            let heavy = shot(Rgba::BLACK, white, 1.0, buffered);
            let heaviest = shot(Rgba::BLACK, white, super::MAX_WEIGHT, buffered);
            let light = shot(white, Rgba::BLACK, 0.0, buffered);
            for rows in [10..40, 40..420] {
                assert!(apart(&plain, &heavy, rows.clone()) > 1000, "darker, {rows:?} buffered: {buffered}");
                assert!(
                    apart(&heavy, &heaviest, rows.clone()) > 500,
                    "and more, {rows:?} buffered: {buffered}"
                );
            }
            // The same but for the few edge pixels of curves that differ by a little
            // from one draw to another, whatever is drawn between them.
            let same = |a: &[u8], b: &[u8], what: &str| {
                assert_eq!(a[..40 * 1600], b[..40 * 1600], "atlas text: {what}");
                let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(most <= 8, "curve text: {what}: {most} apart");
            };
            same(&shot(white, Rgba::BLACK, super::MAX_WEIGHT, buffered), &light, "white text is as it was");
            same(&shot(Rgba::BLACK, white, 0.0, buffered), &plain, "and all of it back at 0");
        }
    }

    #[test]
    fn a_boost_goes_by_how_dark_the_text_is() {
        assert_eq!(super::boost([0.0, 0.0, 0.0, 1.0], 0.0), 0.0);
        assert_eq!(super::boost([0.0, 0.0, 0.0, 1.0], 0.6), 0.6);
        assert!(super::boost([1.0, 1.0, 1.0, 1.0], 1.0) < 0.001);
        let grey = super::boost([0.2, 0.2, 0.2, 1.0], 1.0);
        assert!(grey > 0.4 && grey < 0.7, "{grey}");
        // Past 1, black and the light theme's grey (#555555) gain the same, and the dark
        // theme's grey (#aaaaaa) and text nothing.
        let gain = |v: f32| super::boost([v, v, v, 1.0], 2.0) - super::boost([v, v, v, 1.0], 1.0);
        assert_eq!((gain(0.0), gain(0.0908)), (2.0, 2.0));
        assert_eq!((gain(0.402), gain(0.84)), (0.0, 0.0));
    }

    #[test]
    fn skipping_the_second_ray_away_from_edges_changes_no_pixel() {
        let (w, h) = (900, 360);
        let Ok(mut t) = crate::headless::Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        // Large text, small text through a turn (drawn from curves too), and
        // text a little off the pixel grid.
        let big = text("Hamburg&@", 300.0, Rect { x: 4.3, y: 2.7, w: 890.0, h: 340.0 });
        let small = TextItem {
            node: 2,
            ..text("Small print, turned", 14.0, Rect { x: 40.0, y: 300.0, w: 300.0, h: 20.0 })
        };
        let turned = Layer {
            key: (2, 0),
            texts: vec![small],
            transform: Some(crate::transform::Affine::rotate(7.0)),
            ..Layer::default()
        };
        let list = DrawList {
            layers: vec![Layer { texts: vec![big], ..Layer::default() }, turned],
            ..DrawList::default()
        };
        let mut shot = |probe| {
            t.set_curve_probe(probe, 1.0);
            let mut px = Vec::new();
            t.render(&list, 1.0, Rgba::BLACK, None, |row| px.extend_from_slice(row)).unwrap();
            px
        };
        let (skipping, both) = (shot(0), shot(3));
        let differ = skipping.iter().zip(&both).filter(|(a, b)| a.abs_diff(**b) > 1).count();
        assert!(both.iter().any(|&v| v > 0), "drew something");
        assert_eq!(differ, 0, "{differ} channels differ with both rays cast everywhere");
    }

    #[test]
    fn a_truncated_label_draws_from_curves_too() {
        let rect = Rect { x: 10.0, y: 10.0, w: 300.0, h: super::THRESHOLD * 1.3 };
        let Some(img) = draw(
            TextItem { truncate: true, ..text("Hamburgefonstiv", super::THRESHOLD, rect) },
            400,
            360,
            1.0,
        ) else {
            return;
        };
        let (ink, b) = ink(&img);
        assert!(ink > 500.0, "{ink}");
        assert!(b[2] <= 312, "cut to its width with an ellipsis: {b:?}");
    }
}
